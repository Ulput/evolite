//! Offline storage probes. The small holds table measures SQLite outcomes only.
//! Wallet checks below use the real journal reader, reservation guard and file store.

use std::{
    collections::BTreeSet,
    fs::{self, File},
    io::{self, BufWriter, Write},
    path::{Path, PathBuf},
    sync::mpsc,
    time::Duration,
};

use crate::{chain::Chain, governance::proposal_fee::saved_reserve, store::Store};
use evolite_local::json_file;
use key_wallet::dashcore::OutPoint;
use platform_wallet::changeset::PlatformWalletPersistence;
use platform_wallet_storage::sqlite::{SqlitePersister, SqlitePersisterConfig};
use rusqlite::{Connection, Error, ErrorCode, OpenFlags, Result};

/// Observe the original path, including any committed WAL frames. SQLite may
/// need access to shared memory or permission to create sidecars. Propagate
/// failures to the caller. Only the client should perform recovery.
pub(super) fn open_existing(path: &Path) -> Result<Connection> {
    let db = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_ONLY
            | OpenFlags::SQLITE_OPEN_NO_MUTEX
            | OpenFlags::SQLITE_OPEN_NOFOLLOW,
    )?;
    db.busy_timeout(Duration::ZERO)?;
    // SQLite accepts zero-length files. Require a schema, then let the
    // consumer verify its identity and the expected nonempty state.
    db.query_row("SELECT 1 FROM sqlite_schema LIMIT 1", [], |_| Ok(()))?;
    Ok(db)
}

/// Physical integrity alone cannot establish that the last commit survived.
pub(super) fn check_integrity(db: &Connection) -> Result<()> {
    db.query_one("PRAGMA integrity_check", [], |row| {
        if row.get::<_, String>(0)? == "ok" {
            Ok(())
        } else {
            Err(Error::FromSqlConversionFailure(
                0,
                rusqlite::types::Type::Text,
                "SQLite integrity check failed".into(),
            ))
        }
    })
}

/// Pass the actual database paths in operation order at a quiescent barrier.
/// Each file has its own read transaction. There is no cross-file atomic
/// snapshot. Drop the readers before resuming the client. The callback must
/// verify the schema and operation-specific evidence in every database.
pub(super) fn inspect_databases<T>(
    root: &Path,
    paths: &[&Path],
    inspect: impl FnOnce(&[Connection]) -> Result<T>,
) -> io::Result<T> {
    if !root.is_absolute() || paths.is_empty() {
        return Err(io::Error::other(
            "expected an absolute root and database paths",
        ));
    }
    let base = root.canonicalize()?;
    let mut seen = BTreeSet::new();
    let mut readers = Vec::with_capacity(paths.len());
    for &path in paths {
        if !path.starts_with(root) {
            return Err(io::Error::other("database outside the fixture"));
        }
        let resolved = path.canonicalize()?;
        if !resolved.starts_with(&base) || !resolved.is_file() || !seen.insert(resolved) {
            return Err(io::Error::other("invalid or duplicate database path"));
        }
        let db = open_existing(path).map_err(io::Error::other)?;
        db.execute_batch("BEGIN DEFERRED")
            .map_err(io::Error::other)?;
        check_integrity(&db).map_err(io::Error::other)?;
        readers.push(db);
    }
    inspect(&readers).map_err(io::Error::other)
}

// Own exactly one freshly created directory. Never reuse a previous run's files.
struct Scratch(PathBuf);

impl Scratch {
    fn new() -> Self {
        let mut nonce = [0; 16];
        getrandom::fill(&mut nonce).unwrap();
        let path =
            std::env::temp_dir().join(format!("storage-{:032x}", u128::from_le_bytes(nonce)));
        let mut builder = fs::DirBuilder::new();
        builder.recursive(false); // Exclusive creation even when the name collides.
        #[cfg(unix)]
        std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
        builder.create(&path).unwrap();
        Self(path)
    }

    fn db(&self) -> PathBuf {
        self.0.join("state.sqlite")
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let result = fs::remove_dir_all(&self.0);
        if !std::thread::panicking() {
            result.expect("remove storage fixture");
        }
    }
}

// Synthetic markers, independent of any in-memory SDK reservation set.
const FIRST: &[(i64, bool, &str)] = &[(1, true, "original")];
const BOTH: &[(i64, bool, &str)] = &[(1, true, "original"), (2, true, "pending")];
const APPEND: &str = "INSERT INTO holds VALUES (2, 1, 'pending')";

fn seeded(path: &Path) -> Connection {
    let db = Connection::open(path).unwrap();
    db.busy_timeout(Duration::ZERO).unwrap();
    db.execute_batch(
        "PRAGMA journal_mode = DELETE;
         PRAGMA synchronous = FULL;
         CREATE TABLE holds(
             slot INTEGER PRIMARY KEY,
             protected INTEGER NOT NULL CHECK(protected IN (0, 1)),
             note TEXT NOT NULL
         );
         INSERT INTO holds VALUES (1, 1, 'original');",
    )
    .unwrap();
    db
}

fn rows_match(db: &Connection, expected: &[(i64, bool, &str)]) -> Result<bool> {
    let mut stmt = db.prepare("SELECT slot, protected, note FROM holds ORDER BY slot")?;
    let mut rows = stmt.query([])?;
    for &(slot, protected, note) in expected {
        let Some(row) = rows.next()? else {
            return Ok(false);
        };
        if row.get::<_, i64>(0)? != slot
            || row.get::<_, i64>(1)? != i64::from(protected)
            || row.get::<_, String>(2)? != note
        {
            return Ok(false);
        }
    }
    Ok(rows.next()?.is_none())
}

fn snapshot_matches(path: &Path, expected: &[(i64, bool, &str)]) -> Result<bool> {
    let mut db = open_existing(path)?;
    let snapshot = db.transaction()?;
    check_integrity(&snapshot)?;
    snapshot.query_one(
        "SELECT 1 FROM sqlite_schema WHERE type='table' AND name='holds'",
        [],
        |_| Ok(()),
    )?;
    let matches = rows_match(&snapshot, expected)?;
    snapshot.commit()?;
    Ok(matches)
}

#[test]
fn missing_empty_and_foreign_databases_are_not_successful_reads() {
    let dir = Scratch::new();
    let path = dir.db();
    assert_eq!(
        open_existing(&path).unwrap_err().sqlite_error_code(),
        Some(ErrorCode::CannotOpen)
    );
    assert!(!path.try_exists().unwrap());
    File::create_new(&path).unwrap();
    assert!(matches!(
        open_existing(&path),
        Err(Error::QueryReturnedNoRows)
    ));
    assert_eq!(fs::metadata(&path).unwrap().len(), 0);

    let db = Connection::open(&path).unwrap();
    db.execute_batch("CREATE TABLE unrelated(n INTEGER)")
        .unwrap();
    drop(db);
    check_integrity(&open_existing(&path).unwrap()).unwrap();
    assert!(matches!(
        snapshot_matches(&path, FIRST),
        Err(Error::QueryReturnedNoRows)
    ));
}

#[test]
fn intact_schema_cannot_hide_missing_rows_or_a_released_hold() {
    let dir = Scratch::new();
    let path = dir.db();
    let db = seeded(&path);
    db.execute(APPEND, []).unwrap();
    drop(db);
    let copy = dir.0.join("logical.sqlite");
    fs::copy(&path, &copy).unwrap();
    let writer = Connection::open_with_flags(&copy, OpenFlags::SQLITE_OPEN_READ_WRITE).unwrap();
    assert!(snapshot_matches(&copy, BOTH).unwrap());
    assert_eq!(
        writer
            .execute("UPDATE holds SET protected=0 WHERE slot=1", [])
            .unwrap(),
        1
    );
    assert!(!snapshot_matches(&copy, BOTH).unwrap());
    assert_eq!(writer.execute("DELETE FROM holds", []).unwrap(), 2);
    drop(writer);
    assert!(!snapshot_matches(&copy, BOTH).unwrap());
    assert!(snapshot_matches(&path, BOTH).unwrap());
}

#[test]
fn refused_write_and_explicit_rollback_preserve_the_old_hold() {
    let dir = Scratch::new();
    let path = dir.db();
    let mut writer = seeded(&path);
    let observer = open_existing(&path).unwrap();
    assert_eq!(
        observer
            .execute(APPEND, [])
            .unwrap_err()
            .sqlite_error_code(),
        Some(ErrorCode::ReadOnly)
    );
    drop(observer);
    let tx = writer.transaction().unwrap();
    tx.execute(APPEND, []).unwrap();
    assert_eq!(
        tx.execute(APPEND, []).unwrap_err().sqlite_error_code(),
        Some(ErrorCode::ConstraintViolation)
    );
    // The failed statement alone did not undo the preceding write.
    assert!(rows_match(&tx, BOTH).unwrap());
    assert!(snapshot_matches(&path, FIRST).unwrap());
    tx.rollback().unwrap();
    assert!(writer.is_autocommit());
    drop(writer);
    assert!(snapshot_matches(&path, FIRST).unwrap());
}

#[test]
fn busy_commit_rolls_back_after_a_successful_insert() {
    let dir = Scratch::new();
    let path = dir.db();
    let mut writer = seeded(&path);
    let mut reader = open_existing(&path).unwrap();
    let pinned = reader.transaction().unwrap();
    assert!(rows_match(&pinned, FIRST).unwrap());
    let tx = writer.transaction().unwrap();
    tx.execute(APPEND, []).unwrap();
    assert!(rows_match(&tx, BOTH).unwrap());
    // In rollback-journal mode the pinned reader blocks the exclusive
    // commit lock. rusqlite drops the failed transaction with Rollback.
    assert_eq!(
        tx.commit().unwrap_err().sqlite_error_code(),
        Some(ErrorCode::DatabaseBusy)
    );
    assert!(writer.is_autocommit());
    assert!(rows_match(&writer, FIRST).unwrap());
    pinned.commit().unwrap();
    drop(reader);
    drop(writer);
    assert!(snapshot_matches(&path, FIRST).unwrap());
}

#[test]
fn sqlite_full_automatically_rolls_back_without_filling_the_disk() {
    let dir = Scratch::new();
    let path = dir.db();
    let db = seeded(&path);
    let pages: u32 = db.query_row("PRAGMA page_count", [], |r| r.get(0)).unwrap();
    let limit: u32 = db
        .query_row(&format!("PRAGMA max_page_count = {pages}"), [], |r| {
            r.get(0)
        })
        .unwrap();
    assert_eq!(limit, pages);
    db.execute_batch("BEGIN IMMEDIATE").unwrap();
    db.execute(APPEND, []).unwrap();
    assert!(rows_match(&db, BOTH).unwrap());
    // A real SQLITE_FULL from the connection's page quota, not OS ENOSPC.
    let err = db
        .execute("INSERT INTO holds VALUES (3, 1, zeroblob(196608))", [])
        .unwrap_err();
    assert_eq!(err.sqlite_error_code(), Some(ErrorCode::DiskFull));
    assert!(db.is_autocommit());
    drop(db);
    assert!(snapshot_matches(&path, FIRST).unwrap());
}

#[test]
fn committed_insert_survives_a_simulated_lost_reply() {
    let dir = Scratch::new();
    let path = dir.db();
    let mut db = seeded(&path);
    let tx = db.transaction().unwrap();
    tx.execute(APPEND, []).unwrap();
    let (reply, caller) = mpsc::channel::<()>();
    tx.commit().unwrap();
    drop(reply); // Suppress only the acknowledgement after SQLite succeeded.
    assert_eq!(caller.try_recv(), Err(mpsc::TryRecvError::Disconnected));
    drop(db);
    for _ in 0..2 {
        assert!(snapshot_matches(&path, BOTH).unwrap());
    }
}

fn wal_writer(path: &Path) -> Connection {
    let db = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_WRITE).unwrap();
    db.busy_timeout(Duration::ZERO).unwrap();
    let mode: String = db
        .query_one("PRAGMA journal_mode", [], |row| row.get(0))
        .unwrap();
    assert_eq!(mode, "wal");
    db.execute_batch("PRAGMA synchronous = FULL; PRAGMA wal_autocheckpoint = 0;")
        .unwrap();
    db
}

#[test]
fn wal_reader_sees_the_commit_while_a_second_writer_is_refused() {
    let dir = Scratch::new();
    let path = dir.db();
    let db = seeded(&path);
    db.execute_batch("PRAGMA journal_mode = WAL").unwrap();
    drop(db);
    let writer = wal_writer(&path);
    let contender = wal_writer(&path);
    writer.execute_batch("BEGIN IMMEDIATE").unwrap();
    writer.execute(APPEND, []).unwrap();
    assert_eq!(
        contender
            .execute_batch("BEGIN IMMEDIATE")
            .unwrap_err()
            .sqlite_error_code(),
        Some(ErrorCode::DatabaseBusy)
    );
    assert!(snapshot_matches(&path, FIRST).unwrap());
    writer.execute_batch("COMMIT").unwrap();
    assert!(path.with_extension("sqlite-wal").metadata().unwrap().len() > 32);
    assert!(path.with_extension("sqlite-shm").metadata().unwrap().len() > 0);
    assert!(snapshot_matches(&path, BOTH).unwrap());
    drop(contender);
    drop(writer);
    assert!(snapshot_matches(&path, BOTH).unwrap());
}

#[test]
fn truncated_wal_loses_the_last_hold_even_when_integrity_is_ok() {
    let dir = Scratch::new();
    let path = dir.db();
    let db = seeded(&path);
    db.execute_batch("PRAGMA journal_mode = WAL").unwrap();
    drop(db);
    // Detached fault fixtures only. Capture the closed base before opening
    // the sole writer, then its one committed WAL while all writes are idle.
    let base = fs::read(&path).unwrap();
    let writer = wal_writer(&path);
    writer.execute(APPEND, []).unwrap();
    assert!(snapshot_matches(&path, BOTH).unwrap());
    let wal = fs::read(path.with_extension("sqlite-wal")).unwrap();
    assert!(wal.len() > 32);
    drop(writer);

    for intact in [true, false, true] {
        let copy = Scratch::new();
        let db_path = copy.db();
        fs::write(&db_path, &base).unwrap();
        let len = if intact { wal.len() } else { wal.len() - 1 };
        fs::write(db_path.with_extension("sqlite-wal"), &wal[..len]).unwrap();
        // SHM is a rebuildable index. Let SQLite rebuild it on a writable
        // detached copy. Never edit a live memory mapping.
        let owner = wal_writer(&db_path);
        assert!(rows_match(&owner, if intact { BOTH } else { FIRST }).unwrap());
        assert_eq!(snapshot_matches(&db_path, BOTH).unwrap(), intact);
    }
    assert!(snapshot_matches(&path, BOTH).unwrap());
}

fn damage_header(path: &Path) {
    let mut file = File::options().write(true).open(path).unwrap();
    file.write_all(b"broken").unwrap();
    file.sync_all().unwrap();
}

#[test]
fn integrity_check_rejects_a_readable_copy_with_a_broken_constraint() {
    let dir = Scratch::new();
    let path = dir.db();
    drop(seeded(&path));
    let copy = dir.0.join("constraint.sqlite");
    fs::copy(&path, &copy).unwrap();
    let db = Connection::open_with_flags(&copy, OpenFlags::SQLITE_OPEN_READ_WRITE).unwrap();
    // Disable enforcement only on this writer to construct invalid input.
    db.execute_batch("PRAGMA ignore_check_constraints = ON; UPDATE holds SET protected = 2;")
        .unwrap();
    drop(db);
    let reader = open_existing(&copy).unwrap();
    let value: i64 = reader
        .query_one("SELECT protected FROM holds WHERE slot = 1", [], |row| {
            row.get(0)
        })
        .unwrap();
    assert_eq!(value, 2);
    assert!(!rows_match(&reader, FIRST).unwrap());
    drop(reader);

    // SQLite skips CHECK expressions when loading a read-only B-tree. Inspect
    // only the disposable copy through a fresh connection with writes disabled.
    let checker = Connection::open_with_flags(
        &copy,
        OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NOFOLLOW,
    )
    .unwrap();
    checker.execute_batch("PRAGMA query_only = ON;").unwrap();
    assert_eq!(
        checker
            .query_one("PRAGMA query_only", [], |row| row.get::<_, i64>(0))
            .unwrap(),
        1
    );
    let status: String = checker
        .query_one("PRAGMA integrity_check", [], |r| r.get(0))
        .unwrap();
    assert!(status.contains("CHECK constraint failed in holds"));
    assert!(check_integrity(&checker).is_err());
    drop(checker);
    assert!(snapshot_matches(&path, FIRST).unwrap());
}

#[test]
fn corrupted_copy_is_not_a_valid_empty_database() {
    let dir = Scratch::new();
    let path = dir.db();
    let db = seeded(&path);
    db.execute(APPEND, []).unwrap();
    drop(db);
    assert!(snapshot_matches(&path, BOTH).unwrap());
    let copy = dir.0.join("copy.sqlite");
    fs::copy(&path, &copy).unwrap();
    damage_header(&copy);
    assert_eq!(
        snapshot_matches(&copy, BOTH)
            .unwrap_err()
            .sqlite_error_code(),
        Some(ErrorCode::NotADatabase)
    );
    fs::copy(&path, &copy).unwrap();
    assert!(snapshot_matches(&copy, BOTH).unwrap());
    assert!(snapshot_matches(&path, BOTH).unwrap());
}

// The opt-in negative run must fail at the same assertion as a real broken
// fixture. The input is a private copy and never a caller-provided path.
#[test]
fn intact_copy_preserves_both_holds() {
    let dir = Scratch::new();
    let db = seeded(&dir.db());
    db.execute(APPEND, []).unwrap();
    drop(db);
    let copy = dir.0.join("control.sqlite");
    fs::copy(dir.db(), &copy).unwrap();
    if std::env::var("EVOLITE_STORAGE_CORRUPT_COPY").as_deref() == Ok("1") {
        damage_header(&copy);
    }
    assert!(snapshot_matches(&copy, BOTH).expect("cannot read both holds from the copy"));
}

// Use the actual governance schema and reader without constructing a payment.
// A null outpoint is only a probe of the guard's fail-closed branch.
fn assert_guard(directory: &Path, blocked: bool) {
    let reserve = saved_reserve(directory);
    assert_eq!(reserve.is_none(), blocked);
    let chain = Chain::default();
    chain.refresh_proposal_reserve(reserve);
    let probe = OutPoint::null();
    assert_eq!(
        chain
            .collateral()
            .allowing([probe])
            .guards_outpoint(&probe, 1),
        blocked
    );
}

fn create_journal(path: &Path) {
    let db = Connection::open(path).unwrap();
    db.execute_batch("PRAGMA journal_mode = WAL").unwrap();
    db.execute_batch(include_str!(
        "../../../crates/evolite-chain/src/governance/store/schema.sql"
    ))
    .unwrap();
    db.execute_batch(
        "INSERT INTO meta(id, network) VALUES (1, 'testnet'); PRAGMA user_version = 1;",
    )
    .unwrap();
}

#[test]
fn inspection_requires_each_distinct_database_under_the_root() {
    let dir = Scratch::new();
    let root = &dir.0;
    let folder = root.join("wallets").join("testnet");
    evolite_local::folders::create(&folder).unwrap();
    let wallet = folder.join("platform-wallet.db");
    let journal = root.join("governance-testnet.sqlite");
    drop(SqlitePersister::open(SqlitePersisterConfig::new(wallet.clone())).unwrap());
    create_journal(&journal);

    let inspect = |dbs: &[Connection]| -> Result<()> {
        let [wallet, journal] = dbs else {
            return Err(Error::QueryReturnedNoRows);
        };
        wallet.query_one(
            "SELECT count(*) FROM sqlite_schema WHERE type='table'
             AND name IN ('core_transactions','core_utxos') HAVING count(*)=2",
            [],
            |_| Ok(()),
        )?;
        journal.query_one(
            "SELECT 1 FROM meta WHERE id=1 AND network='testnet'",
            [],
            |_| Ok(()),
        )?;
        journal.query_one(
            "SELECT 1 FROM sqlite_schema WHERE type='table' AND name='own_proposals'",
            [],
            |_| Ok(()),
        )
    };
    let both = [wallet.as_path(), journal.as_path()];
    inspect_databases(root, &both, inspect).unwrap();
    assert!(inspect_databases(root, &[], |_| Ok(())).is_err());
    assert!(inspect_databases(root, &[&wallet], inspect).is_err());
    assert!(inspect_databases(root, &[&wallet, &wallet], |_| Ok(())).is_err());
    assert!(inspect_databases(&folder, &both, |_| Ok(())).is_err());
    assert!(inspect_databases(root, &[&journal, &wallet], inspect).is_err());
    let missing = root.join("missing.sqlite");
    assert!(inspect_databases(root, &[&wallet, &missing], |_| Ok(())).is_err());
    assert!(!missing.try_exists().unwrap());
    inspect_databases(root, &both, inspect).unwrap();
}

#[test]
fn damaged_or_incomplete_journal_blocks_even_explicit_selection() {
    let dir = Scratch::new();
    let name = "governance-testnet.sqlite";
    let path = dir.0.join(name);
    create_journal(&path);
    assert_guard(&dir.0, false);

    let copy = Scratch::new();
    let target = copy.0.join(name);
    fs::copy(&path, &target).unwrap();
    damage_header(&target);
    assert_guard(&copy.0, true);
    assert_eq!(
        open_existing(&target).unwrap_err().sqlite_error_code(),
        Some(ErrorCode::NotADatabase)
    );

    let incomplete = Scratch::new();
    let journal = incomplete.0.join(name);
    fs::copy(&path, &journal).unwrap();
    let writer = wal_writer(&journal);
    writer
        .execute_batch("BEGIN IMMEDIATE; DROP TABLE own_proposals;")
        .unwrap();
    assert_guard(&incomplete.0, false);
    writer.execute_batch("COMMIT").unwrap();
    check_integrity(&open_existing(&journal).unwrap()).unwrap();
    assert_guard(&incomplete.0, true);
    drop(writer);
    assert_guard(&incomplete.0, true);
    assert_guard(&dir.0, false);
}

#[test]
fn orphan_sidecars_do_not_authorize_an_empty_reserve() {
    for suffix in ["wal", "shm", "journal"] {
        let dir = Scratch::new();
        let path = dir.0.join("governance-testnet.sqlite");
        let sidecar = path.with_extension(format!("sqlite-{suffix}"));
        fs::write(&sidecar, b"incomplete").unwrap();
        assert_guard(&dir.0, true);
        assert!(!path.try_exists().unwrap());
        assert_eq!(fs::read(&sidecar).unwrap(), b"incomplete");
    }
}

#[test]
fn wallet_persister_refuses_corruption_and_reopens_after_close() {
    let dir = Scratch::new();
    let path = dir.0.join("platform-wallet.db");
    let open = |p: &Path| SqlitePersister::open(SqlitePersisterConfig::new(p.to_owned()));
    let store = Store::new(open(&path).unwrap(), path.clone());
    assert!(store.load().is_ok());
    assert!(open(&path).is_err());
    drop(store.close());
    assert!(store.load().is_err());

    let damaged = Scratch::new();
    let copy = damaged.0.join("platform-wallet.db");
    fs::copy(&path, &copy).unwrap();
    damage_header(&copy);
    assert_eq!(
        open_existing(&copy).unwrap_err().sqlite_error_code(),
        Some(ErrorCode::NotADatabase)
    );
    assert!(open(&copy).is_err(), "damaged store opened as a fresh one");
    let reopened = Store::new(open(&path).unwrap(), path.clone());
    assert!(reopened.load().is_ok());
    drop(reopened);
    check_integrity(&open_existing(&path).unwrap()).unwrap();
}

type FileStore = json_file::Store<Vec<u32>>;

fn assert_file(path: &Path, expected: &[u32]) {
    let reopened = FileStore::new(path.to_owned());
    assert_eq!(reopened.read(Vec::clone), expected);
    assert_eq!(reopened.state(), json_file::State::Readable);
    let bytes = fs::read(path).unwrap();
    assert_eq!(
        serde_json::from_slice::<Vec<u32>>(&bytes).unwrap(),
        expected
    );
}

#[test]
fn failed_write_and_buffer_flush_leave_the_live_file_intact() {
    let dir = Scratch::new();
    let path = dir.0.join("holds.json");
    json_file::save(&path, &[1]).unwrap();
    let staged = dir.0.join("staging");
    fs::write(&staged, b"[1,").unwrap();
    // Real OS write refusal and real buffered flush failure on a read-only
    // file. This does not inject a failure into the wallet's sync_all call.
    let mut read_only = File::open(&staged).unwrap();
    assert!(read_only.write_all(b"2]").is_err());
    assert_file(&path, &[1]);
    let mut buffered = BufWriter::with_capacity(32, read_only);
    buffered.write_all(b"2]").unwrap();
    assert_eq!(buffered.buffer(), b"2]");
    assert!(buffered.flush().is_err());
    let (file, pending) = buffered.into_parts();
    drop(file);
    assert_eq!(pending.unwrap(), b"2]");
    assert_eq!(fs::read(&staged).unwrap(), b"[1,");
    assert_file(&path, &[1]);
    json_file::save(&path, &[1, 2]).unwrap();
    assert_file(&path, &[1, 2]);
}

fn append_hold(store: &FileStore) -> std::result::Result<(), json_file::StoreError> {
    store.update(|holds| {
        holds.push(2);
        ((), true)
    })
}

#[test]
fn refused_rename_keeps_the_cached_value_and_cleans_up_staging() {
    let dir = Scratch::new();
    let path = dir.0.join("holds.json");
    json_file::save(&path, &[1]).unwrap();
    let store = FileStore::new(path.clone());
    assert_eq!(store.read(Vec::clone), [1]);

    // Park the original and make only the rename destination a directory.
    // The writer can still create and sync its sibling temporary file.
    let parked = dir.0.join("original.json");
    fs::rename(&path, &parked).unwrap();
    fs::create_dir(&path).unwrap();
    assert!(matches!(
        append_hold(&store),
        Err(json_file::StoreError::Write(_))
    ));
    assert_eq!(store.read(Vec::clone), [1]);
    assert!(path.is_dir());
    assert_eq!(fs::read_dir(&dir.0).unwrap().count(), 2);
    assert_file(&parked, &[1]);
    fs::remove_dir(&path).unwrap();
    fs::rename(&parked, &path).unwrap();
    assert_file(&path, &[1]);
    append_hold(&store).unwrap();
    assert_file(&path, &[1, 2]);
}

#[test]
fn replaced_file_survives_a_simulated_caller_error() {
    let dir = Scratch::new();
    let path = dir.0.join("holds.json");
    json_file::save(&path, &[1]).unwrap();
    let store = FileStore::new(path.clone());
    let (reply, caller) = mpsc::channel();
    append_hold(&store).unwrap();
    drop(caller);
    assert_eq!(reply.send(()), Err(mpsc::SendError(())));
    assert_eq!(store.read(Vec::clone), [1, 2]);
    drop(store);
    assert_file(&path, &[1, 2]);
}

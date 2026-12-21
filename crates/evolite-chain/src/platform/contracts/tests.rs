use super::*;
use crate::platform::tokens::info::test_contract;

fn folder(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "evolite-contracts-{tag}-{}-{:?}",
        std::process::id(),
        std::thread::current().id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    dir.join("contracts").join("testnet").join("contracts.db")
}

fn contract(n: u8, decimals: u8) -> Arc<DataContract> {
    Arc::new(test_contract(
        [n; 32],
        [9; 32],
        &[("coffee", decimals), ("tea", 0)],
    ))
}

/// A row says the network's protocol as the SDK sees it at the write — 14 on mainnet
/// while this build's newest is 15 — and the newest known before one is set.
#[test]
fn a_row_says_the_networks_protocol() {
    let path = folder("protocol");
    let cache = ContractCache::new(path.clone());
    let row = |n: u8| -> u32 {
        Connection::open(&path)
            .unwrap()
            .query_row(
                "SELECT protocol FROM contract WHERE id = ?1",
                params![[n; 32].as_slice()],
                |r| r.get(0),
            )
            .unwrap()
    };
    cache.put(contract(21, 0), 1).unwrap();
    assert_eq!(
        row(21),
        dpp::version::PlatformVersion::latest().protocol_version,
        "no SDK yet"
    );
    let seen = Arc::new(std::sync::atomic::AtomicU32::new(14));
    let now = seen.clone();
    cache.set_protocol(Box::new(move || {
        now.load(std::sync::atomic::Ordering::Relaxed)
    }));
    cache.put(contract(22, 0), 1).unwrap();
    assert_eq!(row(22), 14, "mainnet on 14");
    seen.store(15, std::sync::atomic::Ordering::Relaxed);
    cache.put(contract(23, 0), 1).unwrap();
    assert_eq!(row(23), 15, "asked at each write: the network moved to 15");
}

/// A contract put in is read back, by this cache (proved in this run) and by another opened on
/// the same file later — the next start — as the same version, not proved.
#[test]
fn a_contract_kept_reads_back_and_is_not_proved_after_a_restart() {
    let path = folder("roundtrip");
    let cache = ContractCache::new(path.clone());
    let kept = cache.put(contract(1, 2), 1_000).unwrap();
    assert!(kept.proved);
    let id = Identifier::from([1; 32]);
    let here = cache.get(&id).expect("kept");
    assert!(here.proved, "proved in this run");
    assert_eq!(here.version, kept.version);
    let next = ContractCache::new(path.clone());
    let read = next.get(&id).expect("on the disk");
    assert!(!read.proved, "the disk is not a proof");
    assert_eq!(read.version, kept.version);
    assert_eq!(read.checked_at, 1_000);
    assert_eq!(next.counts().0, 1);
    let _ = std::fs::remove_dir_all(path.parent().unwrap().parent().unwrap().parent().unwrap());
}

/// Condition 1: bytes rewritten on the disk under the same version (the decimals) are
/// read — and say they are not proved, so a write takes the network's.
#[test]
fn bytes_changed_on_the_disk_are_not_proved() {
    let path = folder("tampered");
    let cache = ContractCache::new(path.clone());
    cache.put(contract(2, 2), 1_000).unwrap();
    cache.close();
    let forged = crate::platform::tokens::info::contract_bytes(&contract(2, 8)).unwrap();
    let conn = Connection::open(&path).unwrap();
    conn.execute(
        "UPDATE contract SET bytes = ?1 WHERE id = ?2",
        params![forged, Identifier::from([2; 32]).as_slice()],
    )
    .unwrap();
    drop(conn);
    let next = ContractCache::new(path.clone());
    let read = next.get(&Identifier::from([2; 32])).unwrap();
    assert!(!read.proved);
    assert!(
        decide(Some(&read), 1_000, 600, true) == Next::Fetch,
        "a write fetches it whatever the version"
    );
    let _ = std::fs::remove_dir_all(path.parent().unwrap().parent().unwrap().parent().unwrap());
}

/// Condition 1: a token row moved on the disk to another contract or position gives no
/// configuration: the contract's own token id at that position decides.
#[test]
fn a_token_row_changed_on_the_disk_gives_no_settings() {
    let path = folder("position");
    let cache = ContractCache::new(path.clone());
    let a = cache.put(contract(3, 2), 1_000).unwrap();
    cache.put(contract(4, 6), 1_000).unwrap();
    let token = a.contract.token_id(0).unwrap();
    assert!(cache.token_configuration(&token).is_some());
    assert_eq!(
        cache.token_configuration(&token),
        a.token_configuration(&token),
        "the kept contract's own"
    );
    let conn = Connection::open(&path).unwrap();
    conn.execute(
        "UPDATE token SET contract_id = ?1 WHERE token_id = ?2",
        params![Identifier::from([4; 32]).as_slice(), token.as_slice()],
    )
    .unwrap();
    drop(conn);
    assert!(
        cache.token_configuration(&token).is_none(),
        "not the other contract's token"
    );
    let _ = std::fs::remove_dir_all(path.parent().unwrap().parent().unwrap().parent().unwrap());
}

/// Fail the open without holding a file handle: even on Windows a mistaken rename would succeed.
#[test]
fn temporary_open_failures_leave_the_contracts_and_search_pass_in_place() {
    use rusqlite::ffi;

    let path = folder("retry");
    let cache = ContractCache::new(path.clone());
    cache
        .put_with_pass(
            vec![contract(7, 0)],
            1_000,
            Some(("token_search", b"page-1")),
        )
        .unwrap();
    drop(cache);
    let cache = ContractCache::new(path.clone());
    for code in [
        ffi::SQLITE_BUSY,
        ffi::SQLITE_LOCKED,
        ffi::SQLITE_FULL,
        ffi::SQLITE_IOERR,
        ffi::SQLITE_CANTOPEN,
        ffi::SQLITE_READONLY,
    ] {
        let mut attempts = 0;
        let result = cache.open_with_recovery(|_| {
            attempts += 1;
            Err(rusqlite::Error::SqliteFailure(ffi::Error::new(code), None))
        });
        assert_eq!(
            result.unwrap_err().sqlite_error_code(),
            Some(ffi::Error::new(code).code)
        );
        assert_eq!(attempts, 1);
        assert!(path.is_file());
    }
    for entry in std::fs::read_dir(path.parent().unwrap()).unwrap() {
        let name = entry.unwrap().file_name();
        assert!(!name.to_string_lossy().contains(".unreadable-"), "{name:?}");
    }
    assert_eq!(cache.pass("token_search").as_deref(), Some(&b"page-1"[..]));
    assert_eq!(
        cache.get(&Identifier::from([7; 32])).unwrap().checked_at,
        1_000
    );
    cache.close();
    let _ = std::fs::remove_dir_all(path.parent().unwrap().parent().unwrap().parent().unwrap());
}

/// Report a corrupt database on the first open and use SQLite for any retry.
fn report_corruption(cache: &ContractCache) -> rusqlite::Result<Connection> {
    use rusqlite::ffi;

    let mut first = true;
    cache.open_with_recovery(|path| {
        if std::mem::take(&mut first) {
            let error = ffi::Error::new(ffi::SQLITE_CORRUPT);
            return Err(rusqlite::Error::SqliteFailure(error, None));
        }
        open(path)
    })
}

/// The main file is temporarily unavailable at rename time. Its journals must stay with it,
/// and the same cache must still be able to recover when the file is available again.
#[test]
fn a_failed_move_can_be_retried_without_separating_the_journals() {
    let path = folder("retry-move");
    let cache = ContractCache::new(path.clone());
    let dir = path.parent().unwrap();
    std::fs::create_dir_all(dir).unwrap();
    let wal = dir.join("contracts.db-wal");
    let shm = dir.join("contracts.db-shm");
    std::fs::write(&wal, b"wal").unwrap();
    std::fs::write(&shm, b"shm").unwrap();
    // Missing source forces rename to fail even with elevated privileges.
    assert_eq!(
        report_corruption(&cache).unwrap_err().sqlite_error_code(),
        Some(ErrorCode::DatabaseCorrupt)
    );
    assert_eq!(std::fs::read(&wal).unwrap(), b"wal");
    assert_eq!(std::fs::read(&shm).unwrap(), b"shm");

    std::fs::write(&path, b"broken").unwrap();
    report_corruption(&cache)
        .unwrap()
        .execute("INSERT INTO pass VALUES ('search', X'02')", [])
        .unwrap();
    drop(report_corruption(&cache).unwrap());
    assert_eq!(cache.pass("search"), Some(vec![2]));
    cache.close();
    let archived: Vec<_> = std::fs::read_dir(dir)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|file| file.to_string_lossy().contains(".unreadable-"))
        .map(|file| std::fs::read(file).unwrap())
        .collect();
    assert_eq!(archived.len(), 3);
    for bytes in [b"broken".as_slice(), b"wal", b"shm"] {
        assert!(archived.iter().any(|data| data == bytes));
    }
    let _ = std::fs::remove_dir_all(dir.parent().unwrap().parent().unwrap());
}

/// Both slots saw the same corruption. The second report must not displace the replacement.
#[test]
fn corruption_is_recovered_only_once_across_reader_and_writer() {
    let path = folder("corrupt");
    let cache = ContractCache::new(path.clone());
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(&path, b"broken").unwrap();
    report_corruption(&cache)
        .unwrap()
        .execute("INSERT INTO pass VALUES ('search', X'01')", [])
        .unwrap();
    drop(report_corruption(&cache).unwrap());
    assert_eq!(cache.pass("search"), Some(vec![1]));
    cache.close();
    let _ = std::fs::remove_dir_all(path.parent().unwrap().parent().unwrap().parent().unwrap());
}

/// A file that is not a database is set aside with what it held, and a new one is made.
#[test]
fn a_file_that_does_not_open_is_set_aside() {
    let path = folder("broken");
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(
        &path,
        b"not sqlite, and long enough to be read as a header ...........",
    )
    .unwrap();
    let cache = ContractCache::new(path.clone());
    cache.put(contract(5, 0), 1_000).unwrap();
    let aside: Vec<_> = std::fs::read_dir(path.parent().unwrap())
        .unwrap()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| n.starts_with("contracts.db.unreadable-"))
        .collect();
    assert_eq!(aside.len(), 1, "{aside:?}");
    assert!(cache.get(&Identifier::from([5; 32])).is_some());
    let _ = std::fs::remove_dir_all(path.parent().unwrap().parent().unwrap().parent().unwrap());
}

/// Condition 2: a write under way (its transaction open) does not hold the provider's
/// read: the read answers while the transaction is still open, with the last committed row.
/// Not timed by the wall clock (: 500 ms ran out under two full checks at once): a
/// read that waited for the writer's lock would give up after [`BUSY`] with nothing, and one
/// on the writer's connection would see the uncommitted row.
#[test]
fn a_write_under_way_does_not_hold_the_provider() {
    let path = folder("busy");
    let cache = ContractCache::new(path.clone());
    cache.put(contract(6, 0), 1_000).unwrap();
    let id = Identifier::from([6; 32]);
    // Out of memory, so the read goes to the file.
    cache.decoded.lock().unwrap().map.clear();
    let mut writer = cache.writer.lock().unwrap();
    let conn = cache.connection(&mut writer).unwrap();
    let tx = conn.transaction().unwrap();
    tx.execute(
        "UPDATE contract SET checked_at = 5 WHERE id = ?1",
        params![id.as_slice()],
    )
    .unwrap();
    // The transaction is open on this thread until `drop(tx)` below.
    let read = cache
        .try_get(&id)
        .expect("answered while the write is under way");
    assert_eq!(
        read.checked_at, 1_000,
        "the last committed row, not the write's"
    );
    drop(tx);
    drop(writer);
    let _ = std::fs::remove_dir_all(path.parent().unwrap().parent().unwrap().parent().unwrap());
}

/// Condition 4: at most [`DECODED`] contracts are kept decoded.
#[test]
fn the_decoded_contracts_are_bounded() {
    let mut d = Decoded::default();
    let c = Cached {
        version: 1,
        contract: contract(7, 0),
        checked_at: 0,
        proved: true,
        version_checked: true,
    };
    for n in 0..(DECODED + 40) {
        let mut id = [0u8; 32];
        id[..8].copy_from_slice(&(n as u64).to_le_bytes());
        d.put(Identifier::from(id), c.clone());
    }
    assert_eq!(d.map.len(), DECODED);
    assert_eq!(d.order.len(), DECODED);
}

/// The file beside the network's SPV folder.
#[test]
fn the_file_is_per_network_beside_spv() {
    let spv = Path::new("data").join("spv").join("testnet");
    assert_eq!(
        path_beside_spv(&spv),
        Path::new("data")
            .join("contracts")
            .join("testnet")
            .join("contracts.db")
    );
}

/// What to do before using a contract (review condition 1, design «fresh»).
#[test]
fn the_rule_before_use() {
    let c = Cached {
        version: 3,
        contract: contract(8, 0),
        checked_at: 1_000,
        proved: true,
        version_checked: true,
    };
    assert!(decide(None, 1_000, 60, false) == Next::Fetch);
    assert!(decide(Some(&c), 1_030, 60, false) == Next::Use);
    assert!(decide(Some(&c), 1_061, 60, false) == Next::CheckVersion);
    assert!(
        decide(Some(&c), 1_000, 0, false) == Next::CheckVersion,
        "0: always checked"
    );
    let disk = Cached {
        proved: false,
        ..c.clone()
    };
    assert!(
        decide(Some(&disk), 1_000, 60, false) == Next::Use,
        "a read may use the disk"
    );
    assert!(
        decide(Some(&disk), 1_000, 60, true) == Next::Fetch,
        "a write may not"
    );
    assert!(
        decide(Some(&c), 1_000, 0, true) == Next::CheckVersion,
        "proved this run: the version"
    );
}

/// Condition 10: the pass row and its page's contracts are one transaction — a page that
/// fails to be kept leaves the pass where it was, so a cut never moves it past a page not kept.
#[test]
fn a_page_and_its_pass_are_kept_together_or_not_at_all() {
    let path = folder("pass");
    let cache = ContractCache::new(path.clone());
    cache
        .put_with_pass(
            vec![contract(10, 0)],
            1_000,
            Some(("token_search", b"page-1")),
        )
        .unwrap();
    assert_eq!(cache.pass("token_search").as_deref(), Some(&b"page-1"[..]));
    // The next page's second contract cannot be written: neither it, nor the first, nor the
    // pass moves.
    {
        let mut writer = cache.writer.lock().unwrap();
        cache
            .connection(&mut writer)
            .unwrap()
            .execute_batch(&format!(
                "CREATE TRIGGER refuse BEFORE INSERT ON contract WHEN NEW.id = X'{}'
                 BEGIN SELECT RAISE(ABORT, 'cut'); END;",
                "0c".repeat(32)
            ))
            .unwrap();
    }
    assert!(
        cache
            .put_with_pass(
                vec![contract(11, 0), contract(12, 0)],
                1_001,
                Some(("token_search", b"page-2")),
            )
            .is_err()
    );
    assert_eq!(cache.pass("token_search").as_deref(), Some(&b"page-1"[..]));
    let next = ContractCache::new(path.clone());
    assert!(
        next.get(&Identifier::from([11; 32])).is_none(),
        "not half a page"
    );
    assert!(next.get(&Identifier::from([10; 32])).is_some());
    let _ = std::fs::remove_dir_all(path.parent().unwrap().parent().unwrap().parent().unwrap());
}

/// Only the contracts that fit the NFT profile are listed, each checked
/// once and its verdict kept (the next cache on the same file decodes nothing); a contract put
/// again with a new body is checked again.
#[test]
fn the_nft_contracts_are_those_that_fit_checked_once() {
    use crate::platform::workshop_read::profile::tests as p;
    let path = folder("nft-match");
    let cache = ContractCache::new(path.clone());
    let fits = Arc::new(p::contract(&p::schema(), true).unwrap());
    let not_readonly = contract(2, 0);
    cache.put(fits.clone(), 1).unwrap();
    cache.put(not_readonly, 1).unwrap();
    assert_eq!(cache.nft_contracts(), vec![(fits.id(), "nft".to_owned())]);
    assert_eq!(cache.nft_contracts().len(), 1, "asked again: the same");

    // The verdicts are on the file: a new cache lists the same without the bodies decoded.
    let again = ContractCache::new(path);
    assert_eq!(again.nft_contracts(), vec![(fits.id(), "nft".to_owned())]);
    let unchecked: i64 = {
        let mut reader = again.reader.lock().unwrap();
        again
            .connection(&mut reader)
            .unwrap()
            .query_row(
                "SELECT COUNT(*) FROM contract WHERE id NOT IN (SELECT contract_id FROM nft_match)",
                [],
                |r| r.get(0),
            )
            .unwrap()
    };
    assert_eq!(unchecked, 0, "every contract has its verdict");

    // A new body drops its verdict.
    again.put(fits.clone(), 2).unwrap();
    assert_eq!(again.nft_contracts(), vec![(fits.id(), "nft".to_owned())]);
}

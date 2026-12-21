//! Offline wallet-folder migration, store replay and local backup recovery.
//! The parent owns all evidence and checks it after each child has exited.

mod ledger;
mod local;

use std::{
    collections::BTreeMap,
    fs, io,
    path::{Path, PathBuf},
};

use evolite_local::wallets;
use sha2::{Digest, Sha512};
use zeroize::Zeroizing;

use super::process::{self, Harness, Stop};
use ledger::Action;

const CHILD: &str = "reliability::migration::migration_child";
// migrate only checks for the file. Never construct or unlock a phrase vault.
const MARKER: &[u8] = b"opaque synthetic vault sentinel";

fn seed() -> Zeroizing<[u8; 64]> {
    Zeroizing::new(Sha512::digest(b"evolite/offline/migration/fixture/v1").into())
}

fn prepare(dir: &Path) {
    evolite_local::folders::create(dir).unwrap();
    fs::write(dir.join("wallet.json"), MARKER).unwrap();
}

fn run_store(root: &Path, dir: &Path, action: Action) {
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap()
        .block_on(ledger::run(root, dir, action));
}

#[test]
#[ignore = "only the process supervisor can supply a scenario"]
fn migration_child() {
    process::child(|ctx| {
        let root = ctx.root();
        let network = wallets::network_dir(root);
        match ctx.phase() {
            "source" => {
                prepare(&network);
                run_store(root, &network, Action::Original);
                local::create(&network);
                local::write_copy(&network, root);
            }
            "first-rename" => {
                // There is no hook inside migrate. Stage its documented first
                // rename, then interrupt the process before the new directory.
                fs::rename(&network, network.with_extension("moving")).unwrap();
                ctx.barrier();
            }
            "before-index" => {
                wallets::migrate(root).unwrap();
                ctx.barrier();
            }
            phase => {
                wallets::migrate(root).unwrap();
                let index = wallets::load(root);
                assert_eq!(index.wallets.len(), 1);
                let dir = wallets::wallet_dir(root, &index.current().unwrap().id);
                match phase {
                    "reopen" => {
                        run_store(root, &dir, Action::Reopen);
                        local::check(&dir);
                    }
                    "seed-only" => run_store(root, &dir, Action::SeedOnly),
                    "rescan" => run_store(root, &dir, Action::ReplayBlock),
                    "after-notes" => local::merge(ctx, &dir),
                    "finish-restore" | "repeat-restore" => {
                        run_store(root, &dir, Action::Reopen);
                        local::merge(ctx, &dir);
                    }
                    _ => panic!("unknown migration phase"),
                }
            }
        }
    });
}

// Never call load in the observer: it could repair a missing or stale index.
fn only_folder(root: &Path, indexed: bool) -> PathBuf {
    let dir = wallets::network_dir(root);
    assert!(!dir.with_extension("moving").try_exists().unwrap());
    let entries: Vec<_> = fs::read_dir(&dir)
        .unwrap()
        .map(|e| e.unwrap().path())
        .collect();
    assert_eq!(
        entries.len(),
        1 + usize::from(indexed),
        "unexpected network entries"
    );
    let folder = entries
        .iter()
        .find(|p| p.is_dir())
        .expect("missing wallet folder");
    let name = folder.file_name().unwrap().to_str().unwrap();
    assert!(wallets::is_id(name));
    assert!(fs::read(folder.join("wallet.json")).unwrap() == MARKER);
    let path = dir.join("wallets.json");
    assert_eq!(path.try_exists().unwrap(), indexed);
    if indexed {
        let index: serde_json::Value = serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
        let rows = index["wallets"].as_array().unwrap();
        assert!(
            matches!(rows.as_slice(), [row] if row["id"] == name),
            "wrong wallet index"
        );
    }
    folder.clone()
}

// Compare the entire closed fixture before any reader can touch SQLite sidecars.
fn inventory(dir: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
    fs::read_dir(dir)
        .unwrap()
        .map(|entry| {
            let path = entry.unwrap().path();
            assert!(path.is_file());
            (
                path.strip_prefix(dir).unwrap().to_owned(),
                fs::read(path).unwrap(),
            )
        })
        .collect()
}

fn close(harness: Harness) -> io::Result<()> {
    let root = harness.root().to_owned();
    harness.close()?;
    assert!(!root.try_exists()?);
    Ok(())
}

fn migrate(interrupt_first: bool) -> io::Result<()> {
    let mut harness = Harness::new()?;
    let root = harness.root().to_owned();
    harness.run(CHILD, "source", Stop::Finish)?;
    let legacy = wallets::network_dir(&root);
    ledger::inspect(&root, &legacy, true);
    local::check(&legacy);
    let before = inventory(&legacy);
    if interrupt_first {
        harness.run(CHILD, "first-rename", Stop::Crash)?;
        assert!(!legacy.try_exists()?);
        assert!(
            inventory(&legacy.with_extension("moving")) == before,
            "first rename lost data"
        );
    }
    harness.run(CHILD, "before-index", Stop::Crash)?;
    let migrated = only_folder(&root, false);
    assert!(
        inventory(&migrated) == before,
        "migration changed wallet files"
    );
    ledger::inspect(&root, &migrated, true);
    for _ in 0..2 {
        harness.run(CHILD, "reopen", Stop::Finish)?;
        assert!(only_folder(&root, true) == migrated, "wallet moved again");
        ledger::inspect(&root, &migrated, true);
        local::check(&migrated);
        for file in [local::NOTES, local::BOOK] {
            assert!(fs::read(migrated.join(file))? == before[Path::new(file)]);
        }
    }
    close(harness)
}

#[test]
fn crash_before_index_preserves_the_original_wallet() -> io::Result<()> {
    migrate(false)
}

#[test]
fn crash_during_migration_recovery_keeps_every_file() -> io::Result<()> {
    migrate(true)
}

#[test]
fn rescan_restores_the_credit_but_only_backup_restores_local_records() -> io::Result<()> {
    let mut source = Harness::new()?;
    source.run(CHILD, "source", Stop::Finish)?;
    ledger::inspect(source.root(), &wallets::network_dir(source.root()), true);
    let block = fs::read(source.root().join(ledger::BLOCK))?;
    let copy = local::copy_bytes(source.root());
    close(source)?;

    // No original folder survives. Supply the block and the archive separately.
    let mut fresh = Harness::new()?;
    let root = fresh.root().to_owned();
    let dir = wallets::wallet_dir(&root, &wallets::new_id(&root));
    prepare(&dir);
    fresh.run(CHILD, "seed-only", Stop::Finish)?;
    assert!(only_folder(&root, true) == dir);
    ledger::inspect(&root, &dir, false);
    local::absent(&dir);

    fs::write(root.join(ledger::BLOCK), &block)?;
    fresh.run(CHILD, "rescan", Stop::Finish)?;
    ledger::inspect(&root, &dir, true);
    local::absent(&dir);

    fs::write(root.join(local::ARCHIVE), &copy)?;
    fresh.run(CHILD, "after-notes", Stop::Crash)?;
    local::check_partial(&root, &dir);
    ledger::inspect(&root, &dir, true);
    let notes = fs::read(dir.join(local::NOTES))?;
    for phase in ["finish-restore", "repeat-restore"] {
        fresh.run(CHILD, phase, Stop::Finish)?;
        assert!(only_folder(&root, true) == dir);
        ledger::inspect(&root, &dir, true);
        local::check(&dir);
        assert!(
            fs::read(dir.join(local::NOTES))? == notes,
            "notes rewritten on retry"
        );
        assert!(fs::read(root.join(local::ARCHIVE))? == copy);
        assert!(fs::read(root.join(ledger::BLOCK))? == block);
    }
    close(fresh)
}

#[test]
fn incomplete_or_corrupt_backup_cannot_pass_as_a_full_copy() -> io::Result<()> {
    let harness = Harness::new()?;
    let root = harness.root();
    let dir = wallets::network_dir(root);
    prepare(&dir);
    local::create(&dir);
    local::write_copy(&dir, root);
    let before = inventory(&dir);
    let original = local::copy_bytes(root);
    local::unavailable_notes(&dir);
    local::controls(root, &original);
    assert!(inventory(&dir) == before);
    assert!(local::copy_bytes(root) == original);
    local::check(&dir);
    close(harness)
}

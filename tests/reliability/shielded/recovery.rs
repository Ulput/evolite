use super::*;
use platform_wallet::wallet::shielded::{FileShieldedStoreError, store::PendingRedrive};
use rusqlite::{Connection, OpenFlags};

const CHILD: &str = "reliability::shielded::recovery::pool_child";
const INPUT: u64 = 800_000_000;
const OTHER: u64 = 300_000_000;

fn branch(store: &mut Store, tail: u8) -> Tag {
    assert_eq!(store.tree_size().unwrap(), 0);
    for index in [1, tail] {
        store.append_commitment(&tag(index), true).unwrap();
    }
    store.checkpoint_tree(2).unwrap();
    assert_eq!(store.tree_size().unwrap(), 2);
    assert!(store.witness(0).unwrap().is_some());
    store.tree_anchor().unwrap()
}

fn arm(store: &mut Store, anchor: Tag) {
    let nf = tag(101);
    assert!(store.mark_pending_by(account(), &nf, 7).unwrap());
    store
        .set_pending_spend(account(), &nf, anchor, tag(9), None)
        .unwrap();
    store
        .arm_redrive(
            account(),
            PendingRedrive {
                activity_id: tag(9),
                anchor,
                nullifiers: vec![nf],
                // Opaque local sentinel. Never decoded as a payment or submitted.
                st_bytes: vec![1],
                attempts: 0,
                anchor_height: None,
                identity_nonce_finalized: false,
                identity_user_abandoned: false,
            },
        )
        .unwrap();
}

fn check_guard(store: &Store, anchor: Tag, height: Option<u64>) {
    let records = store.pending_redrives(account()).unwrap();
    assert_eq!(records.len(), 1);
    let record = &records[0];
    assert!(record.anchor == anchor && record.activity_id == tag(9));
    assert!(record.nullifiers == [tag(101)] && record.st_bytes == [1]);
    assert_eq!((record.anchor_height, record.attempts), (height, 0));
    let pending = store.stale_pending_spends(account()).unwrap();
    assert!(pending == [(tag(101), anchor, Some(tag(9)), height)]);
}

fn observe_guard(harness: &Harness, height: Option<u64>) -> io::Result<Tag> {
    storage::inspect_databases(harness.root(), &[&harness.db_path()], |db| {
        // query_one also rejects a second, even unrelated, retry row.
        db[0].query_one(
            "SELECT anchor, anchor_height, nullifiers, activity_id, st_bytes, attempts
             FROM shielded_pending_spends",
            [],
            |row| {
                let stored_height = row
                    .get::<_, Option<i64>>(1)?
                    .map(|value| {
                        u64::try_from(value)
                            .map_err(|_| rusqlite::Error::IntegralValueOutOfRange(1, value))
                    })
                    .transpose()?;
                assert_eq!(stored_height, height);
                assert!(row.get::<_, Vec<u8>>(2)? == tag(101));
                assert!(row.get::<_, Vec<u8>>(3)? == tag(9));
                assert!(row.get::<_, Vec<u8>>(4)? == [1]);
                assert_eq!(row.get::<_, u32>(5)?, 0);
                Ok(row.get::<_, Vec<u8>>(0)?.try_into().expect("anchor width"))
            },
        )
    })
}

fn no_guard(harness: &Harness) -> io::Result<()> {
    storage::inspect_databases(harness.root(), &[&harness.db_path()], |db| {
        let rows: i64 =
            db[0].query_one("SELECT COUNT(*) FROM shielded_pending_spends", [], |row| {
                row.get(0)
            })?;
        assert_eq!(rows, 0, "resolved retry row survived");
        Ok(())
    })
}

fn scan_branch(store: &mut Store, tail: u8, value: u64) {
    store.save_note(account(), &receipt(1, 0, INPUT)).unwrap();
    store
        .save_note(account(), &receipt(tail, 1, value))
        .unwrap();
}

#[test]
#[ignore = "only the process supervisor can supply a scenario"]
fn pool_child() {
    process::child(|ctx| {
        let mut store = Store::open_path(ctx.db_path(), 8).unwrap();
        match ctx.phase() {
            "armed" => {
                let anchor = branch(&mut store, 2);
                scan_branch(&mut store, 2, OTHER);
                arm(&mut store, anchor);
                store.note_anchor_recorded(account(), &anchor, 42).unwrap();
                check_guard(&store, anchor, Some(42));
                check_notes(&store, &[(1, INPUT, false), (2, OTHER, false)], &[2], OTHER);
                ctx.barrier();
            }
            "landed" | "rescan" => {
                assert_eq!(store.tree_size().unwrap(), 2);
                assert!(store.get_all_notes(account()).unwrap().is_empty());
                scan_branch(&mut store, 2, OTHER);
                if ctx.phase() == "landed" {
                    check_guard(&store, store.tree_anchor().unwrap(), Some(42));
                    check_notes(&store, &[(1, INPUT, false), (2, OTHER, false)], &[2], OTHER);
                } else {
                    assert!(store.pending_redrives(account()).unwrap().is_empty());
                }
                assert!(store.mark_spent(account(), &tag(101)).unwrap());
                assert!(!store.mark_spent(account(), &tag(101)).unwrap());
                check_notes(&store, &[(1, INPUT, true), (2, OTHER, false)], &[2], OTHER);
                assert!(store.stale_pending_spends(account()).unwrap().is_empty());
                assert!(store.pending_redrives(account()).unwrap().is_empty());
                if ctx.phase() == "landed" {
                    ctx.barrier();
                }
            }
            _ => panic!("unexpected pool phase"),
        }
    });
}

fn restart(crash: bool) -> io::Result<()> {
    let mut harness = Harness::new()?;
    let stop = || if crash { Stop::Crash } else { Stop::Resume };
    harness.run(CHILD, "armed", stop())?;
    let saved = observe_guard(&harness, Some(42))?;
    {
        let mut store = open(&harness);
        assert!(store.tree_anchor().unwrap() == saved);
        scan_branch(&mut store, 2, OTHER);
        assert!(
            !store
                .clear_pending_reserved_by(account(), &tag(101), 7)
                .unwrap()
        );
        assert!(!store.mark_pending_by(account(), &tag(101), 8).unwrap());
        check_guard(&store, saved, Some(42));
        check_notes(&store, &[(1, INPUT, false), (2, OTHER, false)], &[2], OTHER);
    }
    harness.run(CHILD, "landed", stop())?;
    no_guard(&harness)?;
    for _ in 0..2 {
        harness.run(CHILD, "rescan", Stop::Finish)?;
        no_guard(&harness)?;
    }
    finish(harness)
}

#[test]
fn crashes_after_arming_and_spending_preserve_one_effect() -> io::Result<()> {
    restart(true)
}

#[test]
fn clean_exits_preserve_the_same_reservation_and_spend() -> io::Result<()> {
    restart(false)
}

#[test]
fn replaced_tip_cannot_release_an_unresolved_spend() -> io::Result<()> {
    let mut harness = Harness::new()?;
    harness.run(CHILD, "armed", Stop::Crash)?;
    let old = observe_guard(&harness, Some(42))?;
    let mut store = open(&harness);
    assert!(store.tree_anchor().unwrap() == old);
    // Replace the orphaned tail before reloading any notes. Reset only the
    // shared tree: a new root is not proof of pruning or non-delivery.
    store.reset_commitment_tree().unwrap();
    let new = branch(&mut store, 3);
    assert!(old != new);
    store.note_anchor_recorded(account(), &new, 45).unwrap();
    store.note_anchor_recorded(account(), &old, 39).unwrap();
    check_guard(&store, old, Some(42));
    drop(store);
    assert!(observe_guard(&harness, Some(42))? == old);
    let mut store = open(&harness);
    assert!(store.tree_anchor().unwrap() == new);
    assert_eq!(store.last_synced_note_index(account()).unwrap(), 0);
    store.save_note(account(), &receipt(1, 0, INPUT)).unwrap();
    assert_eq!(
        store.spendable_balance(account()).unwrap(),
        0,
        "stale anchor released the common input"
    );
    check_notes(&store, &[(1, INPUT, false)], &[], 0);
    scan_branch(&mut store, 3, 70_000_000);
    store.set_last_synced_note_index(account(), 2).unwrap();
    assert_eq!(store.last_synced_note_index(account()).unwrap(), 2);
    check_notes(
        &store,
        &[(1, INPUT, false), (3, 70_000_000, false)],
        &[3],
        70_000_000,
    );
    check_guard(&store, old, Some(42));
    assert!(store.mark_spent(account(), &tag(101)).unwrap());
    assert!(!store.clear_pending(account(), &tag(101)).unwrap());
    check_notes(
        &store,
        &[(1, INPUT, true), (3, 70_000_000, false)],
        &[3],
        70_000_000,
    );
    drop(store);
    no_guard(&harness)?;
    finish(harness)
}

#[test]
fn failed_anchor_write_holds_until_explicit_resolution() -> io::Result<()> {
    let harness = Harness::new()?;
    let mut store = open(&harness);
    let anchor = branch(&mut store, 2);
    scan_branch(&mut store, 2, OTHER);
    arm(&mut store, anchor);
    let db =
        Connection::open_with_flags(harness.db_path(), OpenFlags::SQLITE_OPEN_READ_WRITE).unwrap();
    db.execute_batch(
        "CREATE TRIGGER reject_height BEFORE UPDATE OF anchor_height
        ON shielded_pending_spends BEGIN SELECT RAISE(ABORT, 'fixture height fault'); END;",
    )
    .unwrap();
    assert!(matches!(store.note_anchor_recorded(account(), &anchor, 42),
        Err(FileShieldedStoreError::Storage(message)) if message.contains("fixture height fault")));
    check_guard(&store, anchor, None);
    check_notes(&store, &[(1, INPUT, false), (2, OTHER, false)], &[2], OTHER);
    db.execute_batch("DROP TRIGGER reject_height").unwrap();
    drop(db);
    drop(store);
    assert!(observe_guard(&harness, None)? == anchor);
    let mut store = open(&harness);
    scan_branch(&mut store, 2, OTHER);
    store.note_anchor_recorded(account(), &tag(90), 44).unwrap();
    check_guard(&store, anchor, None);
    store.note_anchor_recorded(account(), &anchor, 45).unwrap();
    check_guard(&store, anchor, Some(45));
    drop(store);
    assert!(observe_guard(&harness, Some(45))? == anchor);
    let mut store = open(&harness);
    scan_branch(&mut store, 2, OTHER);
    check_guard(&store, anchor, Some(45));
    // External prune verdict supplied here. The private SDK evidence check
    // cannot be driven from this test; exercise the real resolution write.
    assert!(store.clear_pending(account(), &tag(101)).unwrap());
    assert!(!store.clear_pending(account(), &tag(101)).unwrap());
    assert!(store.mark_pending_by(account(), &tag(101), 8).unwrap());
    assert!(
        !store
            .clear_pending_reserved_by(account(), &tag(101), 7)
            .unwrap()
    );
    check_notes(&store, &[(1, INPUT, false), (2, OTHER, false)], &[2], OTHER);
    assert!(
        store
            .clear_pending_reserved_by(account(), &tag(101), 8)
            .unwrap()
    );
    drop(store);
    no_guard(&harness)?;
    let mut store = open(&harness);
    scan_branch(&mut store, 2, OTHER);
    check_notes(
        &store,
        &[(1, INPUT, false), (2, OTHER, false)],
        &[1, 2],
        1_100_000_000,
    );
    drop(store);
    finish(harness)
}

#[test]
fn truncated_anchor_blocks_reopen_without_erasing_the_guard() -> io::Result<()> {
    let harness = Harness::new()?;
    let mut store = open(&harness);
    let anchor = branch(&mut store, 2);
    scan_branch(&mut store, 2, OTHER);
    arm(&mut store, anchor);
    drop(store);
    assert!(observe_guard(&harness, None)? == anchor);
    let db =
        Connection::open_with_flags(harness.db_path(), OpenFlags::SQLITE_OPEN_READ_WRITE).unwrap();
    assert_eq!(
        db.execute(
            "UPDATE shielded_pending_spends SET anchor = substr(anchor, 1, 31)",
            []
        )
        .unwrap(),
        1
    );
    drop(db);
    // The sentinel is unclassifiable, so the SDK cannot safely skip this row.
    for _ in 0..2 {
        assert!(matches!(
            Store::open_path(harness.db_path(), 8),
            Err(FileShieldedStoreError::RecoveryCorrupted { account_index: Some(0), reason })
                if reason == "invalid wallet, activity, or anchor identifier width"
        ));
        storage::inspect_databases(harness.root(), &[&harness.db_path()], |db| {
            db[0].query_one(
                "SELECT anchor, nullifiers FROM shielded_pending_spends",
                [],
                |row| {
                    assert!(row.get::<_, Vec<u8>>(0)? == anchor[..31]);
                    assert!(row.get::<_, Vec<u8>>(1)? == tag(101));
                    Ok(())
                },
            )
        })?;
    }
    finish(harness)
}

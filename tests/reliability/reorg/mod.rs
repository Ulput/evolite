//! Offline fork at the wallet-manager boundary. Blocks, mempool sightings
//! and validated heights are inputs, never a claim of peer or quorum validation.
mod fixture;
mod recovery;
mod sync;

use super::process::Harness;
use crate::{convert, mined::Mined};
use evolite_api::{Activity, Confirm, CoreAsOf, Proof};
use evolite_local::core_balance::CoreBalance;
use evolite_local::mempool::MempoolSeen;
use fixture::{Session, TIME, amounts};
use key_wallet::dashcore::{Block, Transaction};
use key_wallet::managed_account::transaction_record::TransactionRecord;
use key_wallet_manager::WalletInterface;
use std::{path::Path, time::Duration};

// The runtime and all store tasks drop before the harness, also on unwind.
fn run<T>(harness: &Harness, scenario: impl AsyncFnOnce(&Session) -> T) -> T {
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap()
        .block_on(async {
            tokio::time::timeout(Duration::from_secs(30), async {
                let s = Session::open(harness.root(), false).await;
                let outcome = scenario(&s).await;
                s.close().await;
                outcome
            })
            .await
            .expect("scenario deadline")
        })
}

fn project(
    dir: &Path,
    stored: &[TransactionRecord],
    live: &[TransactionRecord],
    locked: u32,
) -> Vec<Activity> {
    // Same store-first order as Real::merged_records. These incoming
    // transactions have no own inputs or cross-account change.
    let mut records = convert::one_per_transaction(stored.iter().chain(live));
    let lost = Mined::new(dir.join("mined.json")).recall(&mut records, Some(locked));
    assert!(lost.is_none(), "nonfinal block resurrected by the cache");
    let seen = MempoolSeen::new(dir.join("mempool-seen.json"));
    let mut lines: Vec<_> = records
        .iter()
        .map(|record| {
            let at = if record.height().is_none() {
                seen.first_seen(&record.txid.to_string(), i64::from(TIME) + 10, 2)
            } else {
                0
            };
            convert::activity(record, at, false)
        })
        .collect();
    convert::settle(&mut lines, Some(locked));
    lines
}

fn receipt(lines: &[Activity], tx: &Transaction, amount: u64, proof: Proof, height: Option<u32>) {
    let identity = tx.txid().to_string();
    let mut rows = lines.iter().filter(|a| a.txid.as_ref() == Some(&identity));
    let row = rows.next().expect("missing receipt");
    assert!(rows.next().is_none(), "duplicate receipt");
    assert_eq!(row.amount, amount as i64);
    assert_eq!(row.fee, None);
    assert_eq!(row.proof, proof, "receipt proof on active branch");
    assert_eq!(row.block, height, "receipt height on active branch");
    let expected = match proof {
        Proof::ChainLock => Some(Confirm::ChainLock {
            block: height.unwrap(),
        }),
        Proof::Mempool | Proof::InBlock => None,
        _ => panic!("unexpected fixture proof"),
    };
    assert_eq!(row.detail.as_ref().expect("receipt card").confirm, expected);
}

fn included(records: &[TransactionRecord], block: &Block, height: u32) {
    let record = records
        .iter()
        .find(|r| r.transaction == block.txdata[0])
        .expect("missing transaction");
    let info = record.context.block_info().expect("missing block");
    assert_eq!(info.height(), height, "wrong branch height");
    assert!(info.block_hash() == block.block_hash(), "wrong branch hash");
    assert_eq!(info.timestamp(), block.header.time);
}

async fn detach(s: &Session) {
    let (amount, _) = amounts();
    let old = &s.branches.old;
    s.observe(old, 2).await;
    let live = s.live(amount, 0).await;
    included(&live, old, 2);
    let lines = project(&s.dir, &[], &live, 1);
    assert_eq!(lines.len(), 1);
    receipt(&lines, &old.txdata[0], amount, Proof::InBlock, Some(2));
    s.committed(old).await;
    let balance = CoreBalance::new(s.dir.join("core-balance.json"));
    let before = s.progress(2).await;
    let counted = convert::core_balance(&s.wallet.state().await.core_wallet);
    assert_eq!(
        balance.shown(counted, convert::count_checked(true, &before, &before), 10),
        (amount as i64, None)
    );
    s.rollback().await;
    assert!(s.live(0, 0).await.is_empty(), "detached receipt survived");
    let after = s.progress(2).await;
    assert_eq!(after.wallet_synced, Some(1));
    assert!(!convert::coins_known(&after, true));
    let rewound = convert::core_balance(&s.wallet.state().await.core_wallet);
    assert_eq!(
        balance.shown(rewound, convert::count_checked(true, &before, &after), 11),
        (amount as i64, Some(CoreAsOf::Checked(10)))
    );
}

async fn replacement(s: &Session) {
    let (amount, control) = amounts();
    s.pending().await;
    s.pending().await;
    let pending = s.live(0, amount).await;
    let lines = project(&s.dir, &[], &pending, 1);
    assert_eq!(lines.len(), 1, "mempool replay duplicated receipt");
    receipt(
        &lines,
        &s.branches.old.txdata[0],
        amount,
        Proof::Mempool,
        None,
    );
    s.observe(&s.branches.sibling, 2).await;
    let live = s.live(control, amount).await;
    included(&live, &s.branches.sibling, 2);
    assert!(convert::coins_known(&s.progress(2).await, true));
    let lines = project(&s.dir, &[], &live, 2);
    check_sibling(s, &lines);
}

fn check_sibling(s: &Session, lines: &[Activity]) {
    let (amount, control) = amounts();
    assert_eq!(lines.len(), 2, "one line per distinct receipt");
    receipt(
        lines,
        &s.branches.sibling.txdata[0],
        control,
        Proof::ChainLock,
        Some(2),
    );
    receipt(
        lines,
        &s.branches.old.txdata[0],
        amount,
        Proof::Mempool,
        None,
    );
}

#[test]
fn live_receipt_loses_and_regains_its_block_once() {
    let harness = Harness::new().unwrap();
    run(&harness, async |s| {
        detach(s).await;
        replacement(s).await;
        let (amount, control) = amounts();
        let next = &s.branches.next;
        for _ in 0..2 {
            s.observe(next, 3).await;
            let live = s.live(amount + control, 0).await;
            included(&live, next, 3);
            // Replay the same slices as well as the actual block.
            let lines = project(&s.dir, &live, &live, 2);
            assert_eq!(lines.len(), 2, "duplicate history after replay");
            receipt(&lines, &next.txdata[0], amount, Proof::InBlock, Some(3));
            receipt(
                &lines,
                &s.branches.sibling.txdata[0],
                control,
                Proof::ChainLock,
                Some(2),
            );
        }
        let live = s.live(amount + control, 0).await;
        let lines = project(&s.dir, &[], &live, 3);
        receipt(&lines, &next.txdata[0], amount, Proof::ChainLock, Some(3));
    });
    harness.close().unwrap();
}

#[test]
fn stored_orphan_cannot_inherit_the_sibling_chainlock() {
    let harness = Harness::new().unwrap();
    run(&harness, async |s| {
        detach(s).await;
        replacement(s).await;
        s.committed(&s.branches.sibling).await;
        let (amount, control) = amounts();
        let live = s.live(control, amount).await;
        let lines = project(&s.dir, &s.stored(), &live, 2);
        check_sibling(s, &lines);
    });
    harness.close().unwrap();
}

#[test]
fn stored_reinclusion_uses_the_new_block_after_shutdown() {
    let harness = Harness::new().unwrap();
    let next = run(&harness, async |s| {
        detach(s).await;
        replacement(s).await;
        s.observe(&s.branches.next, 3).await;
        let (amount, control) = amounts();
        included(&s.live(amount + control, 0).await, &s.branches.next, 3);
        s.branches.next.clone()
    });
    let records = crate::chain::stored_history(&fixture::store(harness.root()), &fixture::owner())
        .unwrap_or_else(|_| panic!("read after shutdown"));
    harness.close().unwrap();
    assert_eq!(records.len(), 2);
    included(&records, &next, 3);
}

#[test]
fn corrupt_mempool_observation_does_not_replace_a_detached_receipt() {
    let harness = Harness::new().unwrap();
    run(&harness, async |s| {
        detach(s).await;
        let mut invalid = s.branches.old.txdata[0].clone();
        invalid.output[0].value = u64::MAX;
        let result = s
            .wallet
            .wallet_manager()
            .write()
            .await
            .process_mempool_transaction(&invalid, None)
            .await;
        assert!(!result.is_relevant);
        assert!(s.live(0, 0).await.is_empty());
        replacement(s).await;
    });
    harness.close().unwrap();
}

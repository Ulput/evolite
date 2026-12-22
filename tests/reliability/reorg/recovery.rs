use super::super::{
    process::{self, Harness, Stop},
    storage,
};
use super::{Session, amounts, detach, fixture, replacement};
use crate::convert;
use evolite_api::Proof;
use evolite_local::journal::{self, Entry, Journal, Source, What};
use key_wallet::transaction_checking::TransactionContext;
use key_wallet::wallet::managed_wallet_info::wallet_info_interface::WalletInfoInterface;
use std::path::Path;

const CHILD: &str = "reliability::reorg::recovery::scenario_child";

// Platform history is a separate file. An unrelated document must survive
// a Core rollback, missing partial fields, duplicate delivery and both kills.
fn journal_pass(dir: &Path, first: bool) {
    let journal = Journal::new(dir.join("platform-history.json"));
    let document = Entry {
        at: 100,
        what: What::Profile,
        key: Some("profile:fixture:1".into()),
        source: Source::Network,
        cost_known: false,
        ..Entry::default()
    };
    assert_eq!(journal.count(), usize::from(!first));
    assert_eq!(
        journal.merge_network(vec![document.clone()]).unwrap(),
        first
    );
    let partial = Entry {
        key: None,
        ..document.clone()
    };
    assert!(!journal.merge_network(vec![partial, document]).unwrap());
    assert_eq!(journal.entries().len(), 1);
    assert_eq!(journal.entries()[0].at, 100);
}

#[test]
#[ignore = "only the process supervisor can supply a scenario"]
fn scenario_child() {
    process::child(|ctx| {
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .unwrap()
            .block_on(async {
                let initial = matches!(ctx.phase(), "fork" | "control");
                let s = Session::open(ctx.root(), !initial).await;
                journal_pass(&s.dir, initial);
                match ctx.phase() {
                    "fork" | "control" => {
                        if ctx.phase() == "fork" {
                            detach(&s).await;
                        }
                        replacement(&s).await;
                        s.committed(&s.branches.sibling).await;
                        ctx.barrier();
                    }
                    "recover" | "first" | "second" => {
                        // An unavailable source supplies no new observations.
                        let (amount, control) = amounts();
                        let state = s.wallet.state().await;
                        let info = &state.core_wallet;
                        assert_eq!(convert::core_balance(info), (amount + control) as i64);
                        let history = s.stored();
                        let merged = convert::one_per_transaction(
                            history.iter().chain(info.transaction_history()),
                        );
                        assert_eq!(merged.len(), 2);
                        for block in [&s.branches.old, &s.branches.sibling] {
                            assert!(merged.iter().any(|r| r.transaction == block.txdata[0]));
                        }
                        drop(state);
                        if ctx.phase() == "recover" {
                            ctx.barrier();
                        }
                    }
                    _ => panic!("unexpected recovery phase"),
                }
                s.close().await;
            });
    });
}

fn inspect(root: &Path) -> (u64, Proof, Option<u32>) {
    let mut db = storage::open_existing(&fixture::store(root)).expect("existing wallet database");
    let tx = db.transaction().unwrap();
    storage::check_integrity(&tx).unwrap();
    let owner = fixture::owner();
    let counts: (i64, i64) = tx
        .query_one(
            "SELECT (SELECT COUNT(*) FROM core_transactions WHERE wallet_id=?1),
                (SELECT COUNT(*) FROM core_utxos WHERE wallet_id=?1 AND spent=0)",
            [owner.as_slice()],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    assert_eq!(counts, (2, 2), "unexpected receipt or coin count");
    let records =
        crate::chain::stored_records(&tx, &owner).unwrap_or_else(|_| panic!("stored history"));
    tx.commit().unwrap();
    assert_eq!(records.len(), 2, "undecodable history row");
    let (amount, control) = amounts();
    let find = |value| {
        records
            .iter()
            .find(|r| r.transaction.output.len() == 1 && r.transaction.output[0].value == value)
            .expect("wrong receipt value")
    };
    let marker = find(control);
    assert!(matches!(marker.context, TransactionContext::InBlock(_)));
    assert_eq!(marker.height(), Some(2));
    let target = find(amount);
    let row = convert::activity(target, 0, false);
    assert_eq!(row.amount, amount as i64);
    let journal = Journal::new(fixture::directory(root).join("platform-history.json"));
    let entries = journal.entries();
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].key.as_deref(), Some("profile:fixture:1"));
    let line = journal::activity(&entries[0]);
    assert_eq!(line.proof, Proof::Proved);
    (line.id, row.proof, row.block)
}

fn restart(phase: &str) {
    let mut h = Harness::new().unwrap();
    let root = h.root().to_owned();
    h.run(CHILD, phase, Stop::Crash).unwrap();
    let initial = inspect(&root);
    h.run(CHILD, "recover", Stop::Crash).unwrap();
    let interrupted = inspect(&root);
    h.run(CHILD, "first", Stop::Finish).unwrap();
    let first = inspect(&root);
    h.run(CHILD, "second", Stop::Finish).unwrap();
    let second = inspect(&root);
    h.close().unwrap();
    assert!(!root.try_exists().unwrap());
    for (id, proof, height) in [initial, interrupted, first, second] {
        assert!(id == initial.0, "journal line changed");
        assert_eq!(
            (proof, height),
            (Proof::Mempool, None),
            "durable pending receipt"
        );
    }
}

#[test]
fn pending_control_survives_two_crashes_and_two_reopens() {
    restart("control");
}

#[test]
fn rolled_back_receipt_stays_pending_across_two_crashes_and_two_reopens() {
    restart("fork");
}

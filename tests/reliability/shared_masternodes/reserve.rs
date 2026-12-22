//! Exercise the real file and the last reservation gate before funding a
//! self-return. History is an input observation, never evidence of a relay.
use super::fixture::{locked, point, record, script};
use crate::chain::{Chain, ChainPaths};
use crate::reliability::{
    process::{self, Harness, Stop},
    storage,
};
use evolite_api::SharedError;
use key_wallet::dashcore::{Network, Transaction, TxIn, TxOut};
use key_wallet::transaction_checking::TransactionContext;
use std::{
    collections::BTreeSet,
    fs, io,
    path::{Path, PathBuf},
    sync::Arc,
    thread,
};

const CHILD: &str = "reliability::shared_masternodes::reserve::reserve_child";

fn paths(root: &Path) -> ChainPaths {
    let dir = root.join("wallets/testnet/participant");
    ChainPaths {
        spv: root.join("spv/testnet"),
        store: dir.join("platform-wallet.db"),
        core_node: root.join("core-node.txt"),
        held_since: dir.join("held-since.json"),
    }
}

fn journal(root: &Path) -> PathBuf {
    paths(root).held_since.with_file_name("shared-reserve.json")
}

fn observed_return() -> Transaction {
    Transaction {
        version: 2,
        lock_time: 0,
        input: vec![TxIn {
            previous_output: point(1),
            ..Default::default()
        }],
        output: vec![TxOut {
            value: 30_000_042_000,
            script_pubkey: script(80),
        }],
        special_transaction_payload: None,
    }
}

fn check_held(chain: &Chain) {
    let expected = BTreeSet::from([point(0), point(1)]);
    assert!(chain.shared_reserved_coins().as_ref() == Some(&expected));
    assert!(expected.iter().all(|p| chain.collateral().reserved(p)));
    assert!(!chain.collateral().reserved(&point(2)));
    assert!(matches!(
        chain.reserve_shared("other", &BTreeSet::from([point(1), point(2)])),
        Err(SharedError::CoinReservedElsewhere)
    ));
    assert!(chain.shared_reserved_coins().as_ref() == Some(&expected));
}

fn replay(chain: &Chain) {
    let seen = Arc::new(vec![locked(observed_return(), 120)]);
    // Both deliveries refer to exactly the same ChainLocked spend.
    thread::scope(|scope| {
        let start = Arc::new(std::sync::Barrier::new(2));
        for _ in 0..2 {
            let history = seen.clone();
            let start = start.clone();
            scope.spawn(move || {
                start.wait();
                chain.set_stored_history(history);
            });
        }
    });
    assert!(chain.shared_reserved_coins() == Some(BTreeSet::from([point(0)])));
    chain.set_stored_history(Arc::new(vec![]));
    assert!(chain.shared_reserved_coins() == Some(BTreeSet::from([point(0)])));
    chain.set_stored_history(seen);
}

#[test]
#[ignore = "only the process supervisor can supply a scenario"]
fn reserve_child() {
    process::child(|ctx| {
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .unwrap()
            .block_on(run_phase(ctx));
    });
}

async fn run_phase(ctx: &process::Context) {
    let root = ctx.root();
    let phase = ctx.phase();
    let paths = paths(root);
    assert!(crate::network::dash() == Network::Testnet);
    if phase != "offer" {
        assert!(paths.store.is_file() && journal(root).is_file());
    }
    let chain = Chain::default();
    let opened = chain.open_store_only(&paths).await;
    let own = BTreeSet::from([point(1)]);
    if phase == "unreadable" {
        assert!(
            matches!(opened, Err(ref e) if e == "Shared registration reservations unavailable")
        );
        assert!(chain.shared_reserved_coins().is_none());
        assert!(chain.collateral().reserved(&point(1)));
        assert!(chain.collateral().for_self_return(&own).is_err());
        assert!(matches!(
            chain.reserve_shared("other", &own),
            Err(SharedError::ReservationUnavailable)
        ));
        return;
    }
    assert!(opened.is_ok(), "store unavailable");
    match phase {
        "offer" => {
            chain
                .reserve_shared("sibling", &BTreeSet::from([point(0)]))
                .unwrap();
            chain.reserve_shared("participant", &own).unwrap();
            check_held(&chain);
            let allowed = chain.collateral().for_self_return(&own).unwrap();
            assert!(!allowed.reserved(&point(1)) && allowed.reserved(&point(0)));
            check_held(&chain);
            ctx.barrier();
        }
        "pending" | "recover" => {
            check_held(&chain);
            chain.reserve_shared("participant", &own).unwrap();
            let block = record(observed_return(), 119, None);
            let mut pending = block.clone();
            pending.context = TransactionContext::Mempool;
            for records in [vec![pending], vec![block.clone(), block], vec![]] {
                chain.set_stored_history(Arc::new(records));
                check_held(&chain);
            }
            if phase == "pending" {
                ctx.barrier();
            }
        }
        "settle" | "again" => {
            if phase == "settle" {
                check_held(&chain);
            } else {
                assert!(chain.shared_reserved_coins() == Some(BTreeSet::from([point(0)])));
            }
            replay(&chain);
            assert!(chain.shared_reserved_coins() == Some(BTreeSet::from([point(0)])));
            assert!(
                chain
                    .collateral()
                    .for_self_return(&BTreeSet::from([point(0)]))
                    .is_ok()
            );
            // Export only the product's admission bit for independent parent checks.
            let allowed = chain.collateral().for_self_return(&own).is_ok();
            fs::write(root.join("admission"), [u8::from(allowed)]).unwrap();
            if phase == "settle" {
                ctx.barrier();
            }
        }
        "inconsistent" => {
            check_held(&chain);
            let mut bad = locked(observed_return(), 120);
            bad.txid = point(2).txid;
            assert!(bad.txid != bad.transaction.txid());
            chain.set_stored_history(Arc::new(vec![bad]));
        }
        _ => panic!("unknown phase"),
    }
    chain.stop().await;
}

fn audit(root: &Path, remaining: usize) -> io::Result<Vec<u8>> {
    let bytes = fs::read(journal(root))?;
    let value: serde_json::Value =
        serde_json::from_slice(&bytes).expect("invalid reservation JSON");
    let rows = value.as_object().expect("expected reservation map");
    assert_eq!(rows.len(), remaining, "unexpected durable release count");
    for (i, owner) in ["sibling", "participant"]
        .into_iter()
        .take(remaining)
        .enumerate()
    {
        let row = rows
            .get(&point(i as u8).to_string())
            .expect("missing participant");
        assert!(row["session"].as_str() == Some(owner) && row["since"].is_u64());
    }
    storage::inspect_databases(root, &[&paths(root).store], |dbs| {
        // Observations passed to set_stored_history must not create wallet payments.
        for query in [
            "SELECT count(*) FROM core_transactions",
            "SELECT count(*) FROM core_utxos",
        ] {
            assert_eq!(dbs[0].query_one(query, [], |row| row.get::<_, i64>(0))?, 0);
        }
        Ok(())
    })?;
    Ok(bytes)
}

fn offered() -> io::Result<(Harness, PathBuf, Vec<u8>)> {
    let mut harness = Harness::new()?;
    let root = harness.root().to_owned();
    harness.run(CHILD, "offer", Stop::Crash)?;
    let bytes = audit(&root, 2)?;
    Ok((harness, root, bytes))
}

#[test]
fn read_failure_and_unfinalized_spends_keep_both_owners() -> io::Result<()> {
    let (mut harness, root, original) = offered()?;
    let path = journal(&root);
    for invalid in [&original[..original.len() / 2], b"[]".as_slice()] {
        fs::write(&path, invalid)?;
        harness.run(CHILD, "unreadable", Stop::Finish)?;
        assert!(
            fs::read(&path)? == invalid,
            "failed open replaced the evidence"
        );
    }
    // Return the intact external file, never manufacture a recovery decision.
    fs::write(&path, &original)?;
    for (phase, stop) in [
        ("pending", Stop::Crash),
        ("recover", Stop::Finish),
        ("recover", Stop::Finish),
    ] {
        harness.run(CHILD, phase, stop)?;
        assert!(audit(&root, 2)? == original, "owner or timestamp changed");
    }
    harness.close()?;
    assert!(!root.try_exists()?);
    Ok(())
}

#[test]
fn finalized_replay_never_readmits_the_returned_input() -> io::Result<()> {
    let (mut harness, root, original) = offered()?;
    let before: serde_json::Value = serde_json::from_slice(&original).unwrap();
    let mut grants = 0;
    for (phase, stop) in [
        ("settle", Stop::Crash),
        ("again", Stop::Finish),
        ("again", Stop::Finish),
    ] {
        let witness = root.join("admission");
        assert!(!witness.try_exists()?);
        harness.run(CHILD, phase, stop)?;
        let settled = audit(&root, 1)?;
        let after: serde_json::Value = serde_json::from_slice(&settled).unwrap();
        let other = point(0).to_string();
        assert!(before.get(&other) == after.get(&other), "sibling changed");
        grants += match fs::read(&witness)?.as_slice() {
            [0] => 0,
            [1] => 1,
            _ => panic!("invalid admission witness"),
        };
        fs::remove_file(witness)?;
        assert_eq!(grants, 0, "second self-return admitted after finality");
        if phase == "settle" {
            // Lose access to the remaining reserve between finality and replay.
            let path = journal(&root);
            let partial = &settled[..settled.len() / 2];
            fs::write(&path, partial)?;
            harness.run(CHILD, "unreadable", Stop::Finish)?;
            assert!(fs::read(&path)? == partial);
            fs::write(&path, settled)?;
        }
    }
    harness.close()?;
    assert!(!root.try_exists()?);
    Ok(())
}

#[test]
fn mismatched_history_identity_cannot_release_an_input() -> io::Result<()> {
    let (mut harness, root, original) = offered()?;
    harness.run(CHILD, "inconsistent", Stop::Finish)?;
    assert!(
        audit(&root, 2)? == original,
        "contradictory spend changed ownership"
    );
    harness.close()
}

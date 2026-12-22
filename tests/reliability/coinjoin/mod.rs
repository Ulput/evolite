//! Offline checks at the wallet's actual input and reservation boundaries.
//! The durable owner is observed independently of the result returned to a caller.
mod fixture;
mod selection;

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::Barrier;
use std::{fs, io, thread};

use super::{
    process::{self, Harness, Stop},
    storage,
};
use crate::chain::{Chain, ChainPaths};
use evolite_api::SharedError;
use fixture::Funds;
use key_wallet::dashcore::{Network, OutPoint};

const CHILD: &str = "reliability::coinjoin::reserve_child";
const OWNERS: [&str; 2] = ["left", "right"];

fn paths(root: &Path) -> ChainPaths {
    let dir = root.join("wallets/testnet/fixture");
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

async fn open(root: &Path) -> Chain {
    assert!(crate::network::dash() == Network::Testnet);
    let chain = Chain::default();
    chain
        .open_store_only(&paths(root))
        .await
        .unwrap_or_else(|_| panic!("open isolated store"));
    chain
}

// Check the external file, including exact membership, without using the wallet
// deserializer or asking the in-memory reserve for the expected owner.
fn audit(root: &Path, owner: usize, points: &[OutPoint]) -> io::Result<Vec<u8>> {
    let bytes = fs::read(journal(root))?;
    let doc: serde_json::Value = serde_json::from_slice(&bytes).expect("valid reserve JSON");
    let rows = doc.as_object().expect("reserve map");
    assert_eq!(rows.len(), points.len());
    for point in points {
        let row = rows
            .get(&point.to_string())
            .expect("expected input missing");
        assert!(
            row["session"].as_str() == Some(OWNERS[owner]),
            "foreign owner on disk"
        );
        assert!(row["since"].is_u64());
    }
    storage::inspect_databases(root, &[&paths(root).store], |dbs| {
        for sql in [
            "SELECT count(*) FROM core_transactions",
            "SELECT count(*) FROM core_utxos",
        ] {
            assert_eq!(dbs[0].query_one(sql, [], |row| row.get::<_, i64>(0))?, 0);
        }
        Ok(())
    })?;
    Ok(bytes)
}

fn claim(chain: &Chain, owner: usize, points: &[OutPoint]) -> bool {
    match chain.reserve_shared(OWNERS[owner], &points.iter().copied().collect()) {
        Ok(()) => true,
        Err(SharedError::CoinReservedElsewhere) => false,
        Err(_) => panic!("unexpected shared reservation failure"),
    }
}

// Both workers reach the same start line. The A02 parent bounds the whole
// child, including the rendezvous and both joins, even if a worker wedges.
fn race(attempt: impl Fn(usize) -> bool + Sync) -> usize {
    let start = Barrier::new(2);
    let run = |side| {
        start.wait();
        attempt(side)
    };
    thread::scope(|scope| {
        let left = scope.spawn(|| run(0));
        let right = scope.spawn(|| run(1));
        match (left.join().unwrap(), right.join().unwrap()) {
            (true, false) => 0,
            (false, true) => 1,
            _ => panic!("expected exactly one successful owner"),
        }
    })
}

fn contested(funds: &Funds, side: usize) -> [OutPoint; 2] {
    [funds.points[2], funds.points[side]]
}

fn check_winner(chain: &Chain, funds: &Funds, winner: usize, is_shared: bool) {
    let expected = contested(funds, winner);
    let loser = 1 - winner;
    let guard = chain.collateral();
    assert!(expected.iter().all(|p| guard.reserved(p)));
    assert!(
        !guard.reserved(&funds.points[loser]),
        "partial losing claim"
    );
    selection::check_core(funds, &guard, &[loser]);
    let shared = guard.for_shared_signing(&expected.into());
    // Only the shared hold can be waived after the separate ownership check.
    let durable = if is_shared {
        expected.into()
    } else {
        BTreeSet::new()
    };
    assert!(chain.shared_reserved_coins() == Some(durable));
    assert!(expected.iter().all(|p| shared.reserved(p) != is_shared));
}

#[test]
#[ignore = "only the process supervisor can supply a scenario"]
fn reserve_child() {
    process::child(|ctx| {
        let funds = Funds::new();
        if ctx.phase() == "dao" {
            let chain = Chain::default();
            let winner = race(|side| chain.hold_proposal_inputs(&contested(&funds, side)));
            assert!(!chain.hold_proposal_inputs(&contested(&funds, 1 - winner)));
            check_winner(&chain, &funds, winner, false);
            assert!(chain.hold_proposal_inputs(&[funds.points[1 - winner]]));
            assert!(funds.points.iter().all(|p| chain.collateral().reserved(p)));
            return;
        }
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .unwrap()
            .block_on(async {
                let root = ctx.root();
                if ctx.phase() != "contend" {
                    assert!(paths(root).store.is_file() && journal(root).is_file());
                }
                let chain = open(root).await;
                match ctx.phase() {
                    "contend" => {
                        let winner = race(|side| claim(&chain, side, &contested(&funds, side)));
                        check_winner(&chain, &funds, winner, true);
                        // Independent evidence for the parent, never used to open the store.
                        fs::write(root.join("winner"), [winner as u8]).unwrap();
                        ctx.barrier();
                    }
                    "recover" | "interrupt" => {
                        let winner = match fs::read(root.join("winner")).unwrap().as_slice() {
                            [0] => 0,
                            [1] => 1,
                            _ => panic!("invalid witness"),
                        };
                        let held = contested(&funds, winner);
                        check_winner(&chain, &funds, winner, true);
                        assert!(!claim(&chain, 1 - winner, &contested(&funds, 1 - winner)));
                        assert!(claim(&chain, winner, &held));
                        check_winner(&chain, &funds, winner, true);
                        if ctx.phase() == "interrupt" {
                            ctx.barrier();
                        }
                    }
                    _ => panic!("unknown phase"),
                }
                chain.stop().await;
            });
    });
}

#[test]
fn shared_race_survives_lost_completion_and_interrupted_recovery() -> io::Result<()> {
    let mut harness = Harness::new()?;
    let root = harness.root().to_owned();
    harness.run(CHILD, "contend", Stop::Crash)?;
    let winner = match fs::read(root.join("winner"))?.as_slice() {
        [0] => 0,
        [1] => 1,
        _ => panic!("missing winner"),
    };
    let expected = contested(&Funds::new(), winner);
    let original = audit(&root, winner, &expected)?;
    for (phase, stop) in [
        ("interrupt", Stop::Crash),
        ("recover", Stop::Finish),
        ("recover", Stop::Finish),
    ] {
        harness.run(CHILD, phase, stop)?;
        assert!(
            audit(&root, winner, &expected)? == original,
            "reservation changed on retry"
        );
    }
    harness.close()?;
    assert!(!root.try_exists()?);
    Ok(())
}

#[test]
fn dao_race_reserves_only_the_winning_set() -> io::Result<()> {
    let mut harness = Harness::new()?;
    harness.run(CHILD, "dao", Stop::Finish)?;
    harness.close()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn foreign_retry_cannot_take_a_shared_input() -> io::Result<()> {
    let harness = Harness::new()?;
    let root = harness.root();
    let chain = open(root).await;
    let funds = Funds::new();
    let [a, b, _] = funds.points;
    selection::check_core(&funds, &chain.collateral(), &[0, 1]);
    assert!(claim(&chain, 0, &[a]));
    let before = audit(root, 0, &[a])?;
    assert!(!claim(&chain, 1, &[a, b]), "second owner accepted");
    assert!(claim(&chain, 0, &[a]));
    assert!(audit(root, 0, &[a])? == before);
    assert!(chain.shared_reserved_coins() == Some(BTreeSet::from([a])));
    selection::check_core(&funds, &chain.collateral(), &[1]);
    assert!(claim(&chain, 1, &[b]));
    selection::check_core(&funds, &chain.collateral(), &[]);
    chain.stop().await;
    harness.close()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn only_a_chainlocked_spend_retires_the_exact_shared_input() -> io::Result<()> {
    use key_wallet::account::StandardAccountType;
    use key_wallet::dashcore::BlockHash;
    use key_wallet::managed_account::transaction_record::{
        TransactionDirection, TransactionRecord,
    };
    use key_wallet::transaction_checking::{
        BlockInfo, TransactionContext, transaction_router::TransactionType,
    };
    use std::sync::Arc;

    let harness = Harness::new()?;
    let root = harness.root();
    let chain = open(root).await;
    let funds = Funds::new();
    let [a, b, _] = funds.points;
    assert!(claim(&chain, 0, &[a, b]));
    let original = audit(root, 0, &[a, b])?;
    let tx = fixture::transaction(&[a], &[(funds.values[0] - 200, &fixture::destination(6))]);
    let mut record = TransactionRecord::new(
        tx,
        key_wallet::AccountType::Standard {
            index: 0,
            standard_account_type: StandardAccountType::BIP44Account,
        },
        TransactionContext::Mempool,
        TransactionType::Standard,
        TransactionDirection::Outgoing,
        vec![],
        vec![],
        0,
    );
    let block = BlockInfo::new(fixture::TIP, BlockHash::from_byte_array([7; 32]), 123);
    chain.set_stored_history(Arc::new(vec![record.clone()]));
    assert!(!claim(&chain, 1, &[a]));
    assert!(audit(root, 0, &[a, b])? == original);
    record.context = TransactionContext::InBlock(block);
    chain.set_stored_history(Arc::new(vec![record.clone()]));
    assert!(!claim(&chain, 1, &[a]));
    assert!(audit(root, 0, &[a, b])? == original);
    chain.set_stored_history(Arc::new(vec![]));
    assert!(!claim(&chain, 1, &[a]));
    assert!(audit(root, 0, &[a, b])? == original);
    record.context = TransactionContext::InChainLockedBlock(block);
    chain.set_stored_history(Arc::new(vec![record]));
    assert!(chain.shared_reserved_coins() == Some([b].into()));
    assert!(!claim(&chain, 1, &[b]));
    // The spent input is retired, never offered to another claimant.
    chain.stop().await;
    audit(root, 0, &[b])?;
    harness.close()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn failed_save_never_grants_ownership() -> io::Result<()> {
    let harness = Harness::new()?;
    let root = harness.root();
    let chain = open(root).await;
    let funds = Funds::new();
    let a = funds.points[0];
    fs::create_dir(journal(root))?;
    assert!(matches!(
        chain.reserve_shared(OWNERS[0], &[a].into()),
        Err(SharedError::ReservationUnavailable)
    ));
    assert!(chain.shared_reserved_coins() == Some(BTreeSet::new()));
    selection::check_core(&funds, &chain.collateral(), &[0, 1]);
    fs::remove_dir(journal(root))?;
    assert!(claim(&chain, 1, &[a]));
    assert!(!claim(&chain, 0, &[a]));
    chain.stop().await;
    audit(root, 1, &[a])?;
    harness.close()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn truncated_shared_reserve_blocks_two_opens_and_preserves_the_evidence() -> io::Result<()> {
    let harness = Harness::new()?;
    let root = harness.root();
    let funds = Funds::new();
    let [a, b, _] = funds.points;
    let chain = open(root).await;
    assert!(claim(&chain, 0, &[a]));
    chain.stop().await;
    drop(chain);
    let original = audit(root, 0, &[a])?;
    let partial = &original[..original.len() / 2];
    fs::write(journal(root), partial)?;
    for _ in 0..2 {
        let chain = Chain::default();
        assert!(matches!(
            chain.open_store_only(&paths(root)).await,
            Err(reason) if reason == "Shared registration reservations unavailable"
        ));
        assert!(chain.shared_reserved_coins().is_none());
        assert!(matches!(
            chain.reserve_shared(OWNERS[1], &[b].into()),
            Err(SharedError::ReservationUnavailable)
        ));
        selection::check_core(&funds, &chain.collateral(), &[]);
        assert!(fs::read(journal(root))? == partial);
    }
    // Fixture repair, never a recovery decision made on behalf of the wallet.
    fs::write(journal(root), original)?;
    let chain = open(root).await;
    assert!(!claim(&chain, 1, &[a]));
    selection::check_core(&funds, &chain.collateral(), &[1]);
    chain.stop().await;
    audit(root, 0, &[a])?;
    harness.close()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn unreadable_dao_journal_blocks_selection_without_erasing_shared_ownership() -> io::Result<()>
{
    let harness = Harness::new()?;
    let root = harness.root();
    let funds = Funds::new();
    let chain = open(root).await;
    let [a, b, _] = funds.points;
    assert!(claim(&chain, 0, &[a]));
    chain.stop().await;
    drop(chain);
    let before = audit(root, 0, &[a])?;
    let file = root.join("governance-testnet.sqlite");
    fs::write(&file, b"incomplete")?;
    let chain = open(root).await;
    assert!(!chain.hold_proposal_inputs(&[b]));
    selection::check_core(&funds, &chain.collateral(), &[]);
    assert!(
        chain
            .collateral()
            .allowing([b])
            .guards_outpoint(&b, funds.values[1])
    );
    chain.stop().await;
    drop(chain);
    assert!(fs::read(&file)? == b"incomplete");
    assert!(audit(root, 0, &[a])? == before);
    // Restore the known initial state of this fixture (no DAO journal).
    fs::remove_file(file)?;
    let chain = open(root).await;
    selection::check_core(&funds, &chain.collateral(), &[1]);
    assert!(!claim(&chain, 1, &[a]));
    chain.stop().await;
    harness.close()
}

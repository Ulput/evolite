//! Store-only tests of the two identity lock selectors and the SDK resume they
//! feed. The prepared ChainLock is synthetic. The loopback peer witnesses an
//! unsigned lock, never an SPV broadcast or an authenticated Platform result.

mod fixture;

use super::process::{self, Harness, Stop};
use super::storage;
use super::transport::{Counts, Effect, Fault, Receiver, Reply, SdkAdapter};
use crate::chain::{self, Chain, ChainPaths};
use dashcore::blockdata::transaction::special_transaction::TransactionPayload;
use dashcore::consensus::{deserialize, serialize};
use dashcore::{OutPoint, Transaction};
use dpp::identity::state_transition::asset_lock_proof::chain::ChainAssetLockProof;
use dpp::prelude::AssetLockProof;
use platform_wallet::{
    AssetLockFundingType as Funding, AssetLockStatus as Status, PlatformWallet, PlatformWalletError,
};
use std::{fs, io, path::Path, time::Duration};

const CHILD: &str = "reliability::identity::lock_child";
const REQUEST: u64 = 12;
const HEIGHT: u32 = 4201;
const SLOT: u32 = 3;

fn paths(root: &Path) -> ChainPaths {
    let dir = evolite_local::wallets::wallet_dir(root, "00000001");
    ChainPaths {
        spv: root.join("spv").join(crate::network::name()),
        store: dir.join("platform-wallet.db"),
        core_node: root.join("core-node.txt"),
        held_since: dir.join("held-since.json"),
    }
}

fn proof(out_point: OutPoint) -> AssetLockProof {
    AssetLockProof::Chain(ChainAssetLockProof {
        core_chain_locked_height: HEIGHT,
        out_point,
    })
}

// Classify every distinct spend, even if the second one was not authorized.
fn effects(raw: &[u8]) -> io::Result<Effect> {
    let tx: Transaction = deserialize(raw).map_err(|_| io::ErrorKind::InvalidData)?;
    if serialize(&tx) != raw
        || tx.input.is_empty()
        || tx.input.iter().any(|i| i.previous_output.is_null())
    {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok(Effect::Payment {
        inputs: tx
            .input
            .iter()
            .map(|i| serialize(&i.previous_output))
            .collect(),
    })
}

// Read the actual receiver bytes and all rows, independently of the SDK's
// in-memory map (which omits consumed entries). No client-supplied counts.
fn inspect(root: &Path, peer: &Receiver, consumed: bool) -> io::Result<Vec<u8>> {
    assert_eq!(
        peer.counts()?,
        Counts {
            transmissions: 1,
            acceptances: 1,
            unique_objects: 1,
            accepted_objects: 1,
            effects: 1,
            ..Counts::default()
        }
    );
    let raw = peer
        .accepted_bytes(REQUEST)?
        .expect("missing lock observation");
    let tx: Transaction = deserialize(&raw).unwrap_or_else(|_| panic!("invalid lock encoding"));
    let [input] = tx.input.as_slice() else {
        panic!("unexpected funding inputs")
    };
    assert!(input.previous_output == fixture::source(0));
    assert!(input.script_sig.is_empty());
    let [burn] = tx.output.as_slice() else {
        panic!("expected exactly one burn")
    };
    assert!(burn.script_pubkey.is_op_return());
    let Some(TransactionPayload::AssetLockPayloadType(payload)) = &tx.special_transaction_payload
    else {
        panic!("missing lock payload");
    };
    let [credit] = payload.credit_outputs.as_slice() else {
        panic!("unexpected credit count")
    };
    assert!(credit.script_pubkey.is_p2pkh());
    assert_eq!(credit.value, burn.value);
    let fee = fixture::VALUE
        .checked_sub(burn.value)
        .expect("excessive burn");
    // One P2PKH input, conservative burn size and one DIP-11 credit.
    assert_eq!(fee, 10 + 148 + 34 + 1 + 36);
    assert_eq!(credit.value, 272_993);
    assert_eq!(2 * fixture::VALUE - credit.value - fee, 273_222);

    storage::inspect_databases(root, &[&paths(root).store], |dbs| {
        let [db] = dbs else {
            return Err(rusqlite::Error::QueryReturnedNoRows);
        };
        db.query_one(
            "SELECT outpoint, account_index, identity_index, amount_duffs, status, lifecycle_blob
             FROM asset_locks",
            [],
            |row| {
                let point: Vec<u8> = row.get(0)?;
                // The pinned SQLite format stores a length-prefixed hash and varint vout.
                assert!(point.len() == 34 && point[0] == 32 && point[33] == 0);
                assert!(point[1..33] == tx.txid().to_byte_array());
                assert_eq!(row.get::<_, u32>(1)?, 0);
                assert_eq!(row.get::<_, u32>(2)?, SLOT);
                let amount_duffs = u64::try_from(row.get::<_, i64>(3)?)
                    .expect("asset_locks.amount_duffs must be non-negative");
                assert_eq!(amount_duffs, credit.value);
                assert_eq!(
                    row.get::<_, String>(4)?,
                    if consumed { "consumed" } else { "chain_locked" }
                );
                let data: Vec<u8> = row.get(5)?;
                assert!(!data.is_empty());
                Ok(data)
            },
        )
    })
}

// Exercise the observer separately from the wallet. A replay and a second
// payment of exactly the same amount must not look alike to the audit.
fn audit_control(root: &Path, original: &Receiver) -> io::Result<()> {
    let raw = original.accepted_bytes(REQUEST)?.expect("lock observation");
    let mut second: Transaction = deserialize(&raw).expect("observed transaction");
    second.input[0].previous_output = fixture::source(1);
    let observer = Receiver::start(
        &root.join("control.sqlite"),
        [(1, Fault::Reply), (2, Fault::Reply), (3, Fault::Reply)],
        effects,
    )?;
    let client = SdkAdapter::new(observer.port());
    for request in [1, 2] {
        assert_eq!(client.submit(request, &raw)?, Reply::Accepted);
    }
    assert_eq!(observer.counts()?.effects, 1);
    assert_eq!(client.submit(3, &serialize(&second))?, Reply::Accepted);
    assert_eq!(
        observer.counts()?,
        Counts {
            transmissions: 3,
            acceptances: 3,
            unique_objects: 2,
            accepted_objects: 2,
            effects: 2,
            ..Counts::default()
        }
    );
    observer.finish()
}

fn run<T>(work: impl Future<Output = T>) -> T {
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap()
        .block_on(async {
            tokio::time::timeout(Duration::from_secs(25), Box::pin(work))
                .await
                .expect("local recovery deadline")
        })
}

#[test]
#[ignore = "only the process supervisor can supply a scenario"]
fn lock_child() {
    process::child(|ctx| {
        run(async {
            let root = ctx.root();
            match ctx.phase() {
                "recover_cut" | "recover" => {
                    let cut = (ctx.phase() == "recover_cut").then_some(ctx);
                    fixture::recover(root, cut).await;
                }
                phase => {
                    let port = fs::read_to_string(root.join("receiver.port")).unwrap();
                    let (chain, wallet, tx) = fixture::prepare(root, phase).await;
                    let reply = SdkAdapter::new(port.parse().unwrap())
                        .submit(REQUEST, &serialize(&tx))
                        .unwrap();
                    match phase {
                        "lost" => panic!("suppressed receipt reached the client"),
                        "partial" => assert_eq!(reply, Reply::Partial),
                        _ => assert_eq!(reply, Reply::Accepted),
                    }
                    ctx.barrier();
                    drop(wallet);
                    chain.stop().await;
                }
            }
        })
    });
}

fn scenario(phase: &str) -> io::Result<()> {
    let mut harness = Harness::new()?;
    let root = harness.root().to_owned();
    let fault = match phase {
        "lost" => Fault::Suppress,
        "partial" => Fault::Partial,
        _ => Fault::Reply,
    };
    let peer = Receiver::start(&root.join("receiver.sqlite"), [(REQUEST, fault)], effects)?;
    fs::write(root.join("receiver.port"), peer.port().to_string())?;
    let mut suppressed = || peer.try_suppressed(REQUEST);
    let stop = match phase {
        "lost" => Stop::Receiver(&mut suppressed),
        "clean" => Stop::Resume,
        _ => Stop::Crash,
    };
    harness.run(CHILD, phase, stop)?;
    let consumed = phase == "consumed";
    let original = inspect(&root, &peer, consumed)?;
    if phase == "clean" {
        audit_control(&root, &peer)?;
    }
    let expected = if phase == "foreign" {
        fixture::damage_proof(&root, &peer, &original)?
    } else {
        original
    };
    // The supervisor also exercises the real lookup so a mutation has a
    // precise assertion even when the child process output is suppressed.
    let verdict = run(fixture::verify(&root, phase));
    // Audit the stopped store and the peer even when the SDK refused or
    // returned a foreign proof. Do not silently accept deletion or repair.
    assert!(
        inspect(&root, &peer, consumed)? == expected,
        "persisted lock changed during recovery"
    );
    if matches!(phase, "registration" | "lost" | "partial") {
        harness.run(CHILD, "recover_cut", Stop::Crash)?;
        assert!(inspect(&root, &peer, consumed)? == expected);
    }
    if matches!(phase, "clean" | "registration" | "lost" | "partial") {
        for _ in 0..2 {
            harness.run(CHILD, "recover", Stop::Finish)?;
            assert!(inspect(&root, &peer, false)? == expected);
        }
    }
    peer.finish()?;
    harness.close()?;
    assert!(!root.try_exists()?);
    if let Err(reason) = verdict {
        panic!("{reason}");
    }
    Ok(())
}

#[test]
fn clean_registration_reuses_the_proof() -> io::Result<()> {
    scenario("clean")
}

#[test]
fn registration_recovers_the_same_lock_after_two_crashes() -> io::Result<()> {
    scenario("registration")
}

#[test]
fn top_up_recovers_the_same_lock_after_lost_reply() -> io::Result<()> {
    scenario("lost")
}

#[test]
fn top_up_recovers_after_partial_reply() -> io::Result<()> {
    scenario("partial")
}

#[test]
fn missing_proof_cannot_authorize_a_retry() -> io::Result<()> {
    scenario("missing")
}

#[test]
fn consumed_top_up_is_not_offered_again() -> io::Result<()> {
    scenario("consumed")
}

#[test]
fn recovery_rejects_proof_for_a_different_output() -> io::Result<()> {
    scenario("foreign")
}

#[test]
fn incomplete_top_up_answers_cannot_prove_a_credit() {
    use chain::{AlreadyTaken, TopUpNote, already_taken, top_up_state};
    for (before, after) in [
        (None, None),
        (None, Some(11)),
        (Some(10), None),
        (Some(10), Some(10)),
        (Some(10), Some(9)),
    ] {
        assert_eq!(
            already_taken(before, after, Some(Status::InstantSendLocked)),
            AlreadyTaken::AwaitChainLock
        );
        assert_eq!(
            already_taken(before, after, Some(Status::RecoveredFromChain)),
            AlreadyTaken::Settled
        );
    }
    assert_eq!(
        already_taken(Some(10), Some(11), Some(Status::ChainLocked)),
        AlreadyTaken::Credited(11)
    );
    assert_eq!(
        top_up_state(
            Funding::IdentityTopUp,
            &Status::InstantSendLocked,
            Some(TopUpNote::AwaitingChainLock)
        ),
        Some(true)
    );
    assert_eq!(
        top_up_state(Funding::IdentityTopUp, &Status::RecoveredFromChain, None),
        None
    );
}

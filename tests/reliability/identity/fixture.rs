use super::*;
use crate::reliability::generators::Replay;
use dashcore::{ScriptBuf, TxOut};
use key_wallet::managed_account::managed_account_trait::ManagedAccountTrait;
use key_wallet::wallet::initialization::WalletAccountCreationOptions;
use platform_wallet::changeset::AssetLockChangeSet;
use std::sync::Arc;

pub(super) const VALUE: u64 = 273_222;

pub(super) fn source(slot: u32) -> OutPoint {
    OutPoint {
        vout: slot,
        ..OutPoint::null()
    }
}

async fn open(root: &Path) -> Chain {
    assert!(crate::network::dash() == key_wallet::Network::Testnet);
    let chain = Chain::default();
    assert!(
        chain.open_store_only(&paths(root)).await.is_ok(),
        "store did not open"
    );
    chain
}

async fn destination(
    wallet: &PlatformWallet,
    kind: Funding,
) -> (ScriptBuf, key_wallet::bip32::DerivationPath) {
    let state = wallet.state().await;
    let accounts = &state.core_wallet.accounts;
    let account = match kind {
        Funding::IdentityRegistration => accounts.identity_registration.as_ref(),
        Funding::IdentityTopUp => accounts.identity_topup.get(&SLOT),
        _ => panic!("wrong funding role"),
    }
    .expect("missing funding account");
    let pools = account.managed_account_type().address_pools();
    let first = pools[0].addresses.get(&0).expect("missing funding script");
    (first.script_pubkey.clone(), first.path.clone())
}

pub(super) async fn prepare(root: &Path, phase: &str) -> (Chain, Arc<PlatformWallet>, Transaction) {
    assert!(!paths(root).store.exists());
    let chain = open(root).await;
    // Public, all-zero fixture input only. No signing or user material.
    let options = WalletAccountCreationOptions::AllAccounts(
        [0].into(),
        [0].into(),
        [0].into(),
        [SLOT].into(),
        Default::default(),
    );
    let wallet = chain
        .manager()
        .await
        .unwrap_or_else(|_| panic!("store manager"))
        .create_wallet_from_seed_bytes(key_wallet::Network::Testnet, &[0; 64], options, Some(0))
        .await
        .unwrap_or_else(|_| panic!("fixture wallet"));
    let kind = match phase {
        "registration" | "clean" => Funding::IdentityRegistration,
        "lost" | "partial" | "consumed" | "missing" | "foreign" => Funding::IdentityTopUp,
        _ => panic!("unknown preparation"),
    };
    let (script, _) = destination(&wallet, kind).await;
    let case = Replay { seed: 12, index: 0 }.generate();
    let [a, b] = case.inputs.as_slice() else {
        panic!("expected two sources")
    };
    assert_eq!((a.slot, a.value, b.slot, b.value), (0, VALUE, 1, VALUE));
    let receive = crate::convert::first_receive_address(&wallet.state().await.core_wallet)
        .expect("fixture receive account");
    let mut coin = key_wallet::Utxo::new(
        source(a.slot),
        TxOut {
            value: a.value,
            script_pubkey: receive.script_pubkey(),
        },
        receive,
        HEIGHT - 1,
        false,
    );
    coin.is_confirmed = true;
    let coins = [coin];
    let (tx, fee, _) = crate::mixed_lock::lock_builder(&coins, script.clone())
        .build_unsigned_reserved()
        .unwrap_or_else(|_| panic!("unsigned lock"));
    let amount = crate::mixed_lock::check_lock(&tx, &coins, &script)
        .unwrap_or_else(|_| panic!("checked credit"));
    assert_eq!(amount + fee, VALUE);
    let point = OutPoint::new(tx.txid(), 0);
    let locks = wallet.asset_locks().clone();
    let observed = tx.clone();
    tokio::task::spawn_blocking(move || {
        locks.recover_asset_lock_blocking(
            observed,
            amount,
            0,
            kind,
            SLOT,
            point,
            Some(proof(point)),
        );
    })
    .await
    .expect("tracking worker");
    assert!(wallet.flush_persist().is_ok());
    let tracked = wallet.asset_locks().list_tracked_locks().await;
    let [lock] = tracked.as_slice() else {
        panic!("expected one tracked lock")
    };
    assert!(lock.out_point == point && lock.proof == Some(proof(point)));
    if matches!(phase, "missing" | "consumed") {
        // Prepared lifecycle snapshots, never a simulated Platform verdict.
        let mut row = lock.clone();
        row.proof = None;
        if phase == "consumed" {
            row.status = Status::Consumed;
        }
        let mut change = AssetLockChangeSet::default();
        change.asset_locks.insert(point, (&row).into());
        wallet.queue_persist(change.into());
        assert!(wallet.flush_persist().is_ok());
    }
    (chain, wallet, tx)
}

// Alter only the embedded proof, leaving the indexed point and transaction
// intact. Require the exact frozen wire suffix before touching the private DB.
pub(super) fn damage_proof(root: &Path, peer: &Receiver, original: &[u8]) -> io::Result<Vec<u8>> {
    let raw = peer.accepted_bytes(REQUEST)?.expect("observation");
    let tx: Transaction = deserialize(&raw).unwrap_or_else(|_| panic!("transaction"));
    let encode = |index| {
        bincode::encode_to_vec(
            proof(OutPoint::new(tx.txid(), index)),
            bincode::config::standard(),
        )
        .unwrap_or_else(|_| panic!("proof encoding"))
    };
    let good = encode(0);
    let bad = encode(1);
    assert_eq!(good.len(), bad.len());
    let prefix = original
        .strip_suffix(good.as_slice())
        .expect("unexpected proof layout");
    let damaged = [prefix, bad.as_slice()].concat();
    let db = rusqlite::Connection::open_with_flags(
        paths(root).store,
        rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE | rusqlite::OpenFlags::SQLITE_OPEN_NOFOLLOW,
    )
    .expect("existing fixture");
    assert_eq!(
        db.execute(
            "UPDATE asset_locks SET lifecycle_blob=?1 WHERE lifecycle_blob=?2",
            rusqlite::params![damaged, original]
        )
        .unwrap(),
        1
    );
    drop(db);
    let persisted = inspect(root, peer, false)?;
    assert!(persisted == damaged);
    Ok(persisted)
}

// This SDK has no distinct rejection for a mismatch between the tracked
// outpoint and the embedded proof. Keep an unproven refusal red until a
// specific diagnostic can be checked. Never print the SDK error payload.
const UNPROVEN: &str = "SDK failure does not establish a proof outpoint mismatch";

fn foreign_verdict(
    result: Result<AssetLockProof, PlatformWalletError>,
    other: OutPoint,
) -> Result<(), &'static str> {
    match result {
        Ok(found) if found == proof(other) => {
            Err("SDK resumed a proof for a different credit output")
        }
        Ok(_) => Err("unexpected replacement proof"),
        Err(_) => Err(UNPROVEN),
    }
}

#[test]
fn unrelated_failures_do_not_prove_an_outpoint_mismatch() {
    for error in [
        PlatformWalletError::AssetLockTransaction(
            "Funding account IdentityTopUp not found for re-derivation".into(),
        ),
        PlatformWalletError::AssetLockProofWait("Asset lock is not tracked".into()),
    ] {
        assert_eq!(foreign_verdict(Err(error), source(1)), Err(UNPROVEN));
    }
}

pub(super) async fn verify(root: &Path, phase: &str) -> Result<(), &'static str> {
    check(root, Some(phase), None).await
}

pub(super) async fn recover(root: &Path, cut: Option<&process::Context>) {
    check(root, None, cut).await.expect("recovery failed");
}

async fn check(
    root: &Path,
    phase: Option<&str>,
    cut: Option<&process::Context>,
) -> Result<(), &'static str> {
    assert!(
        paths(root).store.is_file(),
        "do not create a replacement store"
    );
    let chain = open(root).await;
    let ids = chain
        .manager()
        .await
        .unwrap_or_else(|_| panic!("manager"))
        .wallet_ids()
        .await;
    let [id] = ids.as_slice() else {
        panic!("expected the original wallet")
    };
    let wallet = chain.wallet(id).await.expect("restored wallet");
    let spent = chain::consumed_locks(&paths(root).store, id)
        .unwrap_or_else(|_| panic!("consumption history"));
    let tracked = wallet.asset_locks().list_tracked_locks().await;
    let registration = chain.unfinished(&wallet).await;
    let top_up = chain.unfinished_top_up(&wallet).await;
    let mut verdict = Ok(());
    assert!(chain.unfinished_pool_input(&wallet).await.is_none());
    if phase == Some("consumed") {
        assert!(registration.is_none() && top_up.is_none() && tracked.is_empty());
        assert_eq!(spent.len(), 1);
    } else {
        assert!(spent.is_empty());
        let [lock] = tracked.as_slice() else {
            panic!("original lock missing or duplicated")
        };
        assert!(lock.status == Status::ChainLocked);
        assert!(lock.out_point == OutPoint::new(lock.transaction.txid(), 0));
        if let Some(name) = phase {
            let expected = if matches!(name, "registration" | "clean") {
                Funding::IdentityRegistration
            } else {
                Funding::IdentityTopUp
            };
            assert!(lock.funding_type == expected, "funding role changed");
        }
        let pending = match lock.funding_type {
            Funding::IdentityRegistration => {
                assert!(top_up.is_none());
                assert_eq!(chain.creation_step(&wallet, SLOT).await, 3);
                registration.expect("registration lost the existing proved lock")
            }
            Funding::IdentityTopUp => {
                assert!(registration.is_none());
                top_up.expect("top-up lost the existing proved lock")
            }
            _ => panic!("unrelated funding role"),
        };
        assert!(pending.out_point == lock.out_point);
        assert_eq!(
            (pending.identity_index, pending.amount),
            (SLOT, lock.amount)
        );
        assert!(!pending.awaiting_chain_lock);
        let (_, made, credits) = crate::identity::lock_line(
            &lock.out_point.txid.to_string(),
            None,
            Some(crate::identity::Tracked {
                funding: lock.funding_type,
                slot: pending.identity_index,
                consumed: false,
            }),
            false,
            true,
            &[],
        );
        assert_eq!(made, lock.funding_type == Funding::IdentityRegistration);
        assert_eq!(credits, evolite_api::Credits::NotAdded);
        let (script, path) = destination(&wallet, lock.funding_type).await;
        let Some(TransactionPayload::AssetLockPayloadType(payload)) =
            &lock.transaction.special_transaction_payload
        else {
            panic!("lock payload")
        };
        assert!(
            payload.credit_outputs.len() == 1 && payload.credit_outputs[0].script_pubkey == script
        );
        assert_eq!(payload.credit_outputs[0].value, pending.amount);
        let point = pending.out_point;
        let other = OutPoint::new(point.txid, 1);
        let locks = wallet.asset_locks();
        assert!(
            matches!(locks.resume_asset_lock(&other, Some(Duration::ZERO)).await,
            Err(PlatformWalletError::AssetLockNotTracked(p)) if p == other)
        );
        if phase == Some("foreign") {
            assert!(
                lock.proof == Some(proof(other)),
                "corruption did not reach the SDK"
            );
        }
        let result = locks.resume_asset_lock(&point, Some(Duration::ZERO)).await;
        match phase {
            Some("missing") => {
                assert!(lock.proof.is_none());
                assert!(matches!(
                    result,
                    Err(PlatformWalletError::AssetLockProofWait(reason))
                        if reason == format!("Asset lock {point} is marked as ChainLocked but has no proof attached")
                ));
            }
            Some("foreign") => {
                verdict = foreign_verdict(result.map(|(found, _)| found), other);
            }
            _ => {
                let (found, derived) =
                    result.unwrap_or_else(|_| panic!("existing proof was not resumed"));
                assert!(found == proof(point) && lock.proof.as_ref() == Some(&found));
                assert!(derived == path, "credit derivation changed");
            }
        }
        let count = locks.list_tracked_locks().await.len();
        if phase == Some("foreign") {
            if count != 1 {
                verdict = Err("original lock missing or duplicated after resume");
            }
        } else {
            assert_eq!(count, 1);
        }
        if let Some(ctx) = cut {
            ctx.barrier();
        }
    }
    drop(wallet);
    chain.stop().await;
    verdict
}

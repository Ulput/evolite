use super::{
    fixture::{self, FEE, PENALTY, SHARE, Session, TIP, TOTAL},
    record, row, script,
};
use crate::{
    chain::{self, Mine, held_collateral, wallet_masternodes},
    reliability::{
        process::{self, Harness, Stop},
        transport::{Counts, Effect, Fault, Receiver, Reply, SdkAdapter},
    },
    shared_dissolve::{RegisteredShares, check_prodis},
};
use dashcore::{
    Address, Network, OutPoint, Transaction,
    consensus::{deserialize, serialize},
    transaction::TransactionPayload as Payload,
};
use evolite_api::{MasternodeStatus, SharedError, SharedExitFile, SharedExitReview};
use key_wallet::transaction_checking::TransactionContext;
use std::{
    collections::{BTreeSet, HashSet},
    fs, io,
    path::Path,
    sync::Arc,
    time::Duration,
};

const CHILD: &str = "reliability::updates::exit::exit_child";
const SEND: u64 = 91;

fn wire(bytes: &[u8]) -> io::Result<Transaction> {
    let tx: Transaction = deserialize(bytes).map_err(|_| io::ErrorKind::InvalidData)?;
    if serialize(&tx) != bytes
        || tx.input.len() != 1
        || tx.output.len() != 2
        || !matches!(&tx.special_transaction_payload, Some(Payload::ProviderDissolvePayloadType(p))
            if p.actor_index == 1 && p.signatures.len() == 1
            && tx.input[0].previous_output == OutPoint::new(p.pro_tx_hash, 1))
    {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok(tx)
}

fn effect(bytes: &[u8]) -> io::Result<Effect> {
    let tx = wire(bytes)?;
    Ok(Effect::Payment {
        inputs: vec![serialize(&tx.input[0].previous_output)],
    })
}

fn check_file(reg: &Transaction, bytes: &[u8], early: bool) -> Transaction {
    let tx = wire(bytes).expect("one unilateral exit");
    let point = OutPoint::new(reg.txid(), 1);
    assert!(tx.input[0].previous_output == point);
    assert!(tx.output[0].script_pubkey == script(41) && tx.output[1].script_pubkey == script(42));
    let penalty = if early { PENALTY } else { 0 };
    assert_eq!(tx.output[0].value, TOTAL - SHARE + penalty);
    assert_eq!(tx.output[1].value, SHARE - penalty - FEE);
    assert_eq!(
        reg.output[1].value - tx.output.iter().map(|o| o.value).sum::<u64>(),
        FEE
    );
    let Some(Payload::ProviderRegistrationPayloadType(p)) = &reg.special_transaction_payload else {
        panic!("missing registration");
    };
    let node = RegisteredShares {
        collateral: point,
        registered_height: 2,
        early_period_blocks: 50,
        early_penalty: PENALTY,
        shares: &p.shared_collateral.as_ref().unwrap().shares,
    };
    assert!(check_prodis(&tx, &node, if early { 51 } else { 52 }, true).is_ok());
    if !early {
        assert!(check_prodis(&tx, &node, 51, true).is_err());
    }
    tx
}

fn run(scenario: impl AsyncFnOnce(&Session)) {
    let harness = Harness::new().unwrap();
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap()
        .block_on(async {
            tokio::time::timeout(Duration::from_secs(30), async {
                let s = Session::open(harness.root(), false).await;
                scenario(&s).await;
                s.close().await;
            })
            .await
            .expect("exit deadline");
        });
    harness.close().unwrap();
}

#[test]
fn exit_rechecks_owner_history_and_penalty_boundary() {
    run(async |s| {
        let approved = s.review().await;
        assert!(matches!(
            s.chain
                .review_shared_exit(&s.wallet, &approved.pro_tx, 0, FEE)
                .await,
            Err(SharedError::NotShareOwner)
        ));
        let wrong = crate::keys_from(&[18; 64]).unwrap_or_else(|_| panic!("control wallet"));
        assert!(matches!(
            s.chain
                .prepare_shared_exit(&s.wallet, &wrong, &approved)
                .await,
            Err(SharedError::NotShareOwner)
        ));
        let mut partial = s.locked.clone();
        partial.context = TransactionContext::InBlock(*partial.context.block_info().unwrap());
        s.chain.set_stored_history(Arc::new(vec![partial]));
        assert!(matches!(
            s.chain
                .prepare_shared_exit(&s.wallet, &s.keys, &approved)
                .await,
            Err(SharedError::RegistrationNotConfirmed)
        ));
        let mut other = s.locked.clone();
        other.context = TransactionContext::InChainLockedBlock(
            *record(&s.reg, 3, 0).context.block_info().unwrap(),
        );
        s.chain
            .set_stored_history(Arc::new(vec![s.locked.clone(), other]));
        assert!(matches!(
            s.chain
                .prepare_shared_exit(&s.wallet, &s.keys, &approved)
                .await,
            Err(SharedError::RegistrationConflicting)
        ));
        s.chain.set_stored_history(Arc::new(vec![s.locked.clone()]));
        chain::updates_list::supply(&s.chain, vec![]);
        assert!(matches!(
            s.chain
                .prepare_shared_exit(&s.wallet, &s.keys, &approved)
                .await,
            Err(SharedError::RegistrationNotInActiveList)
        ));
        s.sync(51, 51, true);
        assert!(matches!(
            s.chain
                .prepare_shared_exit(&s.wallet, &s.keys, &approved)
                .await,
            Err(SharedError::DissolutionTermsChanged)
        ));
        let fresh = s
            .chain
            .review_shared_exit(&s.wallet, &approved.pro_tx, 1, FEE)
            .await
            .unwrap();
        assert_eq!(fresh.penalty, 0);
        let full = s
            .chain
            .prepare_shared_exit(&s.wallet, &s.keys, &fresh)
            .await
            .unwrap();
        check_file(&s.reg, &full.0, false);
    });
}

#[test]
fn contradictory_entries_cannot_authorize_an_exit() {
    run(async |s| {
        let approved = s.review().await;
        let node = s.reg.txid();
        let regular = row(node, true);
        let mut other = row(node, true);
        other.is_evonode = true;
        let list = vec![other, regular];
        assert!(matches!(
            crate::protx::listed_node(&list, node),
            Err(crate::protx::PlanError::NotInVerifiedList)
        ));
        chain::updates_list::supply(&s.chain, list);
        let result = s
            .chain
            .prepare_shared_exit(&s.wallet, &s.keys, &approved)
            .await;
        assert!(result.is_err(), "ambiguous list produced a signed exit");
    });
}

#[test]
fn share_reward_rechecks_the_list_and_the_latest_recipient() {
    run(async |s| {
        let node = s.reg.txid();
        let target = Address::from_script(&script(55), Network::Testnet)
            .unwrap()
            .to_string();
        let approved = s
            .chain
            .review_shared_reward(&s.wallet, &node.to_string(), 1, &target)
            .await
            .unwrap();
        assert!(
            approved.old_reward_address
                == Address::from_script(&script(42), Network::Testnet)
                    .unwrap()
                    .to_string()
        );
        s.sync(TIP, TIP - 1, true);
        assert!(matches!(
            s.chain
                .prepare_shared_reward(&s.wallet, &s.keys, &approved)
                .await,
            Err(SharedError::MasternodeListNotSynced)
        ));
        s.sync(TIP, TIP, true);
        let file = s
            .chain
            .prepare_shared_reward(&s.wallet, &s.keys, &approved)
            .await
            .unwrap();
        let tx: Transaction = deserialize(&file.0).expect("share update");
        let Some(Payload::ProviderUpdateSharePayloadType(p)) = &tx.special_transaction_payload
        else {
            panic!("missing share update");
        };
        assert!(p.pro_tx_hash == node && p.share_index == 1 && p.script_reward == script(55));
        assert_eq!(p.payload_sig.len(), 65);
        assert!(tx.input.len() == 1 && tx.input[0].previous_output == OutPoint::new(node, 0));
        assert!(!tx.input[0].script_sig.is_empty());
        assert_eq!(
            1_000_000 - tx.output.iter().map(|o| o.value).sum::<u64>(),
            approved.fee as u64
        );
        let updated = record(&tx, TIP, 1);
        s.chain
            .set_stored_history(Arc::new(vec![updated.clone(), s.locked.clone()]));
        assert!(matches!(
            s.chain
                .prepare_shared_reward(&s.wallet, &s.keys, &approved)
                .await,
            Err(SharedError::RewardAddressUnchanged)
        ));
        let mine = Mine {
            voting: &HashSet::new(),
            scripts: &HashSet::from([script(42).to_bytes()]),
        };
        let list = [row(node, true)];
        let nodes = wallet_masternodes(
            &[updated],
            &s.chain.stored_history(),
            Some((&list, Some(TIP))),
            &mine,
            Network::Testnet,
        );
        assert_eq!(nodes.len(), 1);
        let share = nodes[0].share.as_ref().expect("owned share");
        assert!(share.reward_address.as_ref() == Some(&target));
        assert!(share.refund_address.as_ref() == Some(&approved.old_reward_address));
        assert!(held_collateral(&nodes) == BTreeSet::from([OutPoint::new(node, 1)]));
    });
}

#[test]
fn standby_variants_conflict_and_only_a_matching_exit_dissolves() {
    run(async |s| {
        let file = s
            .chain
            .prepare_shared_standby(&s.wallet, &s.keys, &s.reg.txid().to_string(), 1, FEE)
            .await
            .unwrap();
        let variants: Vec<Vec<u8>> = file
            .0
            .lines()
            .filter(|l| l.len() > 128 && l.bytes().all(|b| b.is_ascii_hexdigit()))
            .map(|line| {
                assert_eq!(line.len() % 2, 0);
                (0..line.len())
                    .step_by(2)
                    .map(|i| u8::from_str_radix(&line[i..i + 2], 16).unwrap())
                    .collect()
            })
            .collect();
        assert_eq!(variants.len(), 2);
        let full = check_file(&s.reg, &variants[0], false);
        let early = check_file(&s.reg, &variants[1], true);
        assert!(full.txid() != early.txid() && full.input == early.input);
        let mine = Mine {
            voting: &HashSet::new(),
            scripts: &HashSet::from([script(42).to_bytes()]),
        };
        let list = [row(s.reg.txid(), true)];
        let mut unrelated = early.clone();
        if let Some(Payload::ProviderDissolvePayloadType(p)) =
            &mut unrelated.special_transaction_payload
        {
            p.pro_tx_hash = full.txid();
        }
        for (exit, status) in [
            (unrelated, MasternodeStatus::Active),
            (early, MasternodeStatus::Dissolved),
        ] {
            let history = [s.locked.clone(), record(&exit, 51, 1)];
            let nodes = wallet_masternodes(
                &[],
                &history,
                Some((&list, Some(51))),
                &mine,
                Network::Testnet,
            );
            assert!(nodes.len() == 1 && nodes[0].status == status);
            assert!(held_collateral(&nodes) == BTreeSet::from([OutPoint::new(s.reg.txid(), 1)]));
        }
    });
}

// The test retains the caller's original confirmation across processes. This
// is never read by the wallet as a pending record or a network receipt.
fn save_review(root: &Path, r: &SharedExitReview) {
    let fields = (
        &r.pro_tx,
        r.share_index,
        r.share,
        r.penalty,
        r.fee,
        r.refund,
        &r.refund_address,
        r.early_until,
        &r.digest,
    );
    fs::write(root.join("approval"), serde_json::to_vec(&fields).unwrap()).unwrap();
}

fn original_review(root: &Path) -> SharedExitReview {
    let bytes = fs::read(root.join("approval")).unwrap();
    let (pro_tx, share_index, share, penalty, fee, refund, refund_address, early_until, digest) =
        serde_json::from_slice(&bytes).expect("review fixture");
    SharedExitReview {
        pro_tx,
        share_index,
        share,
        penalty,
        fee,
        refund,
        refund_address,
        early_until,
        digest,
    }
}

// Count API entries separately from successful exports. Failed validation
// can enter this wrapper without invoking the underlying key.
async fn export(
    s: &Session,
    client: &SdkAdapter,
    review: &SharedExitReview,
) -> Result<SharedExitFile, SharedError> {
    client.signer_entered().unwrap();
    let file = s
        .chain
        .prepare_shared_exit(&s.wallet, &s.keys, review)
        .await?;
    client.signer_completed().unwrap();
    client.signed_object_ready(&file.0).unwrap();
    Ok(file)
}

async fn replay(s: &Session, client: &SdkAdapter, root: &Path, phase: &str) {
    let approved = original_review(root);
    assert!(approved.pro_tx == s.reg.txid().to_string());
    // An unfinished list must not authorize use of the restored entry.
    s.sync(TIP, TIP - 1, false);
    let view = s.chain.masternodes(&s.wallet, &HashSet::new()).await;
    assert!(
        !view.list_loaded
            && view.nodes.len() == 1
            && view.nodes[0].status == MasternodeStatus::Unknown
    );
    let deposit = OutPoint::new(s.reg.txid(), 1);
    assert!(s.chain.collateral().outpoints() == &BTreeSet::from([deposit]));
    let expected = match phase {
        "unfinished" => SharedError::MasternodeListNotSynced,
        "changed" => {
            s.sync(51, 51, true);
            SharedError::DissolutionTermsChanged
        }
        "stale" => {
            s.sync(TIP, TIP - 1, true);
            SharedError::MasternodeListNotSynced
        }
        _ => panic!("unknown recovery phase"),
    };
    // Let the parent report a second signature, even on byte-identical exports.
    if let Err(reason) = export(s, client, &approved).await {
        assert_eq!(reason, expected);
    }
    assert!(s.chain.collateral().guards_outpoint(&deposit, 1));
}

#[test]
#[ignore = "only the process supervisor can supply a scenario"]
fn exit_child() {
    process::child(|ctx| {
        let root = ctx.root();
        let phase = ctx.phase();
        let client = SdkAdapter::new(
            fs::read_to_string(root.join("receiver.port"))
                .unwrap()
                .parse()
                .unwrap(),
        );
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .unwrap()
            .block_on(async {
                let first = matches!(
                    phase,
                    "send" | "partial" | "malformed" | "old" | "delivered"
                );
                let s = Session::open(root, !first).await;
                if first {
                    let approved = s.review().await;
                    save_review(root, &approved);
                    let file = export(&s, &client, &approved).await.unwrap();
                    let reply = client.submit(SEND, &file.0).unwrap();
                    fs::write(root.join("observed"), format!("{reply:?}")).unwrap();
                } else {
                    replay(&s, &client, root, phase).await;
                }
                s.close().await;
            });
    });
}

fn check_journal(root: &Path, accepted: &[u8], retries: usize) -> io::Result<()> {
    let path = root.join("receiver.sqlite");
    crate::reliability::storage::inspect_databases(root, &[&path], |dbs| {
        let mut query =
            dbs[0].prepare("SELECT kind, body, accepted, valid FROM events ORDER BY seq")?;
        let mut rows = query.query([])?;
        // A04: wrapper entry, completed, object ready, submission, then
        // one wrapper entry per refused recheck. Verify order as well as totals.
        for kind in [1, 5, 6, 2]
            .into_iter()
            .chain(std::iter::repeat_n(1, retries))
        {
            let event = rows.next()?.expect("missing export evidence");
            assert_eq!(event.get::<_, i64>(0)?, kind);
            let body = event.get::<_, Vec<u8>>(1)?;
            if matches!(kind, 6 | 2) {
                assert!(body == accepted, "export and receipt differ");
            } else {
                assert!(body.is_empty());
            }
            assert_eq!(event.get::<_, bool>(2)?, kind == 2);
            assert!(event.get::<_, bool>(3)?);
        }
        assert!(rows.next()?.is_none(), "unexpected export event");
        Ok(())
    })
}

fn scenario(phase: &str, fault: Fault, retry: &str) -> io::Result<()> {
    let mut harness = Harness::new()?;
    let root = harness.root().to_owned();
    let peer = Receiver::start(&root.join("receiver.sqlite"), [(SEND, fault)], effect)?;
    fs::write(root.join("receiver.port"), peer.port().to_string())?;
    if phase == "send" {
        let mut probe = || peer.try_suppressed(SEND);
        harness.run(CHILD, phase, Stop::Receiver(&mut probe))?;
        assert!(!root.join("observed").try_exists()?);
    } else {
        harness.run(CHILD, phase, Stop::Finish)?;
        let expected = match phase {
            "partial" => Reply::Partial,
            "malformed" => Reply::Malformed,
            "old" => Reply::Stale,
            "delivered" => Reply::Accepted,
            _ => panic!("unexpected response scenario"),
        };
        assert_eq!(
            fs::read_to_string(root.join("observed"))?,
            format!("{expected:?}"),
            "incomplete response cannot confirm export"
        );
    }
    let bytes = peer.accepted_bytes(SEND)?.expect("missing accepted file");
    for (index, attempt) in [None, Some("unfinished"), Some(retry)]
        .into_iter()
        .enumerate()
    {
        if let Some(next) = attempt {
            harness.run(CHILD, next, Stop::Finish)?;
        }
        let reg = fixture::inspect(&root);
        check_file(&reg, &bytes, true);
        let counts = peer.counts()?;
        assert_eq!(
            counts.signer_completed, 1,
            "retry produced a second signed exit"
        );
        check_journal(&root, &bytes, index)?;
        assert_eq!(
            counts,
            Counts {
                signer_entered: 1 + index as u64,
                signer_completed: 1,
                signed_object_ready: 1,
                ready_objects: 1,
                transmissions: 1,
                acceptances: 1,
                unique_objects: 1,
                accepted_objects: 1,
                conflicts: 0,
                effects: 1,
            }
        );
    }
    peer.finish()?;
    harness.close()?;
    assert!(!root.try_exists()?);
    Ok(())
}

#[test]
fn lost_export_reply_cannot_reauthorize_changed_terms() -> io::Result<()> {
    scenario("send", Fault::Suppress, "changed")
}

#[test]
fn stale_list_after_lost_reply_must_not_sign_again() -> io::Result<()> {
    scenario("send", Fault::Suppress, "stale")
}

#[test]
fn partial_export_reply_is_not_confirmation() -> io::Result<()> {
    scenario("partial", Fault::Partial, "changed")
}

#[test]
fn malformed_and_old_replies_are_not_confirmation() -> io::Result<()> {
    scenario("malformed", Fault::Malformed, "changed")?;
    scenario("old", Fault::Stale(SEND - 1), "changed")
}

#[test]
fn delivered_export_has_one_effect() -> io::Result<()> {
    scenario("delivered", Fault::Reply, "changed")
}

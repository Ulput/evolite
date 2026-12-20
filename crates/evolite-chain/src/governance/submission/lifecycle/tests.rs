use super::*;
use crate::governance::{
    collateral::Evidence,
    proposal_fee::signed_fixture,
    store::{Store, tests::Sandbox},
};
use dashcore::{Network, Transaction, base58::Base58CkString, consensus::deserialize};
use evolite_api::ProposalCoinSelection;

const TIME: i64 = 1_700_000_000;
const NET: Network = Network::Testnet;
const WALLET: &str = "sample";

async fn save(db: &Store) -> Hash {
    save_at(db, TIME).await
}

async fn save_at(db: &Store, time: i64) -> Hash {
    let mut address = [19; 21];
    address[0] = 140;
    let input = evolite_gov::ProposalDraft {
        name: "Library".into(),
        payment_address: Base58CkString::encode_unbounded(&address)
            .as_str()
            .to_owned(),
        payment_amount: evolite_gov::COIN * 3,
        payment_count: 2,
        first_superblock_height: 4_224,
        url: "https://example.invalid/library".into(),
    };
    let mut object = input.preview(NET, 4_201, time).unwrap();
    let hash = object.hash();
    let (fee_tx, inputs, change, network_fee) = signed_fixture(hash).await;
    let tx: Transaction = deserialize(&fee_tx).unwrap();
    object.collateral_hash = tx.txid().to_byte_array();
    let parsed = evolite_gov::validate_proposal(&object.data, NET, time, true, true).unwrap();
    let fields = ProposalDraft {
        name: input.name,
        payment_address: input.payment_address,
        payment_amount: input.payment_amount.try_into().unwrap(),
        url: input.url,
        payment_count: input.payment_count,
        first_superblock_height: input.first_superblock_height,
        coin_selection: ProposalCoinSelection::Auto,
    };
    let draft = Draft {
        draft_id: "one".into(),
        fields: fields.clone(),
        updated_at: TIME,
    };
    db.save_draft(WALLET, &draft, time).unwrap();
    let signed = SignedProposal {
        draft: fields,
        preview_tip_height: 4_201,
        object,
        inputs,
        network_fee,
        fee_tx,
        start_epoch: parsed.start_epoch,
        end_epoch: parsed.end_epoch,
        change_amount: change
            .as_ref()
            .map_or(0, |coin| coin.amount.try_into().unwrap()),
        change_address: change.map(|coin| coin.address),
        transport: Transport::Rpc,
    };
    db.save_signed(WALLET, &signed, time).unwrap();
    hash
}

fn read(db: &Store, hash: Hash) -> StoredProposal {
    db.proposal(WALLET, hash).unwrap().unwrap()
}

fn anchor() -> Tip {
    Tip {
        height: 4_210,
        hash: [71; 32],
        time: TIME + 1_000,
    }
}

#[tokio::test]
async fn interrupted_fee_relay_still_obeys_the_first_payment_deadline() {
    let sandbox = Sandbox::new();
    let db = sandbox.open();
    let hash = save(&db).await;
    db.begin_broadcast(WALLET, hash, TIME + 1).unwrap();
    drop(db);
    let row = read(&sandbox.open(), hash);
    assert_eq!(row.payment_fact, Fact::OutcomeUnknown);
    let params = evolite_gov::params(NET).unwrap();
    let cutoff = row.signed.draft.first_superblock_height - params.maturity_window;
    assert!(check_fee_deadline(&row, &params, cutoff - 1).is_ok());
    assert_eq!(
        check_fee_deadline(&row, &params, cutoff),
        Err(failure(Error::FirstPaymentDeadline))
    );
}

#[tokio::test]
async fn dropping_a_prepared_relay_preserves_the_fee_and_a_late_worker_cannot_retry() {
    fn assert_send<T: Send + 'static>() {}
    assert_send::<PreparedBroadcast>();
    let sandbox = Sandbox::new();
    let db = sandbox.open();
    let hash = save(&db).await;
    let signed = read(&db, hash).signed;
    let prepared = || PreparedBroadcast {
        hash,
        fee: restored(&signed).unwrap(),
        tip: anchor(),
    };
    drop(prepared());
    drop(db);
    let reopened = sandbox.open();
    let row = read(&reopened, hash);
    let late = prepared();
    late.check_initial(&row, TIME + 1).unwrap();
    assert_eq!(row.payment_fact, Fact::NotSent);
    assert_eq!(row.fee_attempt_count, 0);
    assert_eq!(row.signed.fee_tx, signed.fee_tx);
    reopened.begin_broadcast(WALLET, hash, TIME + 2).unwrap();
    reopened
        .record_payment(WALLET, hash, Fact::NotSent, None, TIME + 3)
        .unwrap();
    let rejected = read(&reopened, hash);
    assert_eq!(rejected.payment_fact, Fact::NotSent);
    assert!(matches!(
        late.check_initial(&rejected, TIME + 90),
        Err(CoreError::BudgetProposal(Error::InFlight))
    ));
}

#[tokio::test]
async fn only_a_matching_active_depth_authorizes_publication() {
    let sandbox = Sandbox::new();
    let db = sandbox.open();
    let hash = save(&db).await;
    let row = read(&db, hash);
    let params = evolite_gov::params(NET).unwrap();
    let tip = anchor();
    let evidence = Evidence {
        object_hash: hash,
        txid: row.signed.object.collateral_hash,
        block_hash: [9; 32],
        height: tip.height - 5,
        vout: 0,
        amount: params.proposal_fee,
        checked_anchor: tip.hash,
        confirmations: 6,
    };
    let fact = |proof| observe(&row, tip, proof, WalletStatus::Unknown, &params);
    assert_eq!(fact(Proof::Verified(evidence)), (Fact::Paid, Some(6)));
    for changed in [
        Evidence {
            height: tip.height - 4,
            ..evidence
        },
        Evidence {
            height: tip.height + 1,
            ..evidence
        },
        Evidence {
            amount: evidence.amount - 1,
            ..evidence
        },
        Evidence {
            confirmations: 5,
            ..evidence
        },
        Evidence {
            object_hash: [3; 32],
            ..evidence
        },
        Evidence {
            txid: [4; 32],
            ..evidence
        },
        Evidence {
            checked_anchor: [5; 32],
            ..evidence
        },
    ] {
        assert_ne!(fact(Proof::Verified(changed)).0, Fact::Paid);
    }
    for confirmations in 1..=5 {
        assert_eq!(
            fact(Proof::Pending(confirmations)),
            (Fact::Confirming { confirmations }, Some(confirmations))
        );
    }
    assert_ne!(fact(Proof::Pending(6)).0, Fact::Paid);
    assert_eq!(fact(Proof::Unavailable), (Fact::NotSent, None));
    assert!(check_object(&row.signed, NET, TIME).is_ok());
    let mut replaced = row.signed.clone();
    replaced.object.time += 1;
    assert!(restored(&replaced).is_err());
    let mut replaced = row.signed.clone();
    replaced.object.collateral_hash = [5; 32];
    assert!(restored(&replaced).is_err());
    let mut replaced = row.signed.clone();
    replaced.object.signature.push(0);
    assert!(check_object(&replaced, NET, TIME).is_err());
    assert!(check_object(&row.signed, NET, row.signed.end_epoch).is_err());
}

#[tokio::test]
async fn restart_and_reorg_keep_the_payment_and_discard_old_echoes() {
    let sandbox = Sandbox::new();
    let db = sandbox.open();
    let hash = save(&db).await;
    let row = read(&db, hash);
    assert_eq!(state(&row, TIME), State::FeeUnsent);
    let first_bytes = db.begin_broadcast(WALLET, hash, TIME + 1).unwrap();
    drop(db);
    let db = sandbox.open();
    let row = read(&db, hash);
    assert_eq!(
        state(&row, TIME + 2),
        State::FeeConfirming {
            confirmations: None
        }
    );
    assert_eq!(next_attempt(&row), Some(TIME + 61));
    assert!(restored(&row.signed).unwrap().bytes() == first_bytes);
    let params = evolite_gov::params(NET).unwrap();
    for (known, fact, count) in [
        (WalletStatus::Unknown, Fact::OutcomeUnknown, None),
        (WalletStatus::Known, Fact::OutcomeUnknown, None),
        (WalletStatus::InMempool, Fact::InMempool, Some(0)),
        (
            WalletStatus::Conflicted,
            Fact::Failed {
                reason: Reason::Conflicted,
            },
            None,
        ),
    ] {
        assert_eq!(
            observe(&row, anchor(), Proof::NotLocated, known, &params),
            (fact, count)
        );
    }
    db.record_payment(WALLET, hash, Fact::Paid, Some(6), TIME + 20)
        .unwrap();
    let delivery = Delivery {
        transport: Transport::Rpc,
        accepted_peers: 0,
        echo_peers: 0,
        rpc_accepted: true,
        rpc_error: None,
        in_budget_list: false,
        not_confirmed: false,
    };
    db.record_submission(WALLET, hash, delivery, TIME + 21)
        .unwrap();
    let row = read(&db, hash);
    assert_eq!(
        state(&row, TIME + 22),
        State::Announced {
            accepted_peers: 0,
            echo_peers: 0
        }
    );
    assert!(!automatic_retry(&row, TIME + 23));
    db.record_echo(WALLET, hash, 1, false, TIME + 24).unwrap();
    assert_ne!(state(&read(&db, hash), TIME + 25), State::Public);
    db.record_echo(WALLET, hash, 2, false, TIME + 26).unwrap();
    drop(db);
    let db = sandbox.open();
    let row = read(&db, hash);
    assert!(pending(&row, TIME + 27));
    assert_eq!(state(&row, TIME + 27), State::Public);
    let (fact, count) = observe(
        &row,
        anchor(),
        Proof::Pending(5),
        WalletStatus::Known,
        &params,
    );
    db.record_payment(WALLET, hash, fact, count, TIME + 28)
        .unwrap();
    let row = read(&db, hash);
    assert_eq!(
        state(&row, TIME + 29),
        State::FeeConfirming {
            confirmations: Some(5)
        }
    );
    assert!(row.was_public && row.confirmed_at.is_none() && row.echo_peers == 0);
    db.record_payment(WALLET, hash, Fact::Paid, Some(6), TIME + 30)
        .unwrap();
    assert_ne!(state(&read(&db, hash), TIME + 31), State::Public);
    assert!(db.begin_broadcast(WALLET, hash, TIME + 120).is_err());
    assert!(restored(&read(&db, hash).signed).unwrap().bytes() == first_bytes);
    db.expire(WALLET, row.signed.end_epoch).unwrap();
    let row = read(&db, hash);
    assert_eq!(state(&row, row.signed.end_epoch), State::Expired);
    assert_eq!(row.payment_fact, Fact::Paid);
}

#[tokio::test]
async fn end_time_releases_the_name_without_reopening_the_old_payment() {
    for public in [false, true] {
        let sandbox = Sandbox::new();
        let mut service = GovernanceService::open(sandbox.path(), NET, WALLET).unwrap();
        let db = &service.store;
        let hash = save(db).await;
        db.begin_broadcast(WALLET, hash, TIME + 1).unwrap();
        db.record_payment(WALLET, hash, Fact::Paid, Some(6), TIME + 2)
            .unwrap();
        db.record_submission(
            WALLET,
            hash,
            Delivery {
                transport: Transport::Rpc,
                accepted_peers: 0,
                echo_peers: if public { 2 } else { 0 },
                rpc_accepted: true,
                rpc_error: None,
                in_budget_list: false,
                not_confirmed: !public,
            },
            TIME + 3,
        )
        .unwrap();
        let before = read(db, hash);
        let end = before.signed.end_epoch;
        let name = before.signed.draft.name.to_ascii_uppercase();
        assert_eq!(
            state(&before, end - 1),
            if public {
                State::Public
            } else {
                State::NotConfirmed
            }
        );
        assert_eq!(db.active_name(WALLET, &name, end - 1).unwrap(), Some(hash));
        assert_eq!(db.active_name(WALLET, &name, end).unwrap(), None);
        assert!(service.check_new_object([91; 32], end).is_ok());
        assert!(matches!(
            service.check_new_object(hash, end),
            Err(CoreError::BudgetProposal(Error::Expired))
        ));
        let after = read(db, hash);
        assert_eq!(after.archived_at.is_some(), public);
        assert_eq!(after.confirmed_at, before.confirmed_at);
        assert_eq!(after.payment_fact, Fact::Paid);
        assert_eq!(after.fee_attempt_count, before.fee_attempt_count);
        assert!(!pending(&after, end - 1));
        assert!(require_live(&after, end - 1).is_err());
        assert!(!automatic_retry(&after, end + 1));
        service.update_own_view(end).unwrap();
        let view = &service.snapshot.proposal_creation.my_proposals[0];
        assert_eq!(
            view.state,
            if public {
                State::Public
            } else {
                State::Expired
            }
        );
        assert!(!view.can_retry && view.retry_at.is_none());
    }
}

#[tokio::test]
async fn failed_independent_echo_preserves_rpc_receipt_without_claiming_publication() {
    let sandbox = Sandbox::new();
    let db = sandbox.open();
    let hash = save(&db).await;
    db.begin_broadcast(WALLET, hash, TIME + 1).unwrap();
    db.record_payment(WALLET, hash, Fact::Paid, Some(6), TIME + 100)
        .unwrap();
    let mut delivery = Delivery {
        transport: Transport::Rpc,
        accepted_peers: 0,
        echo_peers: 0,
        rpc_accepted: true,
        rpc_error: None,
        in_budget_list: false,
        not_confirmed: false,
    };
    assert_eq!(
        delivery_result(&mut delivery, true, Some(Err(session::Error::Timeout))),
        Some(Error::NotConfirmed)
    );
    db.record_submission(WALLET, hash, delivery, TIME + 101)
        .unwrap();
    drop(db);
    let reopened = sandbox.open();
    let row = read(&reopened, hash);
    assert_eq!(row.payment_fact, Fact::Paid);
    assert_eq!(row.rpc_submitted_at, Some(TIME + 101));
    assert_eq!(row.rpc_attempt_count, 1);
    assert!(row.rpc_last_error.is_none());
    assert_eq!((row.accepted_peers, row.echo_peers), (0, 0));
    assert!(!row.in_budget_list && row.confirmed_at.is_none());
    assert_eq!(state(&row, TIME + 102), State::NotConfirmed);
    reopened
        .record_echo(WALLET, hash, 2, true, TIME + 103)
        .unwrap();
    assert_eq!(state(&read(&reopened, hash), TIME + 104), State::Public);
}

#[tokio::test]
async fn permanent_rpc_rejection_blocks_automatic_retry_without_changing_payment() {
    let sandbox = Sandbox::new();
    let db = sandbox.open();
    let hash = save(&db).await;
    db.begin_broadcast(WALLET, hash, TIME + 1).unwrap();
    db.record_payment(WALLET, hash, Fact::Paid, Some(6), TIME + 100)
        .unwrap();
    for (error, retry) in [
        (RpcError::Timeout, true),
        (RpcError::Unavailable, true),
        (RpcError::Rejected, false),
        (RpcError::WrongNetwork, false),
        (RpcError::AuthFailed, false),
        (RpcError::CollateralNotFound, false),
    ] {
        db.record_submission(
            WALLET,
            hash,
            Delivery {
                transport: Transport::Rpc,
                accepted_peers: 0,
                echo_peers: 0,
                rpc_accepted: false,
                rpc_error: Some(error),
                in_budget_list: false,
                not_confirmed: true,
            },
            TIME + 101,
        )
        .unwrap();
        let row = read(&db, hash);
        assert_eq!(row.payment_fact, Fact::Paid);
        assert_eq!(row.rpc_last_error, Some(error));
        assert_eq!(automatic_retry(&row, TIME + 2_000), retry);
        assert!(!automatic_retry(&row, TIME + 102));
    }
}

#[tokio::test]
async fn restart_cannot_silently_replace_rpc_with_direct_peer_announcement() {
    let sandbox = Sandbox::new();
    let db = sandbox.open();
    let hash = save(&db).await;
    db.begin_broadcast(WALLET, hash, TIME + 1).unwrap();
    db.broadcast_accepted(WALLET, hash).unwrap();
    db.record_payment(WALLET, hash, Fact::Paid, Some(6), TIME + 2)
        .unwrap();
    let row = read(&db, hash);
    drop(db);
    let mut service = GovernanceService::open(sandbox.path(), NET, WALLET).unwrap();
    service.update_own_view(TIME + 3).unwrap();
    let view = &service.snapshot.proposal_creation.my_proposals[0];
    assert_eq!(view.state, State::ReadyToSubmit);
    assert_eq!(view.last_error, Some(Error::RpcNotConfigured));
    assert_eq!(service.resumed_transport(&row, false), Transport::Rpc);
    assert_eq!(service.resumed_transport(&row, true), Transport::Rpc);
    service
        .set_submit_config(ProposalSubmitConfig {
            transport: Transport::P2p,
            rpc_host: None,
            auth: None,
            remote_consent: None,
        })
        .unwrap();
    assert_eq!(service.resumed_transport(&row, false), Transport::Rpc);
    assert_eq!(service.resumed_transport(&row, true), Transport::P2p);
}

fn anchored_burn(row: &StoredProposal, tip: Tip, confirmations: u32) -> Proof {
    Proof::Verified(Evidence {
        object_hash: row.signed.object.hash(),
        txid: row.signed.object.collateral_hash,
        block_hash: [9; 32],
        height: tip.height + 1 - confirmations,
        vout: 0,
        amount: evolite_gov::COIN,
        checked_anchor: tip.hash,
        confirmations,
    })
}

#[tokio::test]
async fn recovery_finds_a_new_terminal_row_and_follows_depth_in_one_session() {
    use std::time::{Duration, Instant};
    let sandbox = Sandbox::new();
    let mut service = GovernanceService::open(sandbox.path(), NET, WALLET).unwrap();
    let hash = save(&service.store).await;
    let end = service.own(hash).unwrap().signed.end_epoch;
    let at = Instant::now();
    let tip = anchor();
    let rows = service.store.recovery_hashes(WALLET, TIME).unwrap();
    assert!(service.submission.history.select(&rows, tip, at).is_none());
    service
        .store
        .begin_broadcast(WALLET, hash, TIME + 1)
        .unwrap();
    service.store.expire(WALLET, end).unwrap();
    let rows = service.store.recovery_hashes(WALLET, end).unwrap();
    assert_eq!(
        service.submission.history.select(&rows, tip, at),
        Some(hash)
    );
    let row = service.own(hash).unwrap();
    let complete = service
        .reconcile_terminal(&row, tip, Proof::Unavailable, WalletStatus::Unknown, end)
        .unwrap();
    assert!(!complete);
    service.submission.history.finish(hash, tip, complete, at);
    assert!(service.submission.history.select(&rows, tip, at).is_none());
    let after = at + Duration::from_secs(31);
    assert_eq!(
        service.submission.history.select(&rows, tip, after),
        Some(hash)
    );
    let complete = service
        .reconcile_terminal(&row, tip, Proof::Pending(1), WalletStatus::Known, end + 1)
        .unwrap();
    assert!(complete);
    service
        .submission
        .history
        .finish(hash, tip, complete, after);
    assert!(
        service
            .submission
            .history
            .select(&rows, tip, after)
            .is_none()
    );
    let confirming = service.own(hash).unwrap();
    assert_eq!(
        confirming.payment_fact,
        Fact::Confirming { confirmations: 1 }
    );
    let later = Tip {
        hash: [70; 32],
        height: tip.height + 5,
        ..tip
    };
    assert_eq!(
        service.submission.history.select(&rows, later, after),
        Some(hash)
    );
    let complete = service
        .reconcile_terminal(
            &confirming,
            later,
            anchored_burn(&confirming, later, 6),
            WalletStatus::Known,
            end + 2,
        )
        .unwrap();
    service
        .submission
        .history
        .finish(hash, later, complete, after);
    let paid = service.own(hash).unwrap();
    assert_eq!(paid.payment_fact, Fact::Paid);
    assert_eq!(paid.payment_height, Some(tip.height));
    assert_eq!(state(&paid, end + 3), State::Expired);
    assert!(!automatic_retry(&paid, end + 3));
    assert!(
        service
            .submission
            .history
            .select(&rows, later, after)
            .is_none()
    );
    service.request_proposal_recheck();
    assert_eq!(
        service.submission.history.select(&rows, later, after),
        Some(hash)
    );
}

#[test]
fn each_recovery_tick_picks_one_row_without_starving_older_history() {
    use std::time::{Duration, Instant};
    let mut history = Recovery::default();
    let hashes = [[1; 32], [2; 32], [3; 32]];
    let mut tip = anchor();
    let mut at = Instant::now();
    for (index, expected) in hashes.iter().copied().cycle().take(6).enumerate() {
        tip.hash = [index as u8; 32];
        assert_eq!(history.select(&hashes, tip, at), Some(expected));
        history.finish(expected, tip, false, at);
        at += Duration::from_secs(31);
    }
}

#[tokio::test]
async fn expired_burn_can_confirm_late_without_reactivating_publication() {
    let sandbox = Sandbox::new();
    let db = sandbox.open();
    let hash = save(&db).await;
    let end = read(&db, hash).signed.end_epoch;
    db.begin_broadcast(WALLET, hash, TIME + 1).unwrap();
    db.expire(WALLET, end).unwrap();
    assert!(!db.held_inputs_all_wallets().unwrap().is_empty());
    drop(db);
    let service = GovernanceService::open(sandbox.path(), NET, WALLET).unwrap();
    assert!(!service.has_pending_proposals().unwrap());
    assert!(service.has_proposal_recovery_work().unwrap());
    let row = service.own(hash).unwrap();
    let tip = anchor();
    assert_eq!(row.payment_fact, Fact::OutcomeUnknown);
    service
        .reconcile_terminal(
            &row,
            tip,
            anchored_burn(&row, tip, 6),
            WalletStatus::Known,
            end + 1,
        )
        .unwrap();
    drop(service);
    let service = GovernanceService::open(sandbox.path(), NET, WALLET).unwrap();
    let paid = service.own(hash).unwrap();
    assert_eq!(state(&paid, end + 2), State::Expired);
    assert_eq!(paid.payment_fact, Fact::Paid);
    assert_eq!(paid.payment_height, Some(tip.height - 5));
    assert!(service.store.held_inputs_all_wallets().unwrap().is_empty());
    service
        .reconcile_terminal(
            &paid,
            tip,
            Proof::Unavailable,
            WalletStatus::Unknown,
            end + 2,
        )
        .unwrap();
    let paid = service.own(hash).unwrap();
    assert_eq!(paid.payment_fact, Fact::Paid);
    assert_eq!(paid.fee_confirmed_at, Some(end + 1));
    assert!(paid.submitted_at.is_none() && paid.confirmed_at.is_none());
    assert!(
        service
            .store
            .begin_broadcast(WALLET, hash, end + 3)
            .is_err()
    );
}

#[tokio::test]
async fn contradictory_proof_keeps_both_facts_and_cannot_restart_a_failed_payment() {
    let sandbox = Sandbox::new();
    let db = sandbox.open();
    let hash = save(&db).await;
    let failure = Fact::Failed {
        reason: Reason::Conflicted,
    };
    db.begin_broadcast(WALLET, hash, TIME + 1).unwrap();
    db.record_payment_at_tip(WALLET, hash, failure, None, TIME + 2, 4_202)
        .unwrap();
    drop(db);
    let service = GovernanceService::open(sandbox.path(), NET, WALLET).unwrap();
    let failed = service.own(hash).unwrap();
    assert!(!pending(&failed, TIME + 3));
    assert!(matches!(
        require_live(&failed, TIME + 3),
        Err(CoreError::BudgetProposal(Error::FeeFailed))
    ));
    let tip = anchor();
    service
        .reconcile_terminal(
            &failed,
            tip,
            Proof::Unavailable,
            WalletStatus::ConflictUnverified,
            TIME + 3,
        )
        .unwrap();
    assert_eq!(service.own(hash).unwrap().payment_fact, failure);
    service
        .reconcile_terminal(
            &failed,
            tip,
            Proof::Pending(3),
            WalletStatus::Known,
            TIME + 4,
        )
        .unwrap();
    let late = service.own(hash).unwrap();
    assert_eq!(late.payment_fact, Fact::Confirming { confirmations: 3 });
    assert_eq!(
        state(&late, TIME + 5),
        State::FeeFailed {
            reason: Reason::Conflicted
        }
    );
    assert!(!pending(&late, TIME + 5));
    assert!(next_attempt(&late).is_none());
    let later = Tip {
        height: tip.height + 3,
        ..tip
    };
    service
        .reconcile_terminal(
            &late,
            later,
            anchored_burn(&late, later, 6),
            WalletStatus::Known,
            TIME + 6,
        )
        .unwrap();
    drop(service);
    let mut service = GovernanceService::open(sandbox.path(), NET, WALLET).unwrap();
    let paid = service.own(hash).unwrap();
    service
        .reconcile_terminal(
            &paid,
            later,
            anchored_burn(&paid, later, 6),
            WalletStatus::Known,
            TIME + 7,
        )
        .unwrap();
    service.update_own_view(TIME + 7).unwrap();
    let view = &service.snapshot.proposal_creation.my_proposals[0];
    assert_eq!(
        view.state,
        State::FeeFailed {
            reason: Reason::Conflicted
        }
    );
    let history = view.historical_failure.unwrap();
    assert_eq!(history.reason, Reason::Conflicted);
    assert_eq!(history.failed_at, TIME + 2);
    assert_eq!(history.failed_block_height, Some(4_202));
    let conflict = view.reconciliation_conflict.unwrap();
    assert!(conflict.historical == history);
    assert_eq!(conflict.current_payment_fact, Fact::Paid);
    assert_eq!(conflict.detected_at, TIME + 4);
    assert_eq!(view.payment_fact, Fact::Paid);
    assert_eq!(paid.payment_height, Some(later.height - 5));
    assert_eq!(view.fee_confirmations, Some(6));
    assert_eq!(view.last_error, Some(Error::ReconciliationConflict));
    assert!(!view.can_retry && view.submitted_at.is_none() && view.confirmed_at.is_none());
    assert_eq!(paid.submission_attempt_count, 0);
    assert!(!pending(&paid, TIME + 7));
    assert!(!automatic_retry(&paid, TIME + 7));
    assert!(matches!(
        require_live(&paid, TIME + 7),
        Err(CoreError::BudgetProposal(Error::ReconciliationConflict))
    ));
    assert!(matches!(
        service
            .store
            .active_name(WALLET, &paid.signed.draft.name, TIME + 7),
        Ok(None)
    ));
    assert!(matches!(
        service.check_new_object(hash, TIME + 7),
        Err(CoreError::BudgetProposal(Error::ReconciliationConflict))
    ));
    assert!(service.check_new_object([91; 32], TIME + 7).is_ok());
    assert!(
        service
            .store
            .begin_broadcast(WALLET, hash, TIME + 90)
            .is_err()
    );
    assert!(
        service
            .store
            .record_echo(WALLET, hash, 2, false, TIME + 90)
            .is_err()
    );
}

fn wall_clock() -> i64 {
    i64::try_from(
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs(),
    )
    .unwrap()
}

fn chain_paths(sandbox: &Sandbox) -> crate::chain::ChainPaths {
    let dir = sandbox.path();
    crate::chain::ChainPaths {
        spv: dir.join("spv"),
        store: dir
            .join("wallets")
            .join("testnet")
            .join("platform-wallet.db"),
        core_node: dir.join("core-node.txt"),
        held_since: dir.join("held-since.json"),
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_tip_change_during_a_retry_is_a_budget_read_error_and_stops_publication() {
    let sandbox = Sandbox::new();
    let mut service = GovernanceService::open(sandbox.path(), NET, WALLET).unwrap();
    let time = wall_clock();
    let hash = save_at(&service.store, time).await;
    service
        .store
        .begin_broadcast(WALLET, hash, time + 1)
        .unwrap();
    service
        .store
        .record_payment(WALLET, hash, Fact::Paid, Some(6), time + 2)
        .unwrap();
    let before = service.own(hash).unwrap();
    let chain = crate::chain::Chain::default();
    chain.open_store_only(&chain_paths(&sandbox)).await.unwrap();
    let (_, wallet) = chain.open_wallet(&[23; 64], 0).await.unwrap();
    chain.set_status(|status| {
        status.headers = Some(crate::sync::Stage {
            height: 4_210,
            target: 4_210,
            done: true,
        });
        status.wallet_synced = Some(4_210);
        status.wallet_at_tip = Some(4_210);
    });
    let first = Tip {
        height: 4_210,
        hash: [71; 32],
        time: time + 1_000,
    };
    let next = Tip {
        height: 4_211,
        hash: [72; 32],
        time: time + 1_001,
    };
    let _script = crate::governance::outpoints::script_tips([Some(first), Some(next)]);
    let result = service.advance(&chain, &wallet, &before, first, true).await;
    match result {
        Err(CoreError::BudgetProposal(Error::ReadUnavailable)) => {}
        other => panic!("expected a budget read failure, got {other:?}"),
    }
    let after = service.own(hash).unwrap();
    assert_eq!(after.payment_fact, Fact::OutcomeUnknown);
    assert_eq!(after.fee_attempt_count, before.fee_attempt_count);
    assert_eq!(after.fee_attempt_count, 1);
    assert_eq!(
        after.submission_attempt_count,
        before.submission_attempt_count
    );
    assert_eq!(after.rpc_attempt_count, before.rpc_attempt_count);
    assert!(after.submitted_at.is_none() && after.rpc_submitted_at.is_none());
    assert!(after.confirmed_at.is_none());
    drop(wallet);
    chain.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn synced_wallet_without_a_live_anchor_reports_a_budget_read_failure() {
    let sandbox = Sandbox::new();
    let chain = crate::chain::Chain::default();
    chain.open_store_only(&chain_paths(&sandbox)).await.unwrap();
    let (_, wallet) = chain.open_wallet(&[23; 64], 0).await.unwrap();
    chain.set_status(|status| {
        status.headers = Some(crate::sync::Stage {
            height: 4_210,
            target: 4_210,
            done: true,
        });
        status.wallet_synced = Some(4_210);
        status.wallet_at_tip = Some(4_210);
    });
    let id = evolite_common::hex(&wallet.wallet_id());
    let mut service = GovernanceService::open(sandbox.path(), NET, &id).unwrap();
    service.refresh_proposals(&chain, &wallet).await.unwrap();
    let creation = &service.snapshot.proposal_creation;
    assert!(creation.enabled);
    assert_eq!(
        creation.disabled_reason,
        Some(evolite_api::BudgetProposalBlock::ReadUnavailable)
    );
    drop(service);
    drop(wallet);
    chain.stop().await;
}

use super::*;
use crate::governance::proposal_fee::signed_fixture;
use crate::governance::store::tests::{Sandbox, candidate};
use evolite_api::{BudgetProposalFailureReason, ProposalOutpoint};
use key_wallet::dashcore::{Transaction, consensus::deserialize};

#[path = "../../../../../tests/reliability/state_model/real.rs"]
mod state_model;

fn draft(fields: ProposalDraft) -> Draft {
    Draft {
        draft_id: "draft".into(),
        fields,
        updated_at: 600,
    }
}

pub(in crate::governance) async fn signed() -> SignedProposal {
    let fields = validate_proposal(&candidate(1).data, Network::Testnet, 0, false, true).unwrap();
    let preview_tip_height = 4201;
    let params = evolite_gov::params(Network::Testnet).unwrap();
    let first_superblock_height =
        evolite_gov::first_payment_choices(&params, preview_tip_height).unwrap()[2];
    let mut object = evolite_gov::ProposalDraft {
        name: fields.name,
        url: fields.url,
        payment_address: fields.payment_address,
        payment_amount: fields.payment_amount,
        payment_count: 1,
        first_superblock_height,
    }
    .preview(Network::Testnet, preview_tip_height, 500)
    .unwrap();
    let fields = validate_proposal(&object.data, Network::Testnet, 0, false, true).unwrap();
    let (fee_tx, inputs, change, network_fee) = signed_fixture(object.hash()).await;
    let tx: Transaction = deserialize(&fee_tx).unwrap();
    object.collateral_hash = tx.txid().to_byte_array();
    let draft = ProposalDraft {
        name: fields.name,
        url: fields.url,
        payment_address: fields.payment_address,
        payment_amount: fields.payment_amount.try_into().unwrap(),
        payment_count: 1,
        first_superblock_height,
        coin_selection: ProposalCoinSelection::Manual {
            outpoints: inputs.iter().map(|coin| coin.outpoint.clone()).collect(),
        },
    };
    SignedProposal {
        draft,
        preview_tip_height,
        object,
        fee_tx,
        inputs,
        network_fee,
        start_epoch: fields.start_epoch,
        end_epoch: fields.end_epoch,
        change_amount: change.as_ref().map_or(0, |c| c.amount.try_into().unwrap()),
        change_address: change.map(|c| c.address),
        transport: ProposalSubmitTransport::Auto,
    }
}

pub(in crate::governance) fn save(db: &Store, s: &SignedProposal) -> Id {
    db.save_draft("a", &draft(s.draft.clone()), 600).unwrap();
    db.save_signed("a", s, 601).unwrap();
    s.object.hash()
}

fn get(db: &Store, hash: Id) -> StoredProposal {
    db.proposal("a", hash).unwrap().unwrap()
}

fn rpc_accepted() -> Delivery {
    Delivery {
        transport: ProposalSubmitTransport::Rpc,
        accepted_peers: 0,
        echo_peers: 0,
        rpc_accepted: true,
        rpc_error: None,
        in_budget_list: false,
        not_confirmed: false,
    }
}

#[test]
fn one_draft_per_wallet_preserves_invalid_fields_and_manual_selection() {
    let dir = Sandbox::new();
    let db = dir.open();
    let mut first = draft(ProposalDraft::default());
    db.save_draft("a", &first, 1).unwrap();
    first.draft_id = "revised".into();
    first.fields.payment_amount = -1;
    first.fields.coin_selection = ProposalCoinSelection::Manual {
        outpoints: vec![ProposalOutpoint {
            txid: "incomplete".into(),
            vout: 2,
        }],
    };
    db.save_draft("a", &first, 2).unwrap();
    assert!(!db.discard_draft("a", "draft").unwrap());
    drop(db);
    let db = dir.open();
    assert!(db.draft("b").unwrap().is_none());
    let saved = db.draft("a").unwrap().unwrap();
    assert_eq!(saved.updated_at, 2);
    assert!(saved.fields == first.fields);
    assert!(db.held_inputs_all_wallets().unwrap().is_empty());
    assert!(db.discard_draft("a", "revised").unwrap());
    assert!(db.draft("a").unwrap().is_none());
}

#[tokio::test]
async fn crash_before_and_after_attempt_never_replaces_the_signed_bytes() {
    let dir = Sandbox::new();
    let s = signed().await;
    let hash = save(&dir.open(), &s);
    let db = dir.open();
    assert!(db.draft("a").unwrap().is_none());
    assert!(db.proposal("b", hash).unwrap().is_none());
    assert_eq!(get(&db, hash).payment_fact, Payment::NotSent);
    assert!(db.held_inputs_all_wallets().unwrap() == s.outpoints().unwrap());
    assert!(db.reserved().unwrap().1 == s.change_address.clone().into_iter().collect::<Vec<_>>());
    assert!(db.active_name("a", "SUPPORT", 602).unwrap() == Some(hash));
    assert!(db.active_name("b", "support", 602).unwrap().is_none());
    assert_eq!(
        db.save_signed("a", &s, 603),
        Err(StoreError::SameNameInProgress { hash })
    );
    assert!(db.begin_broadcast("a", hash, 610).unwrap() == s.fee_tx);
    drop(db);
    let db = dir.open();
    let saved = get(&db, hash);
    assert_eq!(saved.payment_fact, Payment::OutcomeUnknown);
    assert_eq!(saved.fee_confirmations, None);
    assert!(saved.signed.transport == ProposalSubmitTransport::Auto);
    assert!(matches!(
        db.begin_broadcast("a", hash, 669),
        Err(StoreError::Cooldown)
    ));
    assert!(db.begin_broadcast("a", hash, 670).unwrap() == s.fee_tx);
    db.record_payment("a", hash, Payment::NotSent, None, 671)
        .unwrap();
    let after = get(&db, hash);
    assert_eq!(after.fee_attempt_count, 2);
    assert_eq!(after.fee_sent_at, Some(610));
    assert_eq!(after.fee_last_attempt_at, Some(670));
    assert_eq!(after.payment_fact, Payment::OutcomeUnknown);
    assert_eq!(db.own_proposals("a").unwrap().len(), 1);
}

#[tokio::test]
async fn payment_reorg_blocks_submission_and_rpc_success_is_not_publication() {
    let dir = Sandbox::new();
    let db = dir.open();
    let s = signed().await;
    let hash = save(&db, &s);
    db.begin_broadcast("a", hash, 610).unwrap();
    db.record_payment("a", hash, Payment::NotSent, None, 611)
        .unwrap();
    assert_eq!(get(&db, hash).payment_fact, Payment::NotSent);
    db.begin_broadcast("a", hash, 612).unwrap();
    db.record_payment("a", hash, Payment::NotSent, None, 613)
        .unwrap();
    assert_eq!(get(&db, hash).payment_fact, Payment::NotSent);
    db.begin_broadcast("a", hash, 614).unwrap();
    db.broadcast_accepted("a", hash).unwrap();
    let ack = get(&dir.open(), hash);
    assert!(ack.fee_broadcast_ok);
    assert_eq!(ack.payment_fact, Payment::OutcomeUnknown);
    db.record_payment("a", hash, Payment::InMempool, Some(0), 620)
        .unwrap();
    assert_eq!(get(&db, hash).fee_confirmations, Some(0));
    let five = Payment::Confirming { confirmations: 5 };
    db.record_payment("a", hash, five, Some(5), 630).unwrap();
    assert_eq!(
        db.record_submission("a", hash, rpc_accepted(), 630),
        Err(StoreError::Conflict)
    );
    assert_eq!(
        db.record_payment("a", hash, Payment::Paid, Some(5), 631),
        Err(StoreError::Invalid)
    );
    assert_eq!(get(&db, hash).payment_fact, five);
    db.record_payment("a", hash, Payment::Paid, Some(6), 640)
        .unwrap();
    assert!(db.held_inputs_all_wallets().unwrap().is_empty());
    db.record_payment("a", hash, five, Some(5), 650).unwrap();
    assert_eq!(
        db.record_submission("a", hash, rpc_accepted(), 650),
        Err(StoreError::Conflict)
    );
    assert!(!db.held_inputs_all_wallets().unwrap().is_empty());
    db.record_payment("a", hash, Payment::Paid, Some(6), 660)
        .unwrap();
    db.reserve_announcements("a", hash, &[[1; 32], [2; 32], [3; 32]])
        .unwrap();
    db.reserve_announcements("a", hash, &[[2; 32], [4; 32]])
        .unwrap();
    assert!(
        dir.open().proposal_announcements("a", hash).unwrap()
            == [[1; 32], [2; 32], [3; 32], [4; 32]]
    );
    assert!(db.proposal_announcements("b", hash).is_err());
    db.record_submission("a", hash, rpc_accepted(), 661)
        .unwrap();
    let saved = get(&db, hash);
    assert_eq!(saved.rpc_submitted_at, Some(661));
    assert_eq!(saved.accepted_peers, 0);
    assert_eq!(saved.confirmed_at, None);
    let mut invalid = saved.clone();
    invalid.confirmed_at = Some(662);
    invalid.was_public = true;
    assert_eq!(invalid.check_facts(), Err(StoreError::Invalid));
    db.record_echo("a", hash, 0, false, 663).unwrap();
    assert!(get(&db, hash).not_confirmed);
    assert_eq!(get(&dir.open(), hash).last_echo_at, Some(663));
    db.record_echo("a", hash, 1, true, 670).unwrap();
    assert_eq!(get(&dir.open(), hash).confirmed_at, None);
    db.record_echo("a", hash, 1, false, 671).unwrap();
    assert_eq!(get(&db, hash).confirmed_at, None);
    db.record_echo("a", hash, 2, false, 680).unwrap();
    assert_eq!(get(&db, hash).confirmed_at, Some(680));
    db.record_terminal_payment("a", hash, Payment::Paid, Some(7), 682, 5007)
        .unwrap();
    assert_eq!(get(&db, hash).confirmed_at, Some(680));
    assert_eq!(get(&db, hash).payment_height, Some(5001));
    db.record_payment("a", hash, Payment::OutcomeUnknown, None, 690)
        .unwrap();
    let reverted = get(&db, hash);
    assert!(reverted.was_public);
    assert_eq!(reverted.confirmed_at, None);
    assert_eq!(reverted.echo_peers, 0);
    assert!(!reverted.in_budget_list);
    assert!(matches!(
        db.begin_broadcast("a", hash, 880),
        Err(StoreError::Conflict)
    ));
}

#[tokio::test]
async fn expiry_preserves_payment_evidence_and_never_automatically_reopens_a_spend() {
    let s = signed().await;
    for fact in [Payment::NotSent, Payment::OutcomeUnknown, Payment::Paid] {
        let dir = Sandbox::new();
        let db = dir.open();
        let hash = save(&db, &s);
        if fact != Payment::NotSent {
            db.begin_broadcast("a", hash, 610).unwrap();
        }
        if fact == Payment::Paid {
            db.record_payment("a", hash, fact, Some(6), 620).unwrap();
        }
        let before = get(&db, hash);
        db.expire("a", s.end_epoch).unwrap();
        let after = get(&dir.open(), hash);
        assert!(after.expired);
        assert_eq!(after.payment_fact, fact);
        assert_eq!(after.fee_confirmed_at, before.fee_confirmed_at);
        assert_eq!(after.fee_sent_at, before.fee_sent_at);
        assert_eq!(after.fee_confirmations, before.fee_confirmations);
        assert_eq!(
            !dir.open().held_inputs_all_wallets().unwrap().is_empty(),
            fact == Payment::OutcomeUnknown
        );
        assert!(
            db.active_name("a", "support", s.end_epoch)
                .unwrap()
                .is_none()
        );
        assert!(db.begin_broadcast("a", hash, s.end_epoch + 1).is_err());
        assert!(
            db.record_submission("a", hash, rpc_accepted(), s.end_epoch + 1)
                .is_err()
        );
    }
}

#[tokio::test]
async fn proven_conflict_releases_name_and_inputs_but_never_retries_old_bytes() {
    let dir = Sandbox::new();
    let db = dir.open();
    let s = signed().await;
    let hash = save(&db, &s);
    db.begin_broadcast("a", hash, 610).unwrap();
    let failed = Payment::Failed {
        reason: BudgetProposalFailureReason::Conflicted,
    };
    db.record_payment("a", hash, failed, None, 620).unwrap();
    assert!(db.active_name("a", "support", 621).unwrap().is_none());
    assert!(db.held_inputs_all_wallets().unwrap().is_empty());
    assert!(db.begin_broadcast("a", hash, 680).is_err());
    assert_eq!(db.own_proposals("a").unwrap().len(), 1);
}

#[tokio::test]
async fn late_payment_after_failure_is_evidence_only_and_survives_restart() {
    let dir = Sandbox::new();
    let db = dir.open();
    let s = signed().await;
    let hash = save(&db, &s);
    db.begin_broadcast("a", hash, 610).unwrap();
    let reason = BudgetProposalFailureReason::Conflicted;
    let failed = Payment::Failed { reason };
    db.record_payment_at_tip("a", hash, failed, None, 620, 5000)
        .unwrap();
    assert!(db.active_name("a", "Support", 621).unwrap().is_none());
    drop(db);

    let db = dir.open();
    let confirming = Payment::Confirming { confirmations: 2 };
    assert!(
        db.record_payment_at_tip("a", hash, confirming, Some(2), 630, 5002)
            .is_err()
    );
    db.record_terminal_payment("a", hash, confirming, Some(2), 630, 5002)
        .unwrap();
    let row = get(&db, hash);
    assert!(row.payment_conflict());
    assert!(!row.active());
    assert_eq!(row.payment_fact, confirming);
    assert_eq!(row.payment_height, Some(5001));
    assert!(db.held_inputs_all_wallets().unwrap() == s.outpoints().unwrap());
    assert!(db.active_name("a", "SUPPORT", 631).unwrap().is_none());
    assert!(db.active_name("a", "another", 631).unwrap().is_none());
    assert!(db.active_name("b", "support", 631).unwrap().is_none());

    db.record_terminal_payment("a", hash, Payment::Paid, Some(6), 640, 5006)
        .unwrap();
    drop(db);
    let db = dir.open();
    db.record_terminal_payment("a", hash, Payment::Paid, Some(6), 650, 5006)
        .unwrap();
    db.record_terminal_payment("a", hash, Payment::OutcomeUnknown, None, 660, 5007)
        .unwrap();
    let row = get(&dir.open(), hash);
    assert_eq!(row.failure_reason, Some(reason));
    let restored = dir.open().terminal_rows("a", 660).unwrap();
    assert_eq!(restored.len(), 1);
    assert!(restored[0].disputed && restored[0].failed);
    assert!(restored[0].hash == hash && restored[0].fee_txid == s.object.collateral_hash);
    assert!(db.recovery_hashes("a", 660).unwrap() == [hash]);
    assert!(db.recovery_hashes("b", 660).unwrap().is_empty());
    assert_eq!(row.failure_at, Some(620));
    assert_eq!(row.failure_height, Some(5000));
    assert_eq!(row.conflict_detected_at, Some(630));
    assert_eq!(row.fee_confirmed_at, Some(640));
    assert_eq!(row.payment_fact, Payment::Paid);
    assert_eq!(row.payment_height, Some(5001));
    assert_eq!(row.fee_confirmations, Some(6));
    assert!(row.payment_conflict());
    assert!(!row.active());
    assert_eq!(row.confirmed_at, None);
    assert_eq!(row.submission_attempt_count, 0);
    assert!(db.held_inputs_all_wallets().unwrap().is_empty());
    assert!(db.begin_broadcast("a", hash, 670).is_err());
    assert!(
        db.record_submission("a", hash, rpc_accepted(), 670)
            .is_err()
    );
    assert!(db.record_echo("a", hash, 2, true, 670).is_err());
    assert!(db.reserve_announcements("a", hash, &[[1; 32]]).is_err());
    assert!(matches!(
        db.save_signed("a", &s, 670),
        Err(StoreError::ReconciliationConflict)
    ));
    assert!(
        db.record_terminal_payment("a", hash, failed, None, 680, 5008)
            .is_err()
    );
    assert_eq!(get(&dir.open(), hash).payment_fact, Payment::Paid);
}

#[tokio::test]
async fn terminal_reconciliation_preserves_the_original_delivery_record() {
    let dir = Sandbox::new();
    let db = dir.open();
    let signed = signed().await;
    let hash = save(&db, &signed);
    db.begin_broadcast("a", hash, 610).unwrap();
    db.record_payment_at_tip("a", hash, Payment::Paid, Some(6), 620, 5000)
        .unwrap();
    db.record_submission("a", hash, rpc_accepted(), 625)
        .unwrap();
    db.record_payment_at_tip("a", hash, Payment::OutcomeUnknown, None, 630, 5001)
        .unwrap();
    let failed = Payment::Failed {
        reason: BudgetProposalFailureReason::Replaced,
    };
    db.record_payment_at_tip("a", hash, failed, None, 640, 5001)
        .unwrap();
    let before = get(&db, hash);
    for (fact, count, time) in [
        (Payment::InMempool, 0, 660),
        (Payment::Paid, 6, 670),
        (Payment::Confirming { confirmations: 5 }, 5, 680),
    ] {
        db.record_terminal_payment("a", hash, fact, Some(count), time, 5010)
            .unwrap();
        let current = get(&dir.open(), hash);
        assert_eq!(current.failure_reason, before.failure_reason);
        assert_eq!(current.failure_height, before.failure_height);
        assert_eq!(current.failure_at, before.failure_at);
        assert_eq!(current.conflict_detected_at, Some(660));
        assert_eq!(current.payment_fact, fact);
        assert_eq!(current.fee_confirmations, Some(count));
        assert_eq!(current.accepted_peers, before.accepted_peers);
        assert_eq!(current.echo_peers, before.echo_peers);
        assert_eq!(current.rpc_attempt_count, before.rpc_attempt_count);
        assert_eq!(current.rpc_submitted_at, before.rpc_submitted_at);
        assert_eq!(
            current.submission_attempt_count,
            before.submission_attempt_count
        );
        assert_eq!(current.submitted_at, before.submitted_at);
        assert_eq!(current.confirmed_at, before.confirmed_at);
        assert_eq!(current.in_budget_list, before.in_budget_list);
        assert!(!current.active() && current.payment_conflict());
    }
}

#[tokio::test]
async fn an_expired_uncertain_spend_can_settle_without_becoming_eligible_for_submission() {
    let dir = Sandbox::new();
    let db = dir.open();
    let s = signed().await;
    let hash = save(&db, &s);
    db.begin_broadcast("a", hash, 610).unwrap();
    db.expire("a", s.end_epoch).unwrap();
    assert!(!db.held_inputs_all_wallets().unwrap().is_empty());
    drop(db);
    let db = dir.open();
    db.record_terminal_payment("a", hash, Payment::Paid, Some(6), s.end_epoch + 1, 5006)
        .unwrap();
    let row = get(&dir.open(), hash);
    assert!(row.expired && !row.active() && !row.payment_conflict());
    assert_eq!(row.failure_reason, None);
    assert_eq!(row.payment_fact, Payment::Paid);
    assert_eq!(row.payment_height, Some(5001));
    assert!(db.held_inputs_all_wallets().unwrap().is_empty());
    assert!(
        db.record_submission("a", hash, rpc_accepted(), s.end_epoch + 2)
            .is_err()
    );
}

#[tokio::test]
async fn deadline_releases_the_name_without_erasing_publication_or_reopening_the_spend() {
    let signed = signed().await;
    for published in [true, false] {
        let dir = Sandbox::new();
        let db = dir.open();
        let hash = save(&db, &signed);
        db.begin_broadcast("a", hash, 610).unwrap();
        db.record_payment_at_tip("a", hash, Payment::Paid, Some(6), 620, 5000)
            .unwrap();
        db.record_submission("a", hash, rpc_accepted(), 630)
            .unwrap();
        db.record_echo("a", hash, if published { 2 } else { 0 }, false, 640)
            .unwrap();
        let end = signed.end_epoch;
        // A pre-archive journal omits this optional observation.
        let raw: Vec<u8> = db
            .db
            .query_row("SELECT facts FROM own_proposals", [], |row| row.get(0))
            .unwrap();
        let mut legacy: serde_json::Value = serde_json::from_slice(&raw).unwrap();
        assert!(
            legacy
                .as_object_mut()
                .unwrap()
                .remove("archived_at")
                .is_some()
        );
        db.db
            .execute(
                "UPDATE own_proposals SET facts=?1",
                [serde_json::to_vec(&legacy).unwrap()],
            )
            .unwrap();
        assert!(db.active_name("a", "SUPPORT", end - 1).unwrap() == Some(hash));
        assert!(db.active_name("b", "support", end - 1).unwrap().is_none());
        assert!(db.active_name("a", "SUPPORT", end).unwrap().is_none());
        drop(db);
        let db = dir.open();
        for now in [end + 1, end - 1] {
            assert!(db.active_name("a", "support", now).unwrap().is_none());
            assert!(db.begin_broadcast("a", hash, now).is_err());
            assert!(
                db.record_submission("a", hash, rpc_accepted(), now)
                    .is_err()
            );
            assert!(db.save_signed("a", &signed, now).is_err());
            assert!(db.recovery_hashes("a", now).unwrap() == [hash]);
            assert_eq!(db.terminal_rows("a", now).unwrap().len(), 1);
        }
        let history = get(&db, hash);
        assert!(!history.active());
        assert_eq!(history.expired, !published);
        assert_eq!(history.archived_at, published.then_some(end));
        assert_eq!(history.confirmed_at, published.then_some(640));
        assert_eq!(history.not_confirmed, !published);
        assert_eq!(history.fee_attempt_count, 1);
        assert_eq!(history.submission_attempt_count, 1);
        if published {
            db.record_terminal_payment("a", hash, Payment::InMempool, Some(0), end + 5, 5010)
                .unwrap();
            let updated = get(&dir.open(), hash);
            assert_eq!(updated.confirmed_at, Some(640));
            assert_eq!(updated.archived_at, Some(end));
            assert_eq!(updated.echo_peers, 2);
            assert_eq!(updated.payment_fact, Payment::InMempool);
            assert!(!updated.active());
        }
    }
}

#[tokio::test]
async fn a_damaged_active_flag_cannot_release_an_unexpired_name() {
    let dir = Sandbox::new();
    let db = dir.open();
    let s = signed().await;
    save(&db, &s);
    db.db
        .execute("UPDATE own_proposals SET active=0", [])
        .unwrap();
    assert!(matches!(
        db.active_name("a", "Support", s.end_epoch - 1),
        Err(StoreError::Invalid)
    ));
    assert!(db.terminal_rows("a", s.end_epoch - 1).is_err());
}

#[tokio::test]
async fn terminal_projection_obeys_deadline_and_rejects_mismatched_metadata() {
    let dir = Sandbox::new();
    let db = dir.open();
    let s = signed().await;
    let hash = save(&db, &s);
    assert!(db.recovery_hashes("a", s.end_epoch - 1).unwrap().is_empty());
    assert!(db.terminal_rows("a", s.end_epoch - 1).unwrap().is_empty());
    assert!(db.recovery_hashes("a", s.end_epoch).unwrap() == [hash]);
    let rows = db.terminal_rows("a", s.end_epoch).unwrap();
    assert!(rows.len() == 1 && !rows[0].failed && !rows[0].disputed);
    db.db
        .execute("UPDATE own_proposals SET fee_txid=zeroblob(32)", [])
        .unwrap();
    assert!(matches!(
        db.terminal_rows("a", s.end_epoch),
        Err(StoreError::Invalid)
    ));
    assert!(db.proposal("a", hash).is_err());
    db.db
        .execute("UPDATE own_proposals SET hash=x'00'", [])
        .unwrap();
    assert!(db.recovery_hashes("a", s.end_epoch).is_err());
}

#[test]
fn query_limits_cannot_wrap_to_an_unbounded_sqlite_query() {
    assert_eq!(query_limit(0), Ok(1));
    assert_eq!(query_limit(MAX_ROWS), Ok(4097));
    if let Ok(max) = usize::try_from(i64::MAX) {
        assert_eq!(query_limit(max - 1), Ok(i64::MAX));
        assert_eq!(query_limit(max), Err(StoreError::Capacity));
        assert_eq!(query_limit(usize::MAX), Err(StoreError::Capacity));
    }
}

#[test]
fn recovery_keys_are_ordered_and_never_silently_truncated() {
    let dir = Sandbox::new();
    let db = dir.open();
    let tx = db.write().unwrap();
    for i in (0..=MAX_ROWS).rev() {
        let mut id = [0; 32];
        id[24..].copy_from_slice(&u64::try_from(i).unwrap().to_be_bytes());
        tx.execute(
            "INSERT INTO own_proposals(wallet,hash,name,fee_txid,object_raw,fee_tx,plan,facts,created_at,end_epoch,active)
             VALUES ('a',?1,'history',?1,x'',x'',x'',x'',1,2,0)", [id],
        ).unwrap();
    }
    tx.commit().unwrap();
    assert!(matches!(
        db.recovery_hashes("a", 10),
        Err(StoreError::Capacity)
    ));
    db.db
        .execute("DELETE FROM own_proposals WHERE hash=zeroblob(32)", [])
        .unwrap();
    let ids = db.recovery_hashes("a", 10).unwrap();
    assert_eq!(ids.len(), MAX_ROWS);
    assert!(ids.windows(2).all(|pair| pair[0] < pair[1]));
    assert!(db.proposal("a", ids[0]).is_err());
}

#[tokio::test]
async fn interrupted_write_and_corrupted_fee_do_not_discard_a_draft_or_authorize_retry() {
    let dir = Sandbox::new();
    let db = dir.open();
    let s = signed().await;
    db.save_draft("a", &draft(s.draft.clone()), 600).unwrap();
    db.db.execute_batch(
        "CREATE TRIGGER refuse_delete BEFORE DELETE ON proposal_drafts BEGIN SELECT RAISE(ABORT,'test'); END;",
    ).unwrap();
    assert!(db.save_signed("a", &s, 601).is_err());
    assert!(db.own_proposals("a").unwrap().is_empty());
    assert!(db.draft("a").unwrap().is_some());
    db.db.execute_batch("DROP TRIGGER refuse_delete").unwrap();
    let hash = save(&db, &s);
    db.db
        .execute("UPDATE own_proposals SET fee_tx=x'00'", [])
        .unwrap();
    assert!(matches!(
        db.begin_broadcast("a", hash, 700),
        Err(StoreError::Invalid)
    ));
    assert!(matches!(
        db.held_inputs_all_wallets(),
        Err(StoreError::Invalid)
    ));
}

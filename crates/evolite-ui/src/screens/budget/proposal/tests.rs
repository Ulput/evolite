use super::*;
use evolite_api::{
    BudgetProposalFieldError, ProposalChange, ProposalCoin, ProposalOutpoint, proposal_ticket,
};

#[test]
fn an_explicit_new_proposal_cannot_replace_an_unsigned_draft_without_consent() {
    let mut state = ProposalState::default();
    let saved = BudgetProposalCreation {
        draft: Some(evolite_api::BudgetProposalDraftState {
            draft_id: "saved".into(),
            fields: plan().fields,
            updated_at: 20,
            preview_state: None,
        }),
        ..Default::default()
    };
    state.start_new(&saved, "old".into());
    assert!(
        matches!(&state.step, Step::Discard { draft_id, previous: Some(hash) } if draft_id == "saved" && hash == "old")
    );
    let done = Event::Done {
        what: DoneWhat::BudgetProposalDraft,
        ask: None,
        result: Ok(()),
    };
    state.on_event(&done);
    assert!(matches!(state.step, Step::Discard { .. }));
    state.pending = Some(Pending::Discard);
    state.on_event(&done);
    assert!(state.step == Step::Fresh && state.pending.is_none());
    let fresh = editor::Edit::fresh(&saved);
    assert!(fresh.fields.coin_selection == ProposalCoinSelection::Auto);
    assert_eq!(fresh.fields.payment_amount, 0);
    assert!(state.preview.is_none() && !state.flow.waiting());
}

fn plan() -> BudgetProposalPreview {
    let coin = ProposalCoin {
        outpoint: ProposalOutpoint {
            txid: "a".repeat(64),
            vout: 2,
        },
        address: "input".into(),
        confirmations: Some(12),
        amount: 130_000_000,
    };
    let fields = ProposalDraft {
        payment_amount: 1,
        payment_count: 12,
        first_superblock_height: 200,
        coin_selection: ProposalCoinSelection::Manual {
            outpoints: vec![coin.outpoint.clone()],
        },
        ..Default::default()
    };
    BudgetProposalPreview {
        fields,
        payment_amount: 1,
        total_amount: Some(12),
        collateral_fee: 100_000_000,
        network_fee: Some(1000),
        change: Some(ProposalChange {
            amount: 29_999_000,
            address: "change".into(),
        }),
        inputs: vec![coin],
        object_hash: Some("b".repeat(64)),
        object_time: Some(100),
        start_epoch: Some(200),
        end_epoch: Some(300),
        data_json: Some("{}".into()),
        data_hex: Some("7b7d".into()),
        ready: true,
        ticket: Some(proposal_ticket("review", 1000)),
        ..Default::default()
    }
}

#[test]
fn aggregate_is_checked_and_never_rounded() {
    let mut draft = plan().fields;
    assert_eq!(editor::total(&draft), Ok(12));
    draft.payment_count = 1;
    draft.payment_amount = 2_100_000_000_000_000;
    assert_eq!(editor::total(&draft), Ok(draft.payment_amount));
    draft.payment_count = 2;
    assert_eq!(
        editor::total(&draft),
        Err(BudgetProposalFieldError::TotalAmountTooLarge)
    );
    draft.payment_amount += 1;
    assert_eq!(
        editor::total(&draft),
        Err(BudgetProposalFieldError::PaymentAmountTooLarge)
    );
    draft.payment_amount = 0;
    assert_eq!(
        editor::total(&draft),
        Err(BudgetProposalFieldError::PaymentAmount)
    );
    draft.payment_amount = 1;
    for count in [0, 13, u32::MAX] {
        draft.payment_count = count;
        assert_eq!(
            editor::total(&draft),
            Err(BudgetProposalFieldError::PaymentCount)
        );
    }
}

#[test]
fn a_ready_flag_never_overrides_an_inconsistent_receipt() {
    let valid = plan();
    assert!(review::valid(&valid));
    let edits: &[fn(&mut BudgetProposalPreview)] = &[
        |p| p.ticket = None,
        |p| p.network_fee = None,
        |p| p.network_fee = Some(i64::MAX),
        |p| p.change = None,
        |p| p.collateral_fee -= 1,
        |p| p.inputs[0].outpoint.vout += 1,
        |p| p.inputs.push(p.inputs[0].clone()),
        |p| p.data_hex = Some("7b7c".into()),
        |p| p.data_hex = Some("7b7d0".into()),
        |p| p.data_hex = Some("7b7d00".into()),
        |p| p.data_hex = Some("7b".into()),
        |p| p.end_epoch = p.start_epoch,
        |p| p.total_amount = None,
        |p| p.payment_amount += 1,
        |p| p.field_errors.push(BudgetProposalFieldError::Json),
    ];
    for change in edits {
        let mut tampered = valid.clone();
        change(&mut tampered);
        assert!(!review::valid(&tampered));
    }
}

#[test]
fn selection_rejects_missing_or_duplicate_inputs_without_replacing_them() {
    let mut creation = BudgetProposalCreation {
        eligible_coins: plan().inputs,
        ..Default::default()
    };
    let id = creation.eligible_coins[0].outpoint.clone();
    let picked = std::slice::from_ref(&id);
    assert_eq!(editor::selected_total(picked, &creation), Some(130_000_000));
    assert_eq!(
        editor::selected_total(&[id.clone(), id.clone()], &creation),
        None
    );
    creation.eligible_coins[0].outpoint.vout += 1;
    assert_eq!(editor::selected_total(picked, &creation), None);
    creation.eligible_coins[0].outpoint.vout -= 1;
    creation
        .eligible_coins
        .push(creation.eligible_coins[0].clone());
    assert_eq!(editor::selected_total(picked, &creation), None);
    creation.eligible_coins.truncate(1);
    for amount in [0, -1, i64::MAX] {
        creation.eligible_coins[0].amount = amount;
        assert_eq!(editor::selected_total(picked, &creation), None);
    }
}

#[test]
fn signing_waits_for_the_matching_snapshot_and_forgets_a_revoked_review() {
    let receipt = plan();
    let mut creation = BudgetProposalCreation {
        eligible_coins: receipt.inputs.clone(),
        superblocks: vec![evolite_api::ProposalSuperblock {
            height: receipt.fields.first_superblock_height,
            eta: 200,
            voting_cutoff: 180,
        }],
        draft: Some(evolite_api::BudgetProposalDraftState {
            draft_id: "draft".into(),
            fields: receipt.fields.clone(),
            updated_at: 20,
            preview_state: None,
        }),
        ..Default::default()
    };
    for change in 0..5 {
        let mut state = ProposalState {
            step: Step::Form,
            pending: Some(Pending::Preview {
                ask: 9,
                draft: receipt.fields.clone(),
                purpose: Purpose::Review,
            }),
            ..Default::default()
        };
        state.edit.fields = receipt.fields.clone();
        creation.draft.as_mut().expect("draft").preview_state = None;
        state.receive_preview(9, &Ok(receipt.clone()));
        state.observe_draft(&creation, false);
        assert!(state.step == Step::Review);
        assert!(matches!(state.pending, Some(Pending::ReviewedSnapshot)));
        assert!(state.reviewed_draft.is_none());
        creation.draft.as_mut().expect("draft").preview_state = Some(receipt.clone());
        state.observe_draft(&creation, true);
        assert!(state.pending.is_none() && state.matching_draft(&creation).is_some());
        state.step = Step::Sign;
        state.flow.password.type_in("synthetic");
        assert!(state.flow.password.ready(true));
        let mut changed = creation.clone();
        let draft = changed.draft.as_mut().expect("draft");
        match change {
            0 => draft.preview_state = None,
            1 => draft.preview_state.as_mut().expect("preview").ticket = None,
            2 => {
                draft.preview_state.as_mut().expect("preview").ticket =
                    Some(proposal_ticket("replacement", 1000))
            }
            3 => draft.draft_id = "another".into(),
            _ => draft.preview_state.as_mut().expect("preview").network_fee = Some(999),
        }
        assert!(
            changed.eligible_coins == creation.eligible_coins
                && changed.superblocks == creation.superblocks
        );
        state.observe_draft(&changed, true);
        assert!(state.step == Step::Stale && !state.flow.password.ready(true));
        assert!(state.preview.as_ref().is_some_and(|p| p.ticket.is_none()));
        state.observe_draft(&creation, true);
        assert!(state.step == Step::Stale && state.reviewed_draft.is_none());
    }
}

#[test]
fn previews_require_the_current_request_and_unchanged_fields() {
    let receipt = plan();
    let mut state = ProposalState {
        step: Step::Form,
        pending: Some(Pending::Preview {
            ask: 9,
            draft: receipt.fields.clone(),
            purpose: Purpose::Review,
        }),
        ..Default::default()
    };
    state.edit.fields = receipt.fields.clone();
    state.receive_preview(8, &Ok(receipt.clone()));
    assert!(state.preview.is_none() && state.pending.is_some());
    let mut changed = receipt.clone();
    changed.fields.payment_count += 1;
    state.receive_preview(9, &Ok(changed));
    assert!(state.step == Step::Form && state.error == Some(BudgetProposalError::Changed));
    state.receive_preview(9, &Ok(receipt));
    assert!(state.preview.is_none());
}

#[test]
fn closing_waits_for_the_current_save_and_keeps_failed_edits_retryable() {
    let receipt = plan();
    for issue in [BudgetProposalError::InFlight, BudgetProposalError::Storage] {
        let mut state = edited_form();
        let (ask, _) = send_preview(&mut state, Purpose::Save);
        state.close_form();
        assert!(state.step == Step::Form && state.save_delay().is_none());
        state.receive_preview(ask + 1, &Ok(receipt.clone()));
        assert!(state.step == Step::Form && state.pending.is_some());
        state.receive_preview(ask, &Err(CoreError::BudgetProposal(issue.clone())));
        assert!(state.step == Step::Form && state.edit.fields == receipt.fields);
        assert!(state.error == Some(issue) && matches!(state.save, DraftSave::Failed));
        assert!(state.pending.is_none() && state.save_delay().is_none());
        state.close_form();
        assert_eq!(state.save_delay(), Some(std::time::Duration::ZERO));
        let (retry, submitted) = send_preview(&mut state, Purpose::Save);
        assert!(submitted == receipt.fields && retry != ask);
        state.receive_preview(ask, &Ok(receipt.clone()));
        assert!(state.step == Step::Form && state.pending.is_some());
        state.receive_preview(retry, &Ok(receipt.clone()));
        assert!(state.step == Step::Closed && state.pending.is_none());
    }
}

fn edited_form() -> ProposalState {
    let mut state = ProposalState {
        step: Step::Form,
        save: DraftSave::Edited(std::time::Instant::now()),
        ..Default::default()
    };
    state.edit.fields = plan().fields;
    state
}

fn send_preview(state: &mut ProposalState, purpose: Purpose) -> (u64, ProposalDraft) {
    let Command::BudgetProposalPreview { ask, draft } =
        state.preview_command(&BudgetProposalSubmitState::default(), purpose)
    else {
        panic!("expected preview");
    };
    (ask, draft)
}

#[test]
fn new_edits_revoke_exit_even_if_the_user_retypes_the_original_value() {
    let mut state = edited_form();
    state.close_form();
    let (ask, _) = send_preview(&mut state, Purpose::Save);
    state.edit.fields.payment_count -= 1;
    state.replace_draft(DraftSave::Edited(std::time::Instant::now()));
    state.edit.fields.payment_count += 1;
    state.replace_draft(DraftSave::Edited(std::time::Instant::now()));
    assert!(state.save_delay().is_none());
    state.receive_preview(ask, &Ok(plan()));
    assert!(state.step == Step::Form && state.save_delay().is_some());
    assert!(state.preview.is_none() && matches!(state.save, DraftSave::Edited(_)));
    state.close_form();
    let (retry, _) = send_preview(&mut state, Purpose::Save);
    let mut wrong = plan();
    wrong.fields.name = "different".into();
    state.receive_preview(retry, &Ok(wrong));
    assert!(state.step == Step::Form && state.edit.fields == plan().fields);
    assert!(state.error == Some(BudgetProposalError::Changed));
}

#[test]
fn cancelling_an_estimate_restores_original_coins_after_the_outstanding_write() {
    let mut state = edited_form();
    state.edit.fields.coin_selection = ProposalCoinSelection::Auto;
    state.open_coins();
    state.selection.push(plan().inputs[0].outpoint.clone());
    let (ask, estimate) = send_preview(&mut state, Purpose::Estimate);
    assert!(estimate == plan().fields);
    state.leave_coins();
    assert!(state.step == Step::Form && state.save_delay().is_none());
    state.close_form();
    state.receive_preview(ask, &Ok(plan()));
    assert!(state.preview.is_none() && state.step == Step::Form);
    assert_eq!(state.save_delay(), Some(std::time::Duration::ZERO));
    let (retry, restored) = send_preview(&mut state, Purpose::Save);
    assert!(restored.coin_selection == ProposalCoinSelection::Auto);
    let mut reply = plan();
    reply.fields = restored;
    state.receive_preview(retry, &Ok(reply));
    assert!(state.step == Step::Closed);
}

#[test]
fn sidebar_keeps_only_unsaved_fields_and_never_resumes_a_signature() {
    use super::super::BudgetState;
    use crate::screen_state::{ScreenState, Why};

    for why in [Why::Lock, Why::WalletSwitch, Why::IdentitySwitch] {
        let mut budget = BudgetState {
            proposal: edited_form(),
            ..Default::default()
        };
        let (ask, _) = send_preview(&mut budget.proposal, Purpose::Review);
        budget.leave_screen();
        assert!(budget.proposal.step == Step::Form && budget.proposal.transport.is_none());
        budget.proposal.receive_preview(ask, &Ok(plan()));
        assert!(budget.proposal.step == Step::Form && budget.proposal.preview.is_none());
        assert!(matches!(budget.proposal.save, DraftSave::Clean));
        budget.proposal.flow.password.type_in("synthetic");
        budget.proposal.step = Step::Sign;
        budget.leave_screen();
        assert!(budget.proposal.step == Step::Closed);
        assert!(!budget.proposal.flow.password.ready(true));
        budget.proposal = edited_form();
        let (ask, _) = send_preview(&mut budget.proposal, Purpose::Save);
        budget.leave_screen();
        budget.proposal.receive_preview(
            ask,
            &Err(CoreError::BudgetProposal(BudgetProposalError::Storage)),
        );
        budget.leave_screen();
        assert!(budget.proposal.step == Step::Form && budget.proposal.edit.fields == plan().fields);
        assert!(budget.proposal.error == Some(BudgetProposalError::Storage));
        budget.forget(why);
        assert!(budget.proposal.step == Step::Closed);
        assert!(budget.proposal.edit.fields == ProposalDraft::default());
        assert!(budget.proposal.error.is_none());
    }
}

#[test]
fn closing_or_editing_revokes_authority_from_late_replies() {
    let receipt = plan();
    let mut state = ProposalState {
        step: Step::Form,
        pending: Some(Pending::Preview {
            ask: 7,
            draft: receipt.fields.clone(),
            purpose: Purpose::Review,
        }),
        ..Default::default()
    };
    state.invalidate();
    state.receive_preview(7, &Ok(receipt));
    assert!(state.pending.is_none() && state.preview.is_none());
    state.open_mine();
    state.on_event(&Event::Done {
        what: DoneWhat::BudgetProposal,
        ask: Some(7),
        result: Ok(()),
    });
    assert!(state.step == Step::Mine);
}

#[test]
fn a_stale_review_can_display_costs_but_no_longer_authorizes_a_spend() {
    let mut state = ProposalState {
        step: Step::Sign,
        preview: Some(plan()),
        ..Default::default()
    };
    state.stale(BudgetProposalError::PlanExpired);
    let old = state.preview.as_ref().expect("review details retained");
    assert!(state.step == Step::Stale);
    assert_eq!(old.network_fee, Some(1000));
    assert!(old.ticket.is_none() && !review::valid(old));
    assert!(state.pending.is_none());
}

#[test]
fn retry_replies_must_match_both_the_hash_and_request_number() {
    let mut state = ProposalState {
        step: Step::Status("original".into()),
        pending: Some(Pending::Retry {
            ask: 17,
            hash: "original".into(),
        }),
        ..Default::default()
    };
    for (ask, hash) in [(16, "original"), (17, "other"), (17, "original")] {
        state.on_event(&Event::BudgetProposalRetried {
            ask,
            hash: hash.into(),
            result: Err(CoreError::BudgetProposal(BudgetProposalError::NotConfirmed)),
        });
        assert_eq!(state.pending.is_none(), ask == 17 && hash == "original");
    }
    assert!(state.error == Some(BudgetProposalError::NotConfirmed));
}

#[test]
fn a_retry_that_loses_its_anchor_reports_a_budget_read_failure() {
    let mut state = ProposalState {
        step: Step::Status("original".into()),
        pending: Some(Pending::Retry {
            ask: 17,
            hash: "original".into(),
        }),
        ..Default::default()
    };
    state.on_event(&Event::BudgetProposalRetried {
        ask: 17,
        hash: "original".into(),
        result: Err(CoreError::BudgetProposal(
            BudgetProposalError::ReadUnavailable,
        )),
    });
    let error = state.error.expect("the retry failure stays on screen");
    assert_eq!(error, BudgetProposalError::ReadUnavailable);
    assert_eq!(
        proposal_error(&error),
        crate::i18n::spoken("Could not read the Core budget")
    );
    assert_ne!(
        proposal_error(&error),
        crate::i18n::spoken("Wallet is not synced")
    );
}

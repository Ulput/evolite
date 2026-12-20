use super::*;
use evolite_api::ProposalOutpoint;

#[test]
fn stale_discard_reports_changed_instead_of_success() {
    use crate::governance::store::tests::Sandbox;
    let sandbox = Sandbox::new();
    let mut service =
        GovernanceService::open(sandbox.path(), dashcore::Network::Testnet, "sample").unwrap();
    assert_eq!(
        service.discard_proposal_draft("obsolete"),
        Err(failure(Error::Changed))
    );
}

#[test]
fn password_preflight_preserves_only_the_exact_review_and_fresh_anchor() {
    use crate::governance::store::tests::Sandbox;
    use dashcore::{Network, base58::Base58CkString};
    use evolite_api::{Password, ProposalRpcAuth};

    let sandbox = Sandbox::new();
    let mut service = GovernanceService::open(sandbox.path(), Network::Testnet, "sample").unwrap();
    service
        .set_submit_config(ProposalSubmitConfig {
            transport: Transport::Rpc,
            rpc_host: Some("127.0.0.1:19998".into()),
            auth: Some(ProposalRpcAuth::Basic {
                username: Password::new("mock-login".to_owned()),
                password: Password::new("mock-pass".to_owned()),
            }),
            remote_consent: None,
        })
        .unwrap();
    service.set_rpc_result(Ok(()));
    let time = now().unwrap();
    let anchor = Tip {
        hash: [71; 32],
        height: 4_201,
        time,
    };
    let mut address = [14; 21];
    address[0] = 140;
    let fields = ProposalDraft {
        name: "Library".into(),
        url: "https://example.invalid/library".into(),
        payment_address: Base58CkString::encode_unbounded(&address)
            .as_str()
            .to_owned(),
        payment_amount: evolite_gov::COIN as i64,
        payment_count: 2,
        first_superblock_height: 4_224,
        coin_selection: ProposalCoinSelection::Auto,
    };
    let draft = Draft {
        draft_id: "one".into(),
        fields: fields.clone(),
        updated_at: time,
    };
    service.store.save_draft("sample", &draft, time).unwrap();
    let object = form(&fields)
        .unwrap()
        .preview(Network::Testnet, anchor.height, time)
        .unwrap();
    let parsed = validate_proposal(&object.data, Network::Testnet, time, true, true).unwrap();
    let fee = proposal_fee::plan_fixture(object.hash());
    let ticket = proposal_ticket(&random_id().unwrap(), fee.network_fee().try_into().unwrap());
    service.submission.reviewed = Some(Review {
        fields: fields.clone(),
        ticket: ticket.clone(),
        fee,
        object,
        tip: anchor,
        transport: Transport::Rpc,
        start_epoch: parsed.start_epoch,
        end_epoch: parsed.end_epoch,
    });
    let current = BudgetProposalDraftState {
        draft_id: draft.draft_id.clone(),
        fields: fields.clone(),
        updated_at: time,
        preview_state: None,
    };
    service.snapshot.proposal_creation.draft = Some(current.clone());
    assert_eq!(
        service.discard_proposal_draft("obsolete"),
        Err(failure(Error::Changed))
    );
    assert!(service.snapshot.proposal_creation.draft.as_ref() == Some(&current));
    let saved = service.store.draft("sample").unwrap().unwrap();
    assert_eq!(saved.draft_id, draft.draft_id);
    assert!(saved.fields == fields);
    let plan = service.submission.reviewed.as_ref().unwrap();
    for _ in 0..2 {
        assert!(
            service
                .check_review(plan, &fields, &ticket, Some(anchor))
                .is_ok()
        );
    }
    let mut changed = fields.clone();
    changed.payment_amount += 1;
    assert!(
        service
            .check_review(plan, &changed, &ticket, Some(anchor))
            .is_err()
    );
    assert!(
        service
            .check_review(plan, &fields, "unknown", Some(anchor))
            .is_err()
    );
    assert!(service.check_review(plan, &fields, &ticket, None).is_err());
    let reorg = Tip {
        hash: [72; 32],
        ..anchor
    };
    assert!(
        service
            .check_review(plan, &fields, &ticket, Some(reorg))
            .is_err()
    );
    let later = Tip {
        height: anchor.height + 1,
        ..anchor
    };
    assert!(
        service
            .check_review(plan, &fields, &ticket, Some(later))
            .is_err()
    );
    service
        .store
        .discard_draft("sample", &draft.draft_id)
        .unwrap();
    assert!(
        service
            .check_review(plan, &fields, &ticket, Some(anchor))
            .is_err()
    );
    assert!(service.store.own_proposals("sample").unwrap().is_empty());
    service.invalidate_proposal_review();
    assert!(service.submission.reviewed.is_none());
}

#[test]
fn configuration_is_scoped_to_the_session_and_leaves_no_credentials_in_snapshots() {
    use crate::governance::store::tests::Sandbox;
    use evolite_api::{Password, ProposalRpcAuth};
    let sandbox = Sandbox::new();
    let mut service =
        GovernanceService::open(sandbox.path(), dashcore::Network::Testnet, "sample").unwrap();
    let endpoint = "https://node.example:19998";
    let config = |consent: &str| ProposalSubmitConfig {
        transport: Transport::Rpc,
        rpc_host: Some(endpoint.to_owned()),
        auth: Some(ProposalRpcAuth::Basic {
            username: Password::new("mock-login".to_owned()),
            password: Password::new("mock-pass".to_owned()),
        }),
        remote_consent: Some(consent.to_owned()),
    };
    assert!(matches!(
        service.set_submit_config(config("https://node.example:19999")),
        Err(CoreError::BudgetProposal(Error::RpcConsentRequired))
    ));
    let status = service.set_submit_config(config(endpoint)).unwrap();
    assert_eq!(status.rpc_host.as_deref(), Some(endpoint));
    assert_eq!(status.rpc_status, Some(RpcStatus::NotChecked));
    assert!(service.transport_ready(Transport::Rpc).is_err());
    let debug = format!("{status:?} {:?}", service.snapshot());
    for private in ["mock-login", "mock-pass", "node.example"] {
        assert!(!debug.contains(private));
    }
    drop(service);
    let reopened =
        GovernanceService::open(sandbox.path(), dashcore::Network::Testnet, "sample").unwrap();
    assert!(!reopened.snapshot().proposal_creation.submit.rpc_configured);
    assert!(reopened.submission.client.is_none());
}

#[test]
fn preview_totals_remain_reference_values_and_manual_choices_are_explicit() {
    let mut fields = ProposalDraft {
        payment_amount: MAX_MONEY as i64,
        payment_count: 1,
        coin_selection: ProposalCoinSelection::Manual {
            outpoints: vec![ProposalOutpoint {
                txid: "synthetic".into(),
                vout: 0,
            }],
        },
        ..ProposalDraft::default()
    };
    let fee = evolite_gov::COIN as i64;
    let base = preview_base(fields.clone(), fee, Transport::Auto);
    assert_eq!(base.total_amount, Some(fields.payment_amount));
    assert_eq!(base.collateral_fee, fee);
    assert!(base.ticket.is_none() && !base.ready);
    assert!(base.warnings.contains(&Warning::ManualSelection));
    assert!(base.warnings.contains(&Warning::Rpc));
    assert!(base.warnings.contains(&Warning::IrreversibleFee));
    assert!(base.warnings.contains(&Warning::PeerPrivacy));
    fields.payment_count = 2;
    let error = form(&fields).unwrap().total_amount().unwrap_err();
    assert_eq!(field_error(error, &fields), Field::TotalAmountTooLarge);
    assert!(
        preview_base(fields.clone(), fee, Transport::P2p)
            .total_amount
            .is_none()
    );
    fields.payment_amount += 1;
    let error = form(&fields)
        .and_then(|draft| draft.total_amount())
        .unwrap_err();
    assert_eq!(field_error(error, &fields), Field::PaymentAmountTooLarge);
    fields.payment_amount = -1;
    assert_eq!(
        form(&fields).and_then(|draft| draft.total_amount()),
        Err(Validation::PaymentAmount)
    );
}

#[test]
fn invalid_amounts_never_produce_a_signable_form_or_a_zero_total() {
    let max = i64::try_from(MAX_MONEY).unwrap();
    let fee = i64::try_from(evolite_gov::COIN).unwrap();
    for payment_amount in [i64::MIN, -1, 0, max + 1, i64::MAX] {
        let fields = ProposalDraft {
            payment_amount,
            payment_count: 1,
            ..ProposalDraft::default()
        };
        assert!(matches!(form(&fields), Err(Validation::PaymentAmount)));
        let preview = preview_base(fields, fee, Transport::Rpc);
        assert_eq!(preview.payment_amount, payment_amount);
        assert!(preview.total_amount.is_none());
        assert!(preview.ticket.is_none() && !preview.ready);
    }
}

#[test]
fn selection_failures_never_authorize_automatic_coin_substitution() {
    let selection = Selection::InsufficientSelectedFunds {
        need: 101,
        have: 100,
    };
    assert_eq!(
        selection_block(selection),
        Block::InsufficientSelectedFunds {
            need: 101,
            have: 100
        }
    );
    assert_eq!(
        selection_block(Selection::SelectedCoinUnavailable),
        Block::SelectedCoinUnavailable
    );
    assert_eq!(
        selection_block(Selection::InvalidCoinSelection),
        Block::InvalidCoinSelection
    );
    assert_eq!(selection_block(Selection::FeeTooHigh), Block::FeeTooHigh);
    let first = proposal_ticket(&random_id().unwrap(), 10);
    let second = proposal_ticket(&random_id().unwrap(), 10);
    assert!(first != second);
}

#[test]
fn invalid_fields_keep_the_selection_shortfall_without_a_review() {
    let fee = evolite_gov::COIN as i64;
    let fields = ProposalDraft {
        url: "https://example.invalid/library".into(),
        payment_amount: evolite_gov::COIN as i64,
        payment_count: 1,
        first_superblock_height: 4_224,
        coin_selection: ProposalCoinSelection::Manual {
            outpoints: vec![ProposalOutpoint {
                txid: "11".repeat(32),
                vout: 0,
            }],
        },
        ..ProposalDraft::default()
    };
    let mut preview = preview_base(fields.clone(), fee, Transport::P2p);
    assert!(
        preview_object(
            &mut preview,
            dashcore::Network::Testnet,
            4_201,
            now().unwrap()
        )
        .is_err()
    );
    assert_eq!(preview.field_errors, vec![Field::Name]);
    let need = fee + 452;
    let have = 42_000_000;
    assert!(
        apply_fee_preview(
            &mut preview,
            Err(FeeError::Selection(Selection::InsufficientSelectedFunds {
                need,
                have
            })),
        )
        .unwrap()
        .is_none()
    );
    assert_eq!(preview.field_errors, vec![Field::Name]);
    assert_eq!(
        preview.selection_error,
        Some(Selection::InsufficientSelectedFunds { need, have })
    );
    assert_eq!(
        preview.blocked,
        Some(Block::InsufficientSelectedFunds { need, have })
    );
    assert!(!preview.ready && preview.ticket.is_none());
    assert!(
        preview.object_hash.is_none()
            && preview.object_time.is_none()
            && preview.data_json.is_none()
            && preview.data_hex.is_none()
            && preview.start_epoch.is_none()
            && preview.end_epoch.is_none()
    );

    let mut preview = preview_base(fields, fee, Transport::P2p);
    preview_object(
        &mut preview,
        dashcore::Network::Testnet,
        4_201,
        now().unwrap(),
    )
    .unwrap_err();
    let plan = proposal_fee::plan_fixture([9; 32]);
    let plan_fee = plan.network_fee();
    let plan_inputs = plan.inputs();
    let plan_change = plan.change();
    let (_, applied_fee) = apply_fee_preview(&mut preview, Ok(plan))
        .unwrap()
        .expect("fee estimate");
    assert_eq!(applied_fee, i64::try_from(plan_fee).unwrap());
    assert_eq!(preview.network_fee, Some(applied_fee));
    assert_eq!(preview.inputs, plan_inputs);
    assert_eq!(preview.change, plan_change);
    assert_eq!(preview.field_errors, vec![Field::Name]);
    assert!(!preview.ready && preview.ticket.is_none());
    assert!(
        preview.object_hash.is_none() && preview.data_json.is_none() && preview.data_hex.is_none()
    );
}

#[test]
fn change_storage_errors_are_distinct_from_review_changes() {
    assert_eq!(fee_error(FeeError::Storage), failure(Error::Storage));
    assert_eq!(fee_error(FeeError::Changed), failure(Error::Changed));
}

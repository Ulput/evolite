use super::*;
use scenario::State::Budget;

#[path = "../../../../tests/reliability/state_model/demo.rs"]
mod state_model;

fn example(states: &'static [scenario::State]) -> (Mock, Sender<Event>, Receiver<Event>) {
    let (mut model, tx, rx) = mock();
    model.scenario = scenario::Scenario {
        state: states,
        ..Default::default()
    };
    model.snapshot = model.scenario.snapshot(0);
    (model, tx, rx)
}

fn current_draft(model: &Mock) -> BudgetProposalPreview {
    model
        .snapshot
        .core_budget
        .proposal_creation
        .draft
        .as_ref()
        .and_then(|d| d.preview_state.clone())
        .expect("reviewed example")
}

fn vote_request(model: &Mock, ask: u64) -> Command {
    let budget = &model.snapshot.core_budget;
    Command::BudgetVotePreview {
        ask,
        proposal: budget.proposals[0].hash.clone().into(),
        outcome: BudgetOutcome::Yes,
        nodes: budget
            .my_nodes
            .iter()
            .map(|n| n.pro_tx.clone().into())
            .collect(),
    }
}

#[test]
fn budget_vote_counts_weight_only_after_echo_and_rejects_replay() {
    let (mut model, tx, rx) = example(&[Budget("budget-vote")]);
    let before = model.snapshot.core_budget.proposals[0].tally;
    model.handle(vote_request(&model, 7), &tx);
    let Event::BudgetVotePreviewed {
        ask: 7,
        result: Ok(plan),
    } = rx.try_recv().unwrap()
    else {
        panic!("missing vote plan");
    };
    assert_eq!((plan.node_count, plan.total_weight), (2, 5));
    let cast = |id: &str, password: &str| Command::BudgetVote {
        ask: 8,
        plan: id.into(),
        password: Password::new(password.into()),
    };
    model.handle(cast(&plan.plan, WRONG_PASSWORD), &tx);
    assert!(matches!(
        rx.try_recv().unwrap(),
        Event::BudgetVoteResult {
            ask: 8,
            result: Err(CoreError::WrongPassword),
        }
    ));
    assert!(model.snapshot.core_budget.my_votes.is_empty());
    model.handle(cast(&plan.plan, "example"), &tx);
    assert!(matches!(
        rx.try_recv().unwrap(),
        Event::BudgetVoteResult {
            result: Err(CoreError::Budget(BudgetError::Changed)),
            ..
        }
    ));
    assert!(model.snapshot.core_budget.my_votes.is_empty());
    model.handle(vote_request(&model, 10), &tx);
    let Event::BudgetVotePreviewed {
        ask: 10,
        result: Ok(retry),
    } = rx.try_recv().unwrap()
    else {
        panic!("missing replacement vote plan");
    };
    assert_ne!(retry.plan, plan.plan);
    model.handle(cast(&retry.plan, "example"), &tx);
    let Event::BudgetVoteResult {
        ask: 8,
        result: Ok(sent),
    } = rx.try_recv().unwrap()
    else {
        panic!("missing vote result");
    };
    assert_eq!(sent.len(), 2);
    assert!(
        sent.iter()
            .all(|v| v.accepted_peers == 3 && v.confirmed_peers == 0)
    );
    assert_eq!(model.snapshot.core_budget.proposals[0].tally, before);
    model.handle(cast(&retry.plan, "example"), &tx);
    assert!(matches!(
        rx.try_recv().unwrap(),
        Event::BudgetVoteResult {
            result: Err(CoreError::Budget(BudgetError::Changed)),
            ..
        }
    ));
    model.refresh_budget(Some(&plan.proposal));
    model.refresh_budget(None);
    let budget = &model.snapshot.core_budget;
    assert_eq!(budget.proposals[0].tally.yes, before.yes + 5);
    assert!(budget.my_votes.iter().all(|vote| {
        vote.confirmed_peers == 2
            && sent
                .iter()
                .any(|receipt| receipt.vote_hash == vote.vote_hash)
    }));
    model.handle(vote_request(&model, 9), &tx);
    assert!(matches!(
        rx.try_recv().unwrap(),
        Event::BudgetVotePreviewed {
            ask: 9,
            result: Err(CoreError::Budget(BudgetError::UpdateTooSoon { .. })),
        }
    ));
}

#[test]
fn budget_vote_rechecks_closed_objects_and_fee_ids_before_the_password() {
    for by_fee in [false, true] {
        let (mut model, tx, rx) = example(&[Budget("budget-proposal-conflict")]);
        model.handle(vote_request(&model, 1), &tx);
        let Event::BudgetVotePreviewed {
            result: Ok(plan), ..
        } = rx.try_recv().unwrap()
        else {
            panic!("missing initial vote plan");
        };
        let view = &mut model.snapshot.core_budget;
        let target = &view.proposals[0];
        let closed = &mut view.proposal_creation.my_proposals[0];
        if by_fee {
            closed.fee_txid.clone_from(&target.collateral_txid);
        } else {
            closed.hash.clone_from(&target.hash);
        }
        let before = view.clone();
        model.handle(
            Command::BudgetVote {
                ask: 2,
                plan: plan.plan.into(),
                password: Password::new(WRONG_PASSWORD.into()),
            },
            &tx,
        );
        assert!(matches!(
            rx.try_recv().unwrap(),
            Event::BudgetVoteResult {
                ask: 2,
                result: Err(CoreError::BudgetProposal(
                    BudgetProposalError::ReconciliationConflict
                ))
            }
        ));
        model.handle(vote_request(&model, 3), &tx);
        assert!(matches!(
            rx.try_recv().unwrap(),
            Event::BudgetVotePreviewed {
                ask: 3,
                result: Err(CoreError::BudgetProposal(
                    BudgetProposalError::ReconciliationConflict
                ))
            }
        ));
        assert_eq!(model.snapshot.core_budget, before);
    }
}

#[test]
fn budget_vote_rejects_a_replaced_fee_even_if_the_object_hash_matches() {
    let (mut model, tx, rx) = example(&[Budget("budget-vote")]);
    model.handle(vote_request(&model, 1), &tx);
    let Event::BudgetVotePreviewed {
        result: Ok(plan), ..
    } = rx.try_recv().unwrap()
    else {
        panic!("missing initial vote plan");
    };
    model.snapshot.core_budget.proposals[0].collateral_txid = "00".repeat(32);
    model.handle(
        Command::BudgetVote {
            ask: 2,
            plan: plan.plan.into(),
            password: Password::new(WRONG_PASSWORD.into()),
        },
        &tx,
    );
    assert!(matches!(
        rx.try_recv().unwrap(),
        Event::BudgetVoteResult {
            ask: 2,
            result: Err(CoreError::Budget(BudgetError::Changed))
        }
    ));
    assert!(model.snapshot.core_budget.my_votes.is_empty());
}

#[test]
fn budget_vote_fails_closed_for_unverified_rows_duplicate_nodes_and_disconnected_peers() {
    let (mut model, tx, rx) = example(&[Budget("budget-unverified")]);
    model.handle(vote_request(&model, 1), &tx);
    assert!(matches!(
        rx.try_recv().unwrap(),
        Event::BudgetVotePreviewed {
            result: Err(CoreError::Budget(BudgetError::UnprovenCollateral)),
            ..
        }
    ));
    model.snapshot.core_budget.proposals.swap(0, 1);
    let mut invalid = vote_request(&model, 2);
    if let Command::BudgetVotePreview { nodes, .. } = &mut invalid {
        nodes[1] = nodes[0].clone();
    }
    model.handle(invalid, &tx);
    assert!(matches!(
        rx.try_recv().unwrap(),
        Event::BudgetVotePreviewed {
            result: Err(CoreError::Budget(BudgetError::InvalidSelection)),
            ..
        }
    ));
    model.snapshot.core_budget.peers.echo_ready = Some(1);
    model.handle(vote_request(&model, 3), &tx);
    assert!(matches!(
        rx.try_recv().unwrap(),
        Event::BudgetVotePreviewed {
            result: Err(CoreError::Budget(BudgetError::NoPeers)),
            ..
        }
    ));
    assert!(model.snapshot.core_budget.my_votes.is_empty());
}

#[test]
fn budget_vote_change_preserves_the_previous_tally_until_confirmed() {
    let (mut model, _, _) = example(&[Budget("budget-changed")]);
    let before = model.snapshot.core_budget.proposals[0].tally;
    let summary = model.snapshot.core_budget.proposals[0].my_vote.unwrap();
    assert_eq!(summary.outcome, Some(BudgetOutcome::No));
    assert_eq!(summary.pending, Some(BudgetOutcome::Yes));
    model.refresh_budget(None);
    let after = model.snapshot.core_budget.proposals[0].tally;
    assert_eq!(after.yes, before.yes + 5);
    assert_eq!(after.no, before.no - 5);
    assert_eq!(after.absolute_yes, before.absolute_yes + 10);
}

#[test]
fn proposal_reviews_bind_manual_inputs_without_silent_top_up_or_excess_money() {
    let (mut model, tx, rx) = example(&[Budget("budget-proposal-form")]);
    let coins = model
        .snapshot
        .core_budget
        .proposal_creation
        .eligible_coins
        .clone();
    let mut draft = current_draft(&model).fields;
    for (ask, indices) in [(1, vec![0]), (2, vec![2, 2]), (3, vec![2])] {
        draft.coin_selection = ProposalCoinSelection::Manual {
            outpoints: indices
                .into_iter()
                .map(|i: usize| coins[i].outpoint.clone())
                .collect(),
        };
        model.handle(
            Command::BudgetProposalPreview {
                ask,
                draft: draft.clone(),
            },
            &tx,
        );
        let Event::BudgetProposalPreviewed {
            ask: reply,
            result: Ok(review),
        } = rx.try_recv().unwrap()
        else {
            panic!("missing proposal review");
        };
        assert_eq!(reply, ask);
        assert_eq!(review.ready, ask == 3);
        assert_eq!(review.ticket.is_some(), ask == 3);
        match ask {
            1 => assert!(matches!(
                review.selection_error,
                Some(BudgetProposalSelectionError::InsufficientSelectedFunds { .. })
            )),
            2 => assert_eq!(
                review.selection_error,
                Some(BudgetProposalSelectionError::InvalidCoinSelection)
            ),
            _ => assert_eq!(review.inputs, vec![coins[2].clone()]),
        }
    }
    draft.payment_amount = evolite_gov::MAX_MONEY as Duffs;
    draft.payment_count = 2;
    model.handle(Command::BudgetProposalPreview { ask: 4, draft }, &tx);
    let review = current_draft(&model);
    assert_eq!(
        review.field_errors,
        vec![BudgetProposalFieldError::TotalAmountTooLarge]
    );
    assert!(review.total_amount.is_none() && review.ticket.is_none());
}

#[test]
fn form_errors_keep_the_selection_shortfall_without_a_ready_plan() {
    let (mut model, tx, rx) = example(&[Budget("budget-proposal-form")]);
    let coins = model
        .snapshot
        .core_budget
        .proposal_creation
        .eligible_coins
        .clone();
    let mut draft = current_draft(&model).fields;
    draft.name.clear();
    let need = evolite_gov::COIN as Duffs + 452;
    draft.coin_selection = ProposalCoinSelection::Manual {
        outpoints: vec![coins[0].outpoint.clone()],
    };
    model.handle(
        Command::BudgetProposalPreview {
            ask: 5,
            draft: draft.clone(),
        },
        &tx,
    );
    let Event::BudgetProposalPreviewed {
        ask: 5,
        result: Ok(review),
    } = rx.try_recv().unwrap()
    else {
        panic!("missing proposal preview");
    };
    assert_eq!(review.field_errors, vec![BudgetProposalFieldError::Name]);
    assert_eq!(
        review.selection_error,
        Some(BudgetProposalSelectionError::InsufficientSelectedFunds {
            need,
            have: 42_000_000,
        })
    );
    assert_eq!(
        review.blocked,
        Some(BudgetProposalBlock::InsufficientSelectedFunds {
            need,
            have: 42_000_000,
        })
    );
    assert!(!review.ready && review.ticket.is_none());
    assert!(
        review.object_hash.is_none()
            && review.object_time.is_none()
            && review.data_json.is_none()
            && review.data_hex.is_none()
            && review.start_epoch.is_none()
            && review.end_epoch.is_none()
    );
    assert!(
        model
            .snapshot
            .core_budget
            .proposal_creation
            .my_proposals
            .is_empty()
    );

    draft.coin_selection = ProposalCoinSelection::Manual {
        outpoints: vec![coins[2].outpoint.clone()],
    };
    model.handle(Command::BudgetProposalPreview { ask: 6, draft }, &tx);
    let Event::BudgetProposalPreviewed {
        ask: 6,
        result: Ok(review),
    } = rx.try_recv().unwrap()
    else {
        panic!("missing proposal preview");
    };
    assert_eq!(review.field_errors, vec![BudgetProposalFieldError::Name]);
    assert!(review.selection_error.is_none());
    assert_eq!(review.network_fee, Some(452));
    assert_eq!(review.inputs, vec![coins[2].clone()]);
    assert!(!review.ready && review.ticket.is_none());
    assert!(
        review.object_hash.is_none() && review.data_json.is_none() && review.data_hex.is_none()
    );
}

#[test]
fn proposal_requires_a_fresh_plan_and_password_before_a_single_fee() {
    let (mut model, tx, rx) = example(&[Budget("budget-proposal-review")]);
    let initial = current_draft(&model);
    let spend = |draft: ProposalDraft, password: &str| Command::Spend {
        op: Spend::CreateBudgetProposal {
            draft,
            ticket: initial.ticket.clone().unwrap().into(),
        },
        password: Some(Password::new(password.into())),
        ask: 42,
        large_confirmed: false,
    };
    let mut changed = initial.fields.clone();
    changed.payment_count += 1;
    model.handle(spend(changed, "example"), &tx);
    assert!(matches!(
        rx.try_recv().unwrap(),
        Event::Done {
            what: DoneWhat::BudgetProposal,
            ask: Some(42),
            result: Err(CoreError::BudgetProposal(BudgetProposalError::Changed))
        }
    ));
    model.handle(spend(initial.fields.clone(), WRONG_PASSWORD), &tx);
    assert!(matches!(
        rx.try_recv().unwrap(),
        Event::Done {
            result: Err(CoreError::WrongPassword),
            ..
        }
    ));
    assert!(
        model
            .snapshot
            .core_budget
            .proposal_creation
            .my_proposals
            .is_empty()
    );
    assert_eq!(current_draft(&model), initial);
    model.handle(spend(initial.fields.clone(), "example"), &tx);
    assert!(matches!(
        rx.try_recv().unwrap(),
        Event::Done {
            what: DoneWhat::BudgetProposal,
            ask: Some(42),
            result: Ok(())
        }
    ));
    model.handle(spend(initial.fields.clone(), "example"), &tx);
    assert!(matches!(
        rx.try_recv().unwrap(),
        Event::Done { result: Err(_), .. }
    ));
    let creation = &model.snapshot.core_budget.proposal_creation;
    assert_eq!(creation.my_proposals.len(), 1);
    assert!(creation.draft.is_none());
}

#[test]
fn proposal_confirmation_boundary_precedes_independent_publication() {
    let (mut model, _, _) = example(&[Budget("budget-proposal-status")]);
    let original = model.snapshot.core_budget.proposals.len();
    for depth in 0..=6 {
        let own = &model.snapshot.core_budget.proposal_creation.my_proposals[0];
        assert_eq!(own.fee_confirmations, Some(depth));
        assert_eq!(own.accepted_peers, 0);
        assert!(!own.in_budget_list);
        if depth == 6 {
            assert_eq!(own.state, BudgetProposalState::ReadyToSubmit);
            assert_eq!(own.payment_fact, BudgetProposalPaymentFact::Paid);
        }
        model.refresh_budget(None);
    }
    let own = &model.snapshot.core_budget.proposal_creation.my_proposals[0];
    assert!(matches!(
        own.state,
        BudgetProposalState::Announced {
            accepted_peers: 3,
            echo_peers: 0
        }
    ));
    assert_eq!(model.snapshot.core_budget.proposals.len(), original);
    model.refresh_budget(None);
    model.refresh_budget(None);
    let own = &model.snapshot.core_budget.proposal_creation.my_proposals[0];
    assert_eq!(own.state, BudgetProposalState::Public);
    assert_eq!(own.echo_peers, 2);
    assert_eq!(model.snapshot.core_budget.proposals.len(), original + 1);
    assert!(
        model
            .snapshot
            .core_budget
            .proposals
            .iter()
            .any(|p| p.hash == own.hash)
    );
}

#[test]
fn proposal_retry_reuses_the_unknown_fee_and_rejects_a_second_attempt() {
    let (mut model, tx, rx) = example(&[Budget("budget-proposal-unconfirmed")]);
    let before = model.snapshot.core_budget.proposal_creation.my_proposals[0].clone();
    assert_eq!(before.fee_confirmations, None);
    assert_eq!(
        before.payment_fact,
        BudgetProposalPaymentFact::OutcomeUnknown
    );
    let retry = || Command::BudgetProposalRetry {
        ask: 71,
        hash: before.hash.clone().into(),
    };
    model.handle(retry(), &tx);
    assert!(matches!(
        rx.try_recv().unwrap(),
        Event::BudgetProposalRetried {
            ask: 71,
            result: Ok(BudgetProposalState::FeeConfirming {
                confirmations: Some(0)
            }),
            ..
        }
    ));
    model.handle(retry(), &tx);
    assert!(matches!(
        rx.try_recv().unwrap(),
        Event::BudgetProposalRetried { result: Err(_), .. }
    ));
    let own = &model.snapshot.core_budget.proposal_creation.my_proposals;
    assert_eq!(own.len(), 1);
    assert_eq!(own[0].fee_txid, before.fee_txid);
    assert_eq!(own[0].fee_attempt_count, 2);
}

#[test]
fn read_only_budget_still_supports_creation_and_lock_clears_private_state() {
    let (mut model, tx, _) = example(&[Budget("budget-readonly")]);
    assert!(model.snapshot.core_budget.my_nodes.is_empty());
    assert!(model.snapshot.core_budget.proposal_creation.enabled);
    model.handle(Command::Lock, &tx);
    assert_eq!(model.snapshot.core_budget, CoreBudget::default());
}

#[test]
fn proposal_read_only_rpc_example_cannot_enable_submission_or_make_a_ticket() {
    let (mut model, tx, rx) = example(&[Budget("budget-proposal-rpc-readonly")]);
    let initial = model.snapshot.core_budget.proposal_creation.clone();
    assert_eq!(initial.submit.transport, ProposalSubmitTransport::Rpc);
    assert!(!initial.submit.rpc_configured);
    let review = current_draft(&model);
    assert!(!review.ready && review.ticket.is_none());
    assert_eq!(review.blocked, Some(BudgetProposalBlock::RpcNotConfigured));
    model.handle(Command::BudgetProposalCheckRpc { ask: 1 }, &tx);
    assert!(matches!(
        rx.try_recv().unwrap(),
        Event::BudgetProposalRpcChecked {
            ask: 1,
            result: Err(CoreError::BudgetProposal(
                BudgetProposalError::RpcNotConfigured
            ))
        }
    ));
    let host = "https://demo.invalid:19998";
    model.handle(
        Command::BudgetProposalSetSubmitConfig {
            ask: 2,
            config: ProposalSubmitConfig {
                transport: ProposalSubmitTransport::Rpc,
                rpc_host: Some(host.into()),
                auth: Some(ProposalRpcAuth::Basic {
                    username: Password::new("example".into()),
                    password: Password::new("example".into()),
                }),
                remote_consent: Some(host.into()),
            },
        },
        &tx,
    );
    assert!(matches!(
        rx.try_recv().unwrap(),
        Event::BudgetProposalConfigSaved {
            ask: 2,
            result: Err(CoreError::BudgetProposal(
                BudgetProposalError::RpcNotConfigured
            ))
        }
    ));
    assert_eq!(model.snapshot.core_budget.proposal_creation, initial);
}

#[test]
fn proposal_rpc_demo_never_contacts_an_endpoint_or_counts_it_as_an_echo() {
    let (mut model, tx, rx) = example(&[Budget("budget-proposal-form")]);
    let draft = current_draft(&model).fields;
    let configure = |host: &str, consent: bool| Command::BudgetProposalSetSubmitConfig {
        ask: 1,
        config: ProposalSubmitConfig {
            transport: ProposalSubmitTransport::Rpc,
            rpc_host: Some(host.into()),
            auth: Some(ProposalRpcAuth::Basic {
                username: Password::new("example".into()),
                password: Password::new("test-only-marker".into()),
            }),
            remote_consent: consent.then(|| host.to_owned()),
        },
    };
    for (endpoint, consent) in [
        ("http://demo.invalid:19998", true),
        ("https://demo.invalid:19998", false),
        ("https://userinfo@demo.invalid:19998", true),
    ] {
        model.handle(configure(endpoint, consent), &tx);
        assert!(matches!(
            rx.try_recv().unwrap(),
            Event::BudgetProposalConfigSaved { result: Err(_), .. }
        ));
    }
    model.handle(configure("https://demo.invalid:19998", true), &tx);
    assert_eq!(
        model
            .snapshot
            .core_budget
            .proposal_creation
            .submit
            .rpc_host
            .as_deref(),
        Some("https://demo.invalid:19998")
    );
    assert!(matches!(
        rx.try_recv().unwrap(),
        Event::BudgetProposalConfigSaved {
            ask: 1,
            result: Ok(_)
        }
    ));
    model.handle(
        Command::BudgetProposalPreview {
            ask: 2,
            draft: draft.clone(),
        },
        &tx,
    );
    assert!(matches!(
        rx.try_recv().unwrap(),
        Event::BudgetProposalPreviewed { ask: 2, .. }
    ));
    assert_eq!(
        current_draft(&model).blocked,
        Some(BudgetProposalBlock::RpcNotConfigured)
    );
    model.handle(Command::BudgetProposalCheckRpc { ask: 3 }, &tx);
    assert!(matches!(
        rx.try_recv().unwrap(),
        Event::BudgetProposalRpcChecked {
            ask: 3,
            result: Ok(BudgetProposalSubmitState {
                rpc_status: Some(ProposalRpcStatus::Ok),
                ..
            })
        }
    ));
    model.handle(
        Command::BudgetProposalPreview {
            ask: 4,
            draft: draft.clone(),
        },
        &tx,
    );
    assert!(matches!(
        rx.try_recv().unwrap(),
        Event::BudgetProposalPreviewed { ask: 4, .. }
    ));
    let ticket = current_draft(&model).ticket.unwrap().into();
    model.handle(
        Command::Spend {
            op: Spend::CreateBudgetProposal { draft, ticket },
            password: Some(Password::new("example".into())),
            ask: 5,
            large_confirmed: false,
        },
        &tx,
    );
    assert!(matches!(
        rx.try_recv().unwrap(),
        Event::Done {
            ask: Some(5),
            result: Ok(()),
            ..
        }
    ));
    for _ in 0..7 {
        model.refresh_budget(None);
    }
    let own = &model.snapshot.core_budget.proposal_creation.my_proposals[0];
    assert!(own.rpc_submitted_at.is_some());
    assert!(matches!(
        own.state,
        BudgetProposalState::Announced {
            accepted_peers: 0,
            echo_peers: 0
        }
    ));
    assert!(!own.in_budget_list);
}

#[test]
fn proposal_rpc_consent_is_bound_to_the_endpoint_and_cookies_stay_local() {
    let (mut model, tx, rx) = example(&[Budget("budget-proposal-form")]);
    let remote = "https://demo.invalid:19998";
    for (endpoint, consent, cookie) in [
        (
            "http://localhost:19998",
            Some("http://localhost:19998"),
            false,
        ),
        (
            "http://demo.invalid:19998",
            Some("http://demo.invalid:19998"),
            false,
        ),
        (remote, Some("https://demo.invalid:19999"), false),
        (remote, Some("https://other.invalid:19998"), false),
        (remote, None, false),
        (remote, Some(remote), true),
    ] {
        let auth = if cookie {
            ProposalRpcAuth::Cookie {
                path: Password::new("example".into()),
            }
        } else {
            ProposalRpcAuth::Basic {
                username: Password::new("example".into()),
                password: Password::new("example".into()),
            }
        };
        model.handle(
            Command::BudgetProposalSetSubmitConfig {
                ask: 9,
                config: ProposalSubmitConfig {
                    transport: ProposalSubmitTransport::Auto,
                    rpc_host: Some(endpoint.to_owned()),
                    auth: Some(auth),
                    remote_consent: consent.map(str::to_owned),
                },
            },
            &tx,
        );
        assert!(matches!(
            rx.try_recv().unwrap(),
            Event::BudgetProposalConfigSaved {
                ask: 9,
                result: Err(CoreError::BudgetProposal(
                    BudgetProposalError::RpcConsentRequired
                ))
            }
        ));
        assert_eq!(
            model.snapshot.core_budget.proposal_creation.submit,
            BudgetProposalSubmitState::default()
        );
    }
}

#[test]
fn proposal_public_name_stays_reserved_until_expiry() {
    let (mut model, tx, _) = example(&[Budget("budget-proposal-status")]);
    for _ in 0..8 {
        model.refresh_budget(None);
    }
    let own = &model.snapshot.core_budget.proposal_creation.my_proposals[0];
    let draft = ProposalDraft {
        name: own.name.to_ascii_uppercase(),
        url: "https://example.org/another".into(),
        payment_address: model.snapshot.core_budget.proposals[0]
            .payment_address
            .clone(),
        payment_amount: own.payment_amount,
        payment_count: own.payment_count,
        first_superblock_height: own.first_superblock_height,
        ..Default::default()
    };
    let now = model.snapshot.core_budget.last_synced_at.unwrap();
    for state in [
        BudgetProposalState::Public,
        BudgetProposalState::NotConfirmed,
    ] {
        for remaining in [1, 0, -1] {
            let original = &mut model.snapshot.core_budget.proposal_creation.my_proposals[0];
            original.state = state;
            original.end_epoch = now + remaining;
            let before = original.clone();
            model.handle(
                Command::BudgetProposalPreview {
                    ask: 8,
                    draft: draft.clone(),
                },
                &tx,
            );
            let preview = current_draft(&model);
            assert_eq!(
                model.snapshot.core_budget.proposal_creation.my_proposals[0],
                before
            );
            if remaining > 0 {
                assert!(!preview.ready && preview.ticket.is_none());
                assert!(matches!(
                    preview.blocked,
                    Some(BudgetProposalBlock::SameNameInProgress { .. })
                ));
            } else {
                assert!(preview.ready && preview.ticket.is_some());
                assert!(
                    preview
                        .warnings
                        .contains(&BudgetProposalWarning::HistoricalName)
                );
                assert!(
                    preview
                        .warnings
                        .contains(&BudgetProposalWarning::IrreversibleFee)
                );
                assert_ne!(preview.object_hash.as_ref(), Some(&before.hash));
            }
        }
    }
}

#[test]
fn budget_partial_receipt_keeps_the_regular_vote_and_waits_for_the_evonode() {
    let (model, _, _) = example(&[Budget("budget-partial")]);
    let budget = &model.snapshot.core_budget;
    assert_eq!(budget.my_nodes.len(), 2);
    assert_eq!(budget.my_nodes[0].weight, Some(1));
    assert!(matches!(
        budget.my_nodes[0].can_vote,
        VotingKeySource::FromPhrase { .. }
    ));
    assert_eq!(budget.my_nodes[1].weight, Some(4));
    assert_eq!(budget.my_nodes[1].can_vote, VotingKeySource::Typed);
    let summary = budget.proposals[0].my_vote.unwrap();
    assert_eq!(summary.confirmed_weight, 1);
    assert_eq!(summary.pending_weight, 4);
}

#[test]
fn proposal_reconciliation_is_read_only_even_with_sufficient_confirmations() {
    let (mut model, tx, rx) = example(&[Budget("budget-proposal-conflict")]);
    let original = model.snapshot.core_budget.clone();
    let own = &original.proposal_creation.my_proposals[0];
    let history = own.historical_failure.expect("terminal history");
    let conflict = own.reconciliation_conflict.expect("later fee evidence");
    assert_eq!(
        own.state,
        BudgetProposalState::FeeFailed {
            reason: BudgetProposalFailureReason::Conflicted
        }
    );
    assert_eq!(history.reason, BudgetProposalFailureReason::Conflicted);
    assert!(history.failed_block_height.is_some());
    assert_eq!(conflict.historical, history);
    assert!(history.failed_at < conflict.detected_at);
    assert_eq!(conflict.current_payment_fact, own.payment_fact);
    assert_eq!(own.payment_fact, BudgetProposalPaymentFact::Paid);
    assert_eq!(own.fee_confirmations, Some(6));
    assert!(!own.can_retry && !own.in_budget_list);
    assert_eq!(
        own.last_error,
        Some(BudgetProposalError::ReconciliationConflict)
    );
    for _ in 0..3 {
        model.refresh_budget(Some(&own.hash));
        model.refresh_budget(None);
        assert!(!model.tick_budget());
        model.handle(
            Command::BudgetProposalRetry {
                ask: 9,
                hash: own.hash.clone().into(),
            },
            &tx,
        );
        assert!(matches!(
            rx.try_recv().unwrap(),
            Event::BudgetProposalRetried {
                ask: 9,
                result: Err(CoreError::BudgetProposal(
                    BudgetProposalError::ReconciliationConflict
                )),
                ..
            }
        ));
        assert_eq!(model.snapshot.core_budget, original);
    }
    let (review, _, _) = example(&[Budget("budget-proposal-review")]);
    let draft = current_draft(&review).fields;
    model.handle(
        Command::BudgetProposalPreview {
            ask: 10,
            draft: draft.clone(),
        },
        &tx,
    );
    let Event::BudgetProposalPreviewed {
        result: Ok(plan), ..
    } = rx.try_recv().unwrap()
    else {
        panic!("missing blocked preview");
    };
    assert_eq!(plan.object_hash.as_ref(), Some(&own.hash));
    assert_eq!(
        plan.blocked,
        Some(BudgetProposalBlock::ReconciliationConflict)
    );
    assert!(!plan.ready && plan.ticket.is_none());
    model.handle(
        Command::Spend {
            op: Spend::CreateBudgetProposal {
                draft,
                ticket: "stale".into(),
            },
            password: Some(Password::new(WRONG_PASSWORD.into())),
            ask: 11,
            large_confirmed: false,
        },
        &tx,
    );
    assert!(matches!(
        rx.try_recv().unwrap(),
        Event::Done {
            ask: Some(11),
            result: Err(CoreError::BudgetProposal(
                BudgetProposalError::ReconciliationConflict
            )),
            ..
        }
    ));
    assert_eq!(
        model.snapshot.core_budget.proposal_creation.my_proposals,
        original.proposal_creation.my_proposals
    );
}

#[test]
fn proposal_new_draft_after_failure_never_reuses_previous_object_or_fee() {
    let (mut model, tx, rx) = example(&[Budget("budget-proposal-conflict")]);
    let previous = model.snapshot.core_budget.proposal_creation.my_proposals[0].clone();
    let (review, _, _) = example(&[Budget("budget-proposal-review")]);
    let mut draft = current_draft(&review).fields;
    draft.payment_count += 1;
    assert_eq!(draft.name, previous.name);
    model.handle(
        Command::BudgetProposalPreview {
            ask: 12,
            draft: draft.clone(),
        },
        &tx,
    );
    let Event::BudgetProposalPreviewed {
        result: Ok(plan), ..
    } = rx.try_recv().unwrap()
    else {
        panic!("missing new proposal review");
    };
    assert!(plan.ready);
    assert!(
        plan.warnings
            .contains(&BudgetProposalWarning::HistoricalName)
    );
    assert_ne!(plan.object_hash.as_ref(), Some(&previous.hash));
    model.handle(
        Command::Spend {
            op: Spend::CreateBudgetProposal {
                draft,
                ticket: plan.ticket.unwrap().into(),
            },
            password: Some(Password::new("example".into())),
            ask: 13,
            large_confirmed: false,
        },
        &tx,
    );
    assert!(matches!(
        rx.try_recv().unwrap(),
        Event::Done {
            ask: Some(13),
            result: Ok(()),
            ..
        }
    ));
    let rows = &model.snapshot.core_budget.proposal_creation.my_proposals;
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[1], previous);
    assert_ne!(rows[0].hash, previous.hash);
    assert_ne!(rows[0].fee_txid, previous.fee_txid);
    assert!(rows[0].historical_failure.is_none() && rows[0].reconciliation_conflict.is_none());
}

use crate::*;

#[test]
fn governance_views_start_closed_and_unknown_payments_remain_distinct() {
    let budget = CoreBudget::default();
    assert_eq!(budget.status, CoreBudgetStatus::Disabled);
    assert!(!budget.proposal_creation.enabled);
    assert_eq!(
        budget.proposal_creation.submit.transport,
        ProposalSubmitTransport::P2p
    );
    assert_ne!(
        BudgetProposalState::FeeConfirming {
            confirmations: None
        },
        BudgetProposalState::FeeConfirming {
            confirmations: Some(0)
        },
    );
    assert_ne!(
        BudgetProposalPaymentFact::OutcomeUnknown,
        BudgetProposalPaymentFact::InMempool
    );
}

#[test]
fn proposal_spends_require_password_and_keep_the_correlation_on_refusal() {
    let op = Spend::CreateBudgetProposal {
        draft: ProposalDraft::default(),
        ticket: proposal_ticket("review", 452).into(),
    };
    assert!(op.asks_password_always());
    assert!(!op.takes_identity());
    assert!(op.enabled_on(Network::Testnet));
    assert!(!op.enabled_on(Network::Mainnet));
    assert_eq!(op.what(), DoneWhat::BudgetProposal);
    assert!(matches!(
        op.refused(CoreError::WrongPassword).answering(73),
        Event::Done {
            what: DoneWhat::BudgetProposal,
            ask: Some(73),
            result: Err(CoreError::WrongPassword),
        }
    ));
}

#[test]
fn debug_output_hides_node_identifiers_drafts_tickets_and_credentials() {
    const MARKER: &str = "private-test-marker";
    let draft = ProposalDraft {
        payment_address: MARKER.into(),
        name: MARKER.into(),
        ..Default::default()
    };
    let commands = [
        Command::BudgetVotePreview {
            ask: 1,
            proposal: MARKER.into(),
            outcome: BudgetOutcome::No,
            nodes: vec![MARKER.into()],
        },
        Command::BudgetVote {
            ask: 2,
            plan: MARKER.into(),
            password: Password::new(MARKER.into()),
        },
        Command::BudgetProposalSetSubmitConfig {
            ask: 3,
            config: ProposalSubmitConfig {
                transport: ProposalSubmitTransport::Rpc,
                rpc_host: Some(MARKER.into()),
                auth: Some(ProposalRpcAuth::Basic {
                    username: Password::new(MARKER.into()),
                    password: Password::new(MARKER.into()),
                }),
                remote_consent: None,
            },
        },
        Command::BudgetProposalPreview {
            ask: 4,
            draft: draft.clone(),
        },
    ];
    for command in commands {
        assert!(!format!("{command:?}").contains(MARKER));
    }
    let op = Spend::CreateBudgetProposal {
        draft,
        ticket: MARKER.into(),
    };
    assert!(!format!("{op:?}").contains(MARKER));
    let event = Event::BudgetProposalRetried {
        ask: 5,
        hash: MARKER.into(),
        result: Err(CoreError::BudgetProposal(
            BudgetProposalError::SameNameInProgress {
                hash: MARKER.into(),
            },
        )),
    };
    assert!(!format!("{event:?}").contains(MARKER));
}

#[test]
fn eligibility_requires_an_active_proven_node_and_a_known_vote_weight() {
    let mut node = BudgetVotingNode {
        pro_tx: String::new(),
        weight: Some(4),
        active: true,
        can_vote: VotingKeySource::Typed,
        outpoint_proven: true,
        last_vote_time: None,
        next_change_at: None,
        already_voted: None,
    };
    assert!(node.eligible());
    for weight in [None, Some(0), Some(2), Some(u32::MAX)] {
        node.weight = weight;
        assert!(!node.eligible());
    }
    node.weight = Some(1);
    node.active = false;
    assert!(!node.eligible());
    node.active = true;
    node.can_vote = VotingKeySource::No;
    assert!(!node.eligible());
    node.can_vote = VotingKeySource::FromPhrase { index: 0 };
    node.outpoint_proven = false;
    assert!(!node.eligible());
}

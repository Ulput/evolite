use super::*;
use evolite_api::VotingKeySource;

pub(super) fn plan() -> BudgetVotePlan {
    BudgetVotePlan {
        plan: "fresh".into(),
        proposal: "choice".into(),
        outcome: BudgetOutcome::Yes,
        nodes: vec![BudgetVotingNode {
            pro_tx: "first".into(),
            weight: Some(4),
            active: true,
            can_vote: VotingKeySource::Typed,
            outpoint_proven: true,
            last_vote_time: None,
            next_change_at: None,
            already_voted: None,
        }],
        node_count: 1,
        total_weight: 4,
        next_change_at: None,
    }
}

pub(super) fn cast() -> BudgetVoteCast {
    BudgetVoteCast {
        pro_tx: "first".into(),
        vote_hash: "current".into(),
        outcome: BudgetOutcome::Yes,
        status: BudgetVoteStatus::Sent,
        accepted_peers: 3,
        confirmed_peers: 0,
        error: None,
    }
}

fn checking(ask: u64) -> BudgetState {
    BudgetState {
        page: Page::Checking {
            ask,
            request: Selection::from_plan(&plan()),
            refusal: None,
        },
        ..Default::default()
    }
}

fn sending(ask: u64) -> BudgetState {
    BudgetState {
        page: Page::Sending { ask, plan: plan() },
        ..Default::default()
    }
}

#[test]
fn preview_binds_the_answer_identity_weight_and_key_source() {
    let source = plan();
    let request = Selection::from_plan(&source);
    assert!(request.accepts(&source));
    let changes: [fn(&mut BudgetVotePlan); 10] = [
        |p| p.plan.clear(),
        |p| p.proposal.push('x'),
        |p| p.outcome = BudgetOutcome::No,
        |p| p.node_count += 1,
        |p| p.total_weight = 1,
        |p| p.nodes[0].pro_tx.push('x'),
        |p| p.nodes[0].weight = Some(1),
        |p| p.nodes[0].can_vote = VotingKeySource::FromPhrase { index: 0 },
        |p| p.nodes[0].outpoint_proven = false,
        |p| p.nodes[0].active = false,
    ];
    for change in changes {
        let mut reply = source.clone();
        change(&mut reply);
        assert!(!request.accepts(&reply));
    }
}

#[test]
fn preview_reordering_is_safe_but_duplicate_nodes_are_not() {
    let mut p = plan();
    let mut regular = p.nodes[0].clone();
    regular.pro_tx = "second".into();
    regular.weight = Some(1);
    p.nodes.push(regular);
    p.node_count = 2;
    p.total_weight = 5;
    let request = Selection::from_plan(&p);
    p.nodes.reverse();
    assert!(request.accepts(&p));
    let mut second = cast();
    second.pro_tx = "second".into();
    assert!(!valid_receipt(&p, &[cast(), second.clone()]));
    second.vote_hash = "another".into();
    assert!(valid_receipt(&p, &[cast(), second]));
    p.nodes[0] = p.nodes[1].clone();
    assert!(!request.accepts(&p));
    p.total_weight = 8;
    assert!(!Selection::from_plan(&p).accepts(&p));
}

#[test]
fn disabling_an_open_budget_stops_the_session_once_and_forgets_the_ballot() {
    let mut state = checking(11);
    state.entered = true;
    assert!(matches!(state.disable(), Some(Command::BudgetStop { .. })));
    assert!(state.disable().is_none());
    state.on_event(&Event::BudgetVotePreviewed {
        ask: 11,
        result: Ok(plan()),
    });
    assert!(matches!(state.page, Page::List));
}

#[test]
fn late_or_duplicate_replies_cannot_reopen_the_password_form() {
    let mut state = checking(11);
    let response = Event::BudgetVotePreviewed {
        ask: 11,
        result: Ok(plan()),
    };
    state.on_event(&Event::BudgetVotePreviewed {
        ask: 10,
        result: Ok(plan()),
    });
    assert!(matches!(state.page, Page::Checking { .. }));
    state.on_event(&response);
    let Page::Review(form) = &mut state.page else {
        panic!("matching preview required")
    };
    form.password.expose_mut(|s| s.push('x'));
    state.on_event(&response);
    assert!(matches!(&state.page, Page::Review(form) if !form.password.is_empty()));
    state.forget(Why::Lock);
    state.on_event(&response);
    assert!(matches!(state.page, Page::List));
}

#[test]
fn signing_refusal_demands_a_new_preview_and_does_not_store_a_password() {
    let mut state = sending(21);
    state.on_event(&Event::BudgetVoteResult {
        ask: 20,
        result: Ok(vec![cast()]),
    });
    assert!(matches!(state.page, Page::Sending { .. }));
    state.on_event(&Event::BudgetVoteResult {
        ask: 21,
        result: Err(CoreError::WrongPassword),
    });
    assert!(
        matches!(&state.page, Page::RetryPreview { request, refusal: CoreError::WrongPassword }
        if request.answer == BudgetOutcome::Yes && request.nodes.len() == 1)
    );
    state.leave();
    state.on_event(&Event::BudgetVoteResult {
        ask: 21,
        result: Ok(vec![cast()]),
    });
    assert!(matches!(state.page, Page::List));
}

#[test]
fn malformed_results_cannot_claim_success_or_return_to_signing() {
    let p = plan();
    assert!(valid_receipt(&p, &[cast()]));
    assert!(!valid_receipt(&p, &[]));
    assert!(!valid_receipt(&p, &[cast(), cast()]));
    let changes: [fn(&mut BudgetVoteCast); 6] = [
        |v| v.pro_tx.push('x'),
        |v| v.vote_hash.clear(),
        |v| v.outcome = BudgetOutcome::Abstain,
        |v| v.accepted_peers = 4,
        |v| v.confirmed_peers = 3,
        |v| v.status = BudgetVoteStatus::Confirmed,
    ];
    for change in changes {
        let mut result = cast();
        change(&mut result);
        let mut state = sending(5);
        state.on_event(&Event::BudgetVoteResult {
            ask: 5,
            result: Ok(vec![result]),
        });
        assert!(matches!(state.page, Page::Unclear { .. }));
    }
}

#[test]
fn voting_eligibility_does_not_follow_the_number_of_votes_counted() {
    let mut nodes = plan().nodes;
    let mut inactive = nodes[0].clone();
    inactive.pro_tx = "other".into();
    inactive.active = false;
    nodes.push(inactive);
    let budget = CoreBudget {
        my_nodes: nodes,
        ..Default::default()
    };
    let ready = vote::eligible(&budget);
    assert_eq!(ready.len(), 1);
    assert_eq!(weight(&ready), Some(4));
}

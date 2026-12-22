//! Registered inside evolite-demo's existing budget tests.
#[path = "facts.rs"]
mod facts;
#[path = "trace.rs"]
mod trace;

use super::{Budget, example};
use evolite_api::{BudgetProposalError, BudgetProposalState as Status, Command, CoreError, Event};
use facts::Fee;

#[derive(Clone, Copy, Debug)]
enum Action {
    Inspect,
    Retry,
    Refresh,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Stage {
    Unknown,
    Confirming(u32),
    Ready,
    Announced,
    Public,
}

#[derive(Clone, Copy)]
struct State {
    stage: Stage,
    refused: bool,
}

fn next(previous: State, action: Action) -> Option<State> {
    use Action::*;
    use Stage::*;
    let stage = match (previous.stage, action) {
        (stage, Inspect) => stage,
        (Unknown, Retry) => Confirming(0),
        (stage @ Confirming(_), Retry) => {
            return Some(State {
                stage,
                refused: true,
            });
        }
        (Confirming(n @ 0..=4), Refresh) => Confirming(n + 1),
        (Confirming(5), Refresh) => Ready,
        (Ready, Refresh) => Announced,
        (Announced | Public, Refresh) => Public,
        _ => return None,
    };
    Some(State {
        stage,
        refused: false,
    })
}

fn replay(plan: &[(Action, State)]) -> Option<trace::Mismatch> {
    use Stage::*;
    let (mut demo, tx, rx) = example(&[Budget("budget-proposal-unconfirmed")]);
    let initial = &demo.snapshot.core_budget;
    let original = initial
        .proposal_creation
        .my_proposals
        .first()
        .expect("demo fixture")
        .clone();
    let baseline = initial.proposals.len();
    for (i, &(action, state)) in plan.iter().enumerate() {
        match action {
            Action::Inspect => {}
            Action::Refresh => demo.refresh_budget(None),
            Action::Retry => {
                demo.handle(
                    Command::BudgetProposalRetry {
                        ask: 71,
                        hash: original.hash.clone().into(),
                    },
                    &tx,
                );
                let accepted = match rx.try_recv() {
                    Ok(Event::BudgetProposalRetried {
                        ask: 71,
                        result:
                            Ok(Status::FeeConfirming {
                                confirmations: Some(0),
                            }),
                        ..
                    }) => true,
                    Ok(Event::BudgetProposalRetried {
                        ask: 71,
                        result: Err(CoreError::BudgetProposal(BudgetProposalError::InFlight)),
                        ..
                    }) => false,
                    _ => return Some((i, "retry response")),
                };
                if accepted == state.refused || rx.try_recv().is_ok() {
                    return Some((i, "retry result or multiplicity"));
                }
            }
        }
        let view = &demo.snapshot.core_budget;
        let [row] = view.proposal_creation.my_proposals.as_slice() else {
            return Some((i, "proposal count"));
        };
        if row.hash != original.hash
            || row.fee_txid != original.fee_txid
            || row.fee_replaced
            || row.fee_attempt_count != if state.stage == Unknown { 1 } else { 2 }
        {
            return Some((i, "fee identity or attempt count"));
        }
        let (fee, status) = match state.stage {
            Unknown => (
                Fee::Unknown,
                Status::FeeConfirming {
                    confirmations: None,
                },
            ),
            Confirming(n) => (
                Fee::at_depth(n),
                Status::FeeConfirming {
                    confirmations: Some(n),
                },
            ),
            Ready => (Fee::Paid, Status::ReadyToSubmit),
            Announced => (
                Fee::Paid,
                Status::Announced {
                    accepted_peers: 3,
                    echo_peers: 0,
                },
            ),
            Public => (Fee::Paid, Status::Public),
        };
        if facts::observed(row.payment_fact, row.fee_confirmations) != Some(fee)
            || row.state != status
            || row.can_retry != matches!(state.stage, Unknown | Ready | Announced)
        {
            return Some((i, "payment evidence or retry permission"));
        }
        let public = state.stage == Public;
        if row.confirmed_at.is_some() != public
            || row.in_budget_list != public
            || row.echo_peers != if public { 2 } else { 0 }
            || view.proposals.len() != baseline + usize::from(public)
            || view
                .proposals
                .iter()
                .filter(|p| p.hash == original.hash)
                .count()
                != usize::from(public)
        {
            return Some((i, "independent publication count"));
        }
    }
    None
}

#[test]
fn retry_and_duplicate_refresh_publish_one_proposal() {
    use Action::*;
    trace::check(
        &[
            Inspect, Retry, Retry, Refresh, Refresh, Refresh, Refresh, Refresh, Refresh, Refresh,
            Refresh, Refresh,
        ],
        State {
            stage: Stage::Unknown,
            refused: false,
        },
        next,
        replay,
    );
}

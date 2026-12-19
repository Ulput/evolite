//! A peer requesting bytes is not an echo. Group counters only when all rows agree.

use super::{details, labels, refresh, service, strings, view};
use crate::components::{Assets, ButtonKind, button, button_row, divider};
use crate::context::Ctx;
use crate::i18n::own;
use crate::screens::budget::Page;
use egui::Ui;
use evolite_api::budget::*;

fn reconcile(plan: &BudgetVotePlan, casts: &mut [BudgetVoteCast], budget: &CoreBudget) {
    for cast in casts {
        if let Some(row) = budget.my_votes.iter().find(|row| {
            row.proposal == plan.proposal
                && row.pro_tx == cast.pro_tx
                && row.vote_hash == cast.vote_hash
                && row.outcome == cast.outcome
                && row.accepted_peers <= 3
                && row.confirmed_peers <= 2
        }) {
            cast.status = row.status;
            cast.accepted_peers = row.accepted_peers;
            cast.confirmed_peers = row.confirmed_peers;
            if row.status == BudgetVoteStatus::Confirmed {
                cast.error = None;
            }
        }
    }
}

fn counted(vote: &BudgetVoteCast) -> bool {
    vote.error.is_none() && vote.status == BudgetVoteStatus::Confirmed && vote.confirmed_peers > 0
}

fn receipt_title(count: usize, total: usize) -> &'static str {
    match (count, total) {
        (0, _) => labels::UNCONFIRMED,
        (2, 2) => labels::BOTH_COUNTED,
        (1, _) => labels::ONE_COUNTED,
        (n, all) if n == all => labels::ALL_COUNTED,
        _ => labels::PARTIAL,
    }
}

pub(super) fn show(
    ui: &mut Ui,
    a: &mut Assets,
    cx: &mut Ctx<'_>,
    plan: &BudgetVotePlan,
    votes: &mut [BudgetVoteCast],
) -> Option<Page> {
    let budget = &cx.snap.core_budget;
    let p = a.p;
    let Some(proposal) = budget
        .proposals
        .iter()
        .find(|row| row.hash == plan.proposal)
    else {
        return Some(Page::List);
    };
    if !details::verified(budget, proposal) {
        return unclear(ui, a, cx, &plan.proposal);
    }
    reconcile(plan, votes, budget);
    let count = votes.iter().filter(|v| counted(v)).count();
    let done = count == votes.len() && count > 0;
    let common = votes.first().filter(|first| {
        votes.iter().all(|v| {
            v.accepted_peers == first.accepted_peers && v.confirmed_peers == first.confirmed_peers
        })
    });
    view::header(ui, a, budget, receipt_title(count, votes.len()));
    view::subject(ui, &p, proposal);
    view::scroll(ui, a, "budget-delivery", true, |ui, _| {
        view::panel(ui, &p, |ui| {
            let choice = own(&strings::say(strings::answer(plan.outcome)));
            view::pair(
                ui,
                &p,
                &labels::answer(&choice),
                &strings::weight_line(plan.total_weight, plan.node_count),
            );
            if let Some(vote) = common {
                view::line(
                    ui,
                    &p,
                    &strings::peers(vote.accepted_peers, vote.confirmed_peers),
                );
            }
            for node in &plan.nodes {
                let Some(vote) = votes.iter().find(|v| v.pro_tx == node.pro_tx) else {
                    continue;
                };
                ui.add_space(if view::compact(ui) { 4.0 } else { 14.0 });
                let kind = strings::node_kind(node.weight.unwrap_or_default());
                let name = service(cx, node).map_or_else(|| kind.clone(), own);
                let status = if counted(vote) {
                    labels::COUNTED
                } else {
                    labels::WAITING
                };
                view::pair(ui, &p, &name, status);
                if counted(vote) {
                    let saved = strings::saved(node.weight.unwrap_or_default());
                    view::hint(ui, &p, &strings::join(&[&kind, &saved]));
                } else {
                    view::hint(ui, &p, &kind);
                }
                if let Some(error) = vote.error {
                    view::hint(ui, &p, &strings::budget_error(&error));
                }
                if common.is_none() {
                    view::line(
                        ui,
                        &p,
                        &strings::peers(vote.accepted_peers, vote.confirmed_peers),
                    );
                }
            }
            divider(ui, &p);
            if !done {
                view::hint(
                    ui,
                    &p,
                    if count > 0 {
                        labels::NO_RESEND
                    } else {
                        labels::ONLY_VERIFIED
                    },
                );
            }
            let next = budget
                .my_votes
                .iter()
                .filter(|row| {
                    row.proposal == plan.proposal
                        && votes.iter().any(|v| v.vote_hash == row.vote_hash)
                })
                .map(|row| row.next_change_at)
                .max();
            if let Some(at) = next {
                view::hint(ui, &p, &strings::change_at(at));
            }
        });
    });
    controls(ui, a, cx, &plan.proposal, done)
}

pub(super) fn unclear(ui: &mut Ui, a: &mut Assets, cx: &mut Ctx<'_>, hash: &str) -> Option<Page> {
    view::header(ui, a, &cx.snap.core_budget, labels::UNCONFIRMED);
    view::hint(ui, &a.p, labels::NO_RESEND);
    if button(ui, a, tr!("Check status"), ButtonKind::Primary, None).clicked() {
        refresh(cx, Some(hash), false);
        return Some(Page::List);
    }
    button(ui, a, labels::BACK, ButtonKind::Ghost, None)
        .clicked()
        .then_some(Page::List)
}

fn controls(ui: &mut Ui, a: &mut Assets, cx: &mut Ctx<'_>, hash: &str, done: bool) -> Option<Page> {
    let mut next = None;
    button_row(ui, |ui| {
        let kind = if done {
            ButtonKind::Primary
        } else {
            ButtonKind::Ghost
        };
        if button(ui, a, labels::BACK, kind, None).clicked() {
            next = Some(Page::List);
        }
        if !done && button(ui, a, tr!("Check again"), ButtonKind::Primary, None).clicked() {
            refresh(cx, Some(hash), false);
        }
    });
    next
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::screens::budget::tests::{cast, plan};

    #[test]
    fn only_a_matching_echo_advances_the_current_vote() {
        let plan = plan();
        let mut votes = vec![cast()];
        let mut snapshot = CoreBudget::default();
        snapshot.my_votes.push(BudgetOwnVoteStatus {
            vote_hash: "older".into(),
            proposal: plan.proposal.clone(),
            pro_tx: votes[0].pro_tx.clone(),
            outcome: plan.outcome,
            previous: None,
            time: 1,
            next_change_at: 3601,
            status: BudgetVoteStatus::Confirmed,
            accepted_peers: 3,
            confirmed_peers: 1,
        });
        reconcile(&plan, &mut votes, &snapshot);
        assert!(!counted(&votes[0]));
        snapshot.my_votes[0]
            .vote_hash
            .clone_from(&votes[0].vote_hash);
        snapshot.my_votes[0].confirmed_peers = 0;
        reconcile(&plan, &mut votes, &snapshot);
        assert!(!counted(&votes[0]));
        snapshot.my_votes[0].confirmed_peers = 1;
        reconcile(&plan, &mut votes, &snapshot);
        assert!(counted(&votes[0]));
    }
}

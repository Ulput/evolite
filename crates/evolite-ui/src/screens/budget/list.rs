//! Public proposals and the wallet's vote filter share the same snapshot.

use super::{BudgetState, Page, details, enabled, labels, refresh, strings, view, vote, weight};
use crate::components::{
    Assets, ButtonKind, GridSpec, button, button_enabled, card, divider, grid, pill,
};
use crate::context::Ctx;
use crate::i18n::own;
use egui::{Margin, Ui, vec2};
use evolite_api::Network;
use evolite_api::budget::*;
use evolite_api::features::Feature;
use std::collections::BTreeMap;

struct Summary<'a> {
    counts: BTreeMap<&'a str, usize>,
    available: Option<(u32, u32)>,
}

pub(super) fn available_votes(budget: &CoreBudget) -> Option<(u32, u32)> {
    let nodes = vote::eligible(budget);
    weight(&nodes)
        .zip(u32::try_from(nodes.len()).ok())
        .filter(|(_, n)| *n > 0)
}

impl<'a> Summary<'a> {
    fn new(budget: &'a CoreBudget) -> Self {
        let mut counts = BTreeMap::new();
        for vote in &budget.my_votes {
            *counts.entry(vote.proposal.as_str()).or_default() += 1;
        }
        let available = available_votes(budget);
        Self { counts, available }
    }

    fn count(&self, proposal: &BudgetProposal) -> usize {
        self.counts
            .get(proposal.hash.as_str())
            .copied()
            .unwrap_or_default()
    }
}

pub(super) fn title() -> String {
    own(&format!(
        "{}   ›   {}",
        strings::say(labels::DAO),
        strings::say(labels::BUDGET)
    ))
}

pub(super) fn gate(ui: &mut Ui, a: &mut Assets, cx: &Ctx<'_>) {
    view::header(ui, a, &cx.snap.core_budget, &title());
    let p = a.p;
    view::scroll(ui, a, "budget-gate", false, |ui, _| {
        view::panel(ui, &p, |ui| {
            ui.vertical_centered(|ui| {
                let gap = if view::compact(ui) { 16.0 } else { 48.0 };
                ui.add_space(gap);
                if cx.snap.network == Network::Mainnet {
                    view::heading(ui, &p, labels::MAINNET);
                    view::line(ui, &p, labels::MAINNET_HINT);
                    view::hint(ui, &p, labels::NEXT_TESTNET);
                } else {
                    view::heading(ui, &p, labels::DISABLED);
                }
                ui.add_space(gap);
            });
        });
    });
}

pub(super) fn creation_disabled(
    ui: &mut Ui,
    a: &mut Assets,
    cx: &Ctx<'_>,
    expanded: &mut bool,
) -> bool {
    let budget = &cx.snap.core_budget;
    if !matches!(
        budget.proposal_creation.disabled_reason,
        Some(BudgetProposalBlock::FeatureOff)
    ) {
        return true;
    }
    view::header(ui, a, budget, &title());
    let p = a.p;
    view::scroll(ui, a, "budget-creation-disabled", true, |ui, a| {
        view::panel(ui, &p, |ui| {
            ui.vertical_centered(|ui| {
                let gap = if view::compact(ui) { 16.0 } else { 48.0 };
                ui.add_space(gap);
                view::heading(ui, &p, labels::CREATION_DISABLED);
                view::line(ui, &p, labels::CREATION_DISABLED_HINT);
                if button(ui, a, labels::TECHNICAL, ButtonKind::Ghost, None).clicked() {
                    *expanded = !*expanded;
                }
                if *expanded {
                    // This constant always starts with Latin text, so its first-strong
                    // isolate keeps the entire diagnostic left-to-right in Arabic.
                    let code = own(labels::CREATION_OFF_CODE);
                    let label = strings::say(labels::TECHNICAL);
                    view::hint(ui, &p, &own(&format!("{label}: {code}")));
                }
                view::hint(ui, &p, labels::NEXT_CREATION_OFF);
                ui.add_space(gap);
            });
        });
    });
    button(ui, a, labels::BACK, ButtonKind::Ghost, None).clicked()
}

pub(super) fn show(ui: &mut Ui, a: &mut Assets, cx: &mut Ctx<'_>, state: &mut BudgetState) {
    let budget = &cx.snap.core_budget;
    let p = a.p;
    view::header(ui, a, budget, &title());
    let mine_count = budget.proposal_creation.my_proposals.len();
    let mine_label = if mine_count == 0 {
        labels::MINE.to_owned()
    } else {
        strings::join(&[labels::MINE, &mine_count.to_string()])
    };
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = 12.0;
        if pill(ui, &p, labels::MY_VOTES, state.mine).clicked() {
            state.mine = !state.mine;
        }
        if pill(ui, &p, &mine_label, false).clicked() {
            state.proposal.open_mine();
        }
        align_action(ui, labels::CREATE);
        if button(ui, a, labels::CREATE, ButtonKind::Primary, None).clicked() {
            if matches!(
                budget.proposal_creation.disabled_reason,
                Some(BudgetProposalBlock::FeatureOff)
            ) {
                state.page = Page::CreationDisabled { expanded: false };
            } else {
                state.proposal.open_create();
            }
        }
    });
    ui.add_space(if view::compact(ui) { 4.0 } else { 12.0 });
    let id = if state.mine {
        "budget-own-votes"
    } else {
        "budget-all"
    };
    let summary = Summary::new(budget);
    view::scroll(ui, a, id, false, |ui, a| {
        status(ui, a, cx, &summary);
        if state.mine {
            mine(ui, a, budget, state, &summary);
        } else {
            for (index, proposal) in budget.proposals.iter().enumerate() {
                ui.push_id(index, |ui| {
                    if let Some(page) = row(ui, a, cx, proposal, &summary) {
                        state.page = page;
                    }
                });
                ui.add_space(if view::compact(ui) { 8.0 } else { 18.0 });
            }
        }
    });
}

fn status(ui: &mut Ui, a: &mut Assets, cx: &mut Ctx<'_>, summary: &Summary<'_>) {
    let budget = &cx.snap.core_budget;
    let p = a.p;
    if budget.offline {
        view::heading(ui, &p, labels::OFFLINE);
        if let Some(at) = budget.last_synced_at {
            view::hint(
                ui,
                &p,
                &labels::last_update(&own(&crate::text::date_time(at, cx.now))),
            );
        }
    }
    let syncing = matches!(
        budget.status,
        CoreBudgetStatus::Idle | CoreBudgetStatus::Syncing
    );
    if syncing || budget.status == CoreBudgetStatus::Unavailable || budget.offline {
        view::panel(ui, &p, |ui| {
            if syncing && !budget.offline {
                view::heading(ui, &p, labels::SYNCING);
                view::line(ui, &p, labels::CHECKING_NODES);
                view::hint(ui, &p, labels::AFTER_CHECK);
            } else {
                view::heading(ui, &p, labels::READ_FAILURE);
                view::line(ui, &p, labels::READ_HINT);
                if let Some(error) = budget.last_error {
                    view::hint(ui, &p, &strings::budget_error(&error));
                }
                view::hint(ui, &p, labels::NEXT_CONNECTION);
            }
            if button(ui, a, tr!("Retry"), ButtonKind::Secondary, None).clicked() {
                refresh(cx, None, true);
            }
        });
        ui.add_space(12.0);
        return;
    }
    if summary.available.is_none() && enabled(cx.snap, Feature::GovernanceVote) {
        view::panel(ui, &p, |ui| {
            ui.vertical_centered(|ui| {
                view::heading(ui, &p, labels::READ_ONLY);
                view::line(ui, &p, labels::READ_ONLY_HINT);
                view::hint(ui, &p, labels::NEXT_VOTING_KEY);
            });
        });
        ui.add_space(12.0);
    }
    if budget.proposals.is_empty() {
        view::heading(ui, &p, labels::EMPTY);
    }
}

fn mine(
    ui: &mut Ui,
    a: &mut Assets,
    budget: &CoreBudget,
    state: &mut BudgetState,
    summary: &Summary<'_>,
) {
    let p = a.p;
    let rows: Vec<_> = budget
        .proposals
        .iter()
        .filter_map(|proposal| proposal.my_vote.map(|vote| (proposal, vote)))
        .collect();
    if rows.is_empty() {
        if budget.status == CoreBudgetStatus::Ready {
            view::panel(ui, &p, |ui| {
                view::heading(ui, &p, labels::EMPTY_MINE);
                view::hint(ui, &p, labels::EMPTY_HINT);
                if button(ui, a, labels::BACK, ButtonKind::Primary, None).clicked() {
                    state.mine = false;
                }
            });
        }
        return;
    }
    view::hint(ui, &p, labels::ACTIVE);
    let spec = GridSpec {
        min_w: 320.0,
        gap: vec2(20.0, 16.0),
        max_cols: 2,
        balanced: false,
    };
    grid(ui, rows.len(), spec, |ui, i, _, cell| {
        let (proposal, vote) = rows[i];
        cell.card(ui, card(&p, Margin::same(18)), |ui| {
            view::heading(ui, &p, &details::untrusted_text(&proposal.name));
            view::hint(ui, &p, &strings::payments(proposal));
            own_vote(ui, &p, vote, summary.count(proposal), true);
            if button(ui, a, tr!("Open"), ButtonKind::Ghost, None).clicked() {
                state.page = Page::details(&proposal.hash);
            }
        });
    });
}

fn own_vote(
    ui: &mut Ui,
    p: &crate::theme::Palette,
    vote: BudgetOwnVoteSummary,
    count: usize,
    compact: bool,
) {
    if let Some(outcome) = vote.pending.or(vote.outcome) {
        view::line(ui, p, &strings::outcome_line(outcome));
    } else if vote.confirmed_weight == 0 && vote.pending_weight == 0 {
        // A verified, zero-weight network answer retains its cooldown.
        view::line(ui, p, labels::UNSELECTED);
    }
    if vote.pending.is_some() {
        let changing = vote
            .outcome
            .zip(vote.pending)
            .is_some_and(|(old, new)| old != new);
        if changing {
            view::line(ui, p, labels::OLD_COUNTS);
            if let Some(old) = vote.outcome {
                view::hint(
                    ui,
                    p,
                    &labels::previous(&own(&strings::say(strings::answer(old)))),
                );
            }
        } else if vote.confirmed_weight > 0 {
            view::line(
                ui,
                p,
                if count == 2 {
                    labels::PARTIAL_PAIR
                } else {
                    labels::PARTIAL
                },
            );
            view::hint(ui, p, labels::VERIFIED_ONLY);
        } else {
            view::line(ui, p, labels::WAITING_VOTES);
            view::hint(ui, p, labels::NOT_COUNTED);
        }
    } else if vote.confirmed_weight > 0 {
        view::line(
            ui,
            p,
            &strings::join(&[labels::COUNTED, &strings::saved(vote.confirmed_weight)]),
        );
    }
    if let Some(at) = vote.next_change_at {
        let text = if compact {
            labels::change_short(&own(&crate::format::clock(at)))
        } else {
            strings::change_at(at)
        };
        view::hint(ui, p, &text);
    }
}

fn row(
    ui: &mut Ui,
    a: &mut Assets,
    cx: &mut Ctx<'_>,
    proposal: &BudgetProposal,
    summary: &Summary<'_>,
) -> Option<Page> {
    let budget = &cx.snap.core_budget;
    let p = a.p;
    let mut next = None;
    view::panel(ui, &p, |ui| {
        let proven = details::verified(budget, proposal);
        let status = if budget.offline {
            labels::OFFLINE.to_owned()
        } else if !proven {
            details::proof_text(proposal.collateral).0
        } else if !proposal.tally.complete {
            labels::INCOMPLETE.to_owned()
        } else if proposal.passing {
            labels::PASSING.to_owned()
        } else {
            labels::NOT_PASSING.to_owned()
        };
        let name = details::untrusted_text(&proposal.name);
        let row = ui.scope(|ui| {
            let mut ink = p;
            if !proven {
                ink.text = p.muted;
            }
            view::pair(ui, &ink, &name, &status);
            view::hint(ui, &p, &strings::payments(proposal));
        });
        let open = crate::a11y::row_click(ui, &row.response, "budget-open");
        crate::components::named(&open, egui::WidgetType::Button, true, &name);
        if open.clicked() {
            next = Some(Page::details(&proposal.hash));
        }
        if !proven && !(budget.offline && proposal.verified) {
            let reason = match proposal.collateral {
                CollateralProofView::NotProven {
                    reason: CollateralReason::NotLocated,
                } => labels::MISSING_DEPOSIT.into(),
                CollateralProofView::Verified { .. } => labels::UNPROVEN.into(),
                proof => details::proof_text(proof).1,
            };
            view::hint(ui, &p, &reason);
            let retry = !matches!(proposal.collateral, CollateralProofView::Unavailable { retry_at } if retry_at > vote::now(cx));
            if button_enabled(ui, a, tr!("Check again"), ButtonKind::Ghost, None, retry).clicked() {
                refresh(cx, Some(&proposal.hash), true);
            }
            return;
        }
        divider(ui, &p);
        view::heading(ui, &p, &strings::tally(&proposal.tally));
        view::hint(ui, &p, &labels::threshold(proposal.tally.threshold));
        if !proposal.tally.complete {
            view::hint(ui, &p, &labels::unresolved(proposal.tally.unresolved_votes));
        }
        divider(ui, &p);
        if let Some(mine) = proposal.my_vote {
            own_vote(ui, &p, mine, summary.count(proposal), false);
            if mine.pending.is_some() {
                if button(ui, a, tr!("Check status"), ButtonKind::Secondary, None).clicked() {
                    refresh(cx, Some(&proposal.hash), false);
                }
            } else if proven && button(ui, a, labels::CHANGE, ButtonKind::Primary, None).clicked() {
                next = Some(Page::choose(&proposal.hash, None));
            }
        } else if proven {
            next = vote_action(ui, a, cx, proposal, summary).or(next.take());
        }
    });
    next
}

pub(super) fn align_action(ui: &mut Ui, label: &str) {
    // In a wrapped row available_width includes the controls already placed.
    // Advancing by that much also widens the scroll area below the row.
    let remaining = ui.available_size_before_wrap().x;
    let width = crate::components::button_width(ui, label);
    ui.add_space((remaining - width - ui.spacing().item_spacing.x).max(0.0));
}

fn vote_action(
    ui: &mut Ui,
    a: &mut Assets,
    cx: &Ctx<'_>,
    proposal: &BudgetProposal,
    summary: &Summary<'_>,
) -> Option<Page> {
    let p = a.p;
    let (total, count) = summary
        .available
        .filter(|_| enabled(cx.snap, Feature::GovernanceVote))?;
    let label = strings::vote_with(total, count);
    let mut clicked = false;
    ui.horizontal_wrapped(|ui| {
        let button_width = crate::components::button_width(ui, &label);
        let room = ui.available_size_before_wrap().x - button_width - ui.spacing().item_spacing.x;
        ui.vertical(|ui| {
            if room > button_width {
                ui.set_max_width(room);
            }
            view::line(ui, &p, &strings::weight_line(total, count));
            if count > 1 {
                view::hint(
                    ui,
                    &p,
                    if count == 2 {
                        labels::BOTH_SAME
                    } else {
                        labels::SAME
                    },
                );
            }
        });
        align_action(ui, &label);
        clicked = button(ui, a, &label, ButtonKind::Primary, None).clicked();
    });
    clicked.then(|| Page::choose(&proposal.hash, None))
}

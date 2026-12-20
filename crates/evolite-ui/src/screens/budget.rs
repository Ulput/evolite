//! Core budget navigation and the lifetime of a vote approval.

mod details;
mod labels;
mod list;
mod proposal;
mod strings;
mod view;
mod vote;

pub(crate) use proposal::proposal_error;
pub(crate) use strings::budget_error;

use crate::components::Assets;
use crate::context::Ctx;
use crate::screen_state::{ScreenState, Why};
use crate::screens::pause::Cut;
use crate::secret::Secret;
use egui::Ui;
use evolite_api::budget::*;
use evolite_api::features::{self, Feature};
use evolite_api::{Command, CoreError, Event, Snapshot};
use std::sync::atomic::{AtomicU64, Ordering};

fn next_ask() -> u64 {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

#[derive(Default)]
pub struct BudgetState {
    page: Page,
    proposal: proposal::ProposalState,
    entered: bool,
    mine: bool,
    #[cfg(feature = "dev-tools")]
    preset: Option<String>,
}

#[derive(Default)]
enum Page {
    #[default]
    List,
    CreationDisabled {
        expanded: bool,
    },
    Details {
        hash: String,
        state: details::Details,
    },
    Choose {
        hash: String,
        answer: Option<BudgetOutcome>,
    },
    Checking {
        ask: u64,
        request: Selection,
        refusal: Option<CoreError>,
    },
    Review(Box<Review>),
    Sending {
        ask: u64,
        plan: BudgetVotePlan,
    },
    RetryPreview {
        request: Selection,
        refusal: CoreError,
    },
    Delivery {
        plan: BudgetVotePlan,
        votes: Vec<BudgetVoteCast>,
    },
    Unclear {
        hash: String,
    },
    Problem {
        hash: String,
        answer: Option<BudgetOutcome>,
        reason: BudgetError,
    },
}

struct Review {
    plan: BudgetVotePlan,
    password: Secret<String>,
    refusal: Option<CoreError>,
    cut: Cut,
}

#[derive(Clone)]
struct Selection {
    hash: String,
    answer: BudgetOutcome,
    nodes: Vec<BudgetVotingNode>,
}

impl Selection {
    fn from_plan(plan: &BudgetVotePlan) -> Self {
        Self {
            hash: plan.proposal.clone(),
            answer: plan.outcome,
            nodes: plan.nodes.clone(),
        }
    }

    fn accepts(&self, plan: &BudgetVotePlan) -> bool {
        !plan.plan.is_empty()
            && self.hash == plan.proposal
            && self.answer == plan.outcome
            && !self.nodes.is_empty()
            && self.nodes.len() == plan.node_count as usize
            && same_nodes(&self.nodes, &plan.nodes)
            && weight(&self.nodes) == Some(plan.total_weight)
    }

    fn preview(self, cx: &mut Ctx<'_>, refusal: Option<CoreError>) -> Page {
        let ask = next_ask();
        cx.send(Command::BudgetVotePreview {
            ask,
            proposal: self.hash.as_str().into(),
            outcome: self.answer,
            nodes: self
                .nodes
                .iter()
                .map(|n| n.pro_tx.as_str().into())
                .collect(),
        });
        Page::Checking {
            ask,
            request: self,
            refusal,
        }
    }
}

fn weight(nodes: &[BudgetVotingNode]) -> Option<u32> {
    nodes
        .iter()
        .try_fold(0_u32, |sum, n| sum.checked_add(n.weight?))
}

fn same_nodes(expected: &[BudgetVotingNode], actual: &[BudgetVotingNode]) -> bool {
    use std::collections::BTreeMap;

    let mut by_id = BTreeMap::new();
    for node in expected {
        if !node.eligible() || node.pro_tx.is_empty() || by_id.insert(&node.pro_tx, node).is_some()
        {
            return false;
        }
    }
    actual.iter().all(|node| {
        by_id.remove(&node.pro_tx).is_some_and(|old| {
            node.eligible() && old.weight == node.weight && old.can_vote == node.can_vote
        })
    }) && by_id.is_empty()
}

impl ScreenState for BudgetState {
    fn forget(&mut self, _why: Why) {
        self.leave();
    }

    #[cfg(all(test, demo_core, feature = "dev-tools"))]
    fn flows(&mut self) -> Vec<&mut dyn crate::components::spend_flow::AnyFlow> {
        self.proposal.flows()
    }
}

impl BudgetState {
    /// Navigating within the same wallet can race a draft save. Keep only the
    /// edited form and its acknowledgement. Lock and wallet changes use forget.
    pub(crate) fn leave_screen(&mut self) {
        *self = Self {
            proposal: self.proposal.take_unsaved_form(),
            ..Self::default()
        };
    }

    pub fn leave(&mut self) {
        *self = Self::default();
    }

    fn disable(&mut self) -> Option<Command> {
        let opened = self.entered;
        self.leave();
        opened.then(|| Command::BudgetStop { ask: next_ask() })
    }

    #[cfg(feature = "dev-tools")]
    pub fn preset(&mut self, name: &str) {
        self.preset = Some(name.to_owned());
        self.proposal.preset(name);
    }

    #[cfg(feature = "dev-tools")]
    fn apply_preset(&mut self, cx: &Ctx<'_>) {
        if !crate::is_demo(cx.snap) {
            return;
        }
        let Some(preset) = self.preset.as_deref() else {
            return;
        };
        let proposals = &cx.snap.core_budget.proposals;
        if matches!(
            preset,
            "budget-vote" | "budget-limited" | "budget-unverified"
        ) {
            let Some(p) = proposals
                .iter()
                .find(|p| p.verified != (preset == "budget-unverified"))
            else {
                return;
            };
            self.page = if preset == "budget-unverified" {
                Page::details(&p.hash)
            } else {
                Page::choose(&p.hash, None)
            };
        }
        self.preset = None;
    }

    pub fn on_event(&mut self, event: &Event) {
        self.proposal.on_event(event);
        let next = match (&self.page, event) {
            (
                Page::Checking {
                    ask,
                    request,
                    refusal,
                },
                Event::BudgetVotePreviewed { ask: reply, result },
            ) if ask == reply => match result {
                Ok(plan) if request.accepts(plan) => Page::Review(Box::new(Review {
                    plan: plan.clone(),
                    password: Secret::empty(),
                    refusal: refusal.clone(),
                    cut: Cut::default(),
                })),
                other => Page::problem(request, other.as_ref().err()),
            },
            (Page::Sending { ask, plan }, Event::BudgetVoteResult { ask: reply, result })
                if ask == reply =>
            {
                match result {
                    Ok(votes) if valid_receipt(plan, votes) => Page::Delivery {
                        plan: plan.clone(),
                        votes: votes.clone(),
                    },
                    Err(error @ (CoreError::WrongPassword | CoreError::TooManyTries { .. })) => {
                        // A ticket may already be consumed. A new preview never sends a vote.
                        Page::RetryPreview {
                            request: Selection::from_plan(plan),
                            refusal: error.clone(),
                        }
                    }
                    Err(
                        error @ CoreError::Budget(
                            BudgetError::Changed
                            | BudgetError::NoVotingKey
                            | BudgetError::WrongKey
                            | BudgetError::InvalidSelection
                            | BudgetError::UpdateTooSoon { .. }
                            | BudgetError::NotInSml
                            | BudgetError::Inactive
                            | BudgetError::ClockSkew
                            | BudgetError::UnprovenOutpoint
                            | BudgetError::UnprovenCollateral
                            | BudgetError::Disabled
                            | BudgetError::Ended
                            | BudgetError::Expired
                            | BudgetError::SigningFailed
                            | BudgetError::NoPeers,
                        ),
                    ) => Page::problem(&Selection::from_plan(plan), Some(error)),
                    _ => Page::Unclear {
                        hash: plan.proposal.clone(),
                    },
                }
            }
            _ => return,
        };
        self.page = next;
    }
}

fn valid_receipt(plan: &BudgetVotePlan, votes: &[BudgetVoteCast]) -> bool {
    let mut ids: std::collections::BTreeSet<_> = plan.nodes.iter().map(|n| &n.pro_tx).collect();
    let mut hashes = std::collections::BTreeSet::new();
    !votes.is_empty()
        && votes.iter().all(|v| {
            ids.remove(&v.pro_tx)
                && !v.vote_hash.is_empty()
                && hashes.insert(&v.vote_hash)
                && v.outcome == plan.outcome
                && v.accepted_peers <= 3
                && v.confirmed_peers <= 2
                && (v.status != BudgetVoteStatus::Confirmed
                    || (v.confirmed_peers > 0 && v.error.is_none()))
        })
        && ids.is_empty()
}

impl Page {
    fn details(hash: &str) -> Self {
        Self::Details {
            hash: hash.to_owned(),
            state: details::Details::default(),
        }
    }

    fn choose(hash: &str, answer: Option<BudgetOutcome>) -> Self {
        Self::Choose {
            hash: hash.to_owned(),
            answer,
        }
    }

    fn problem(selection: &Selection, error: Option<&CoreError>) -> Self {
        let reason = match error {
            Some(CoreError::Budget(reason)) => *reason,
            Some(_) => BudgetError::Unavailable,
            None => BudgetError::Changed,
        };
        Self::Problem {
            hash: selection.hash.clone(),
            answer: Some(selection.answer),
            reason,
        }
    }

    fn hash(&self) -> Option<&str> {
        Some(match self {
            Self::List | Self::CreationDisabled { .. } => return None,
            Self::Details { hash, .. }
            | Self::Choose { hash, .. }
            | Self::Unclear { hash }
            | Self::Problem { hash, .. } => hash,
            Self::Review(review) => &review.plan.proposal,
            Self::Checking { request, .. } | Self::RetryPreview { request, .. } => &request.hash,
            Self::Sending { plan, .. } | Self::Delivery { plan, .. } => &plan.proposal,
        })
    }
}

fn enabled(snap: &Snapshot, feature: Feature) -> bool {
    crate::is_demo(snap) || features::on(feature, snap.network)
}

fn refresh(cx: &mut Ctx<'_>, proposal: Option<&str>, proof: bool) {
    cx.send(Command::BudgetRefresh {
        ask: next_ask(),
        proposal: proposal.map(Into::into),
        retry_failed_proofs: proof,
    });
}

pub fn budget(ui: &mut Ui, a: &mut Assets, cx: &mut Ctx<'_>, state: &mut BudgetState) {
    if !crate::is_demo(cx.snap) {
        budget_content(ui, a, cx, state);
        return;
    }
    let p = a.p;
    let area = ui.available_rect_before_wrap();
    let marker_height = 16.0;
    let gap = 4.0;
    let body = egui::Rect::from_min_max(
        area.min,
        egui::pos2(
            area.right(),
            (area.bottom() - marker_height - gap).max(area.top()),
        ),
    );
    ui.scope_builder(egui::UiBuilder::new().max_rect(body), |ui| {
        budget_content(ui, a, cx, state);
    });
    let marker = egui::Rect::from_min_max(
        egui::pos2(
            area.left(),
            (area.bottom() - marker_height).max(body.bottom() + gap),
        ),
        area.max,
    );
    ui.scope_builder(egui::UiBuilder::new().max_rect(marker), |ui| {
        view::demo_marker(ui, &p, cx.snap.network);
    });
}

fn budget_content(ui: &mut Ui, a: &mut Assets, cx: &mut Ctx<'_>, state: &mut BudgetState) {
    let budget = &cx.snap.core_budget;
    if !enabled(cx.snap, Feature::GovernanceRead) {
        if let Some(stop) = state.disable() {
            cx.send(stop);
        }
        list::gate(ui, a, cx);
        return;
    }
    if !state.entered {
        state.entered = true;
        cx.send(Command::BudgetRead {
            ask: next_ask(),
            refresh: false,
        });
    }
    #[cfg(feature = "dev-tools")]
    state.apply_preset(cx);

    let showing = state.proposal.show(ui, a, cx);
    if state.proposal.take_votes() {
        state.mine = true;
        state.page = Page::List;
    }
    if showing {
        return;
    }
    if budget.status == CoreBudgetStatus::Disabled {
        state.page = Page::List;
        list::gate(ui, a, cx);
        return;
    }
    if let Page::CreationDisabled { expanded } = &mut state.page {
        if list::creation_disabled(ui, a, cx, expanded) {
            state.page = Page::List;
        }
        return;
    }
    let Some(hash) = state.page.hash() else {
        list::show(ui, a, cx, state);
        return;
    };
    let Some(proposal) = budget.proposals.iter().find(|p| p.hash == hash) else {
        state.page = Page::List;
        list::show(ui, a, cx, state);
        return;
    };
    if let Page::RetryPreview { request, refusal } = &state.page {
        state.page = request.clone().preview(cx, Some(refusal.clone()));
    }
    let next = match &mut state.page {
        Page::Details { state, .. } => details::show(ui, a, cx, proposal, state),
        page => vote::show(ui, a, cx, proposal, page),
    };
    if let Some(page) = next {
        state.page = page;
    }
}

#[cfg(test)]
mod tests;

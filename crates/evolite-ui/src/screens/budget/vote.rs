//! A choice is public. Only a fresh, matching plan may ask for the wallet password.

mod delivery;

use super::{
    Page, Review, Selection, details, enabled, labels, next_ask, refresh, same_nodes, strings,
    view, weight,
};
use crate::components::{
    Assets, ButtonKind, CardColumn, FieldKind, button, button_enabled, button_row,
    button_row_spend, divider, field_label, from_columns, option_card_in, option_card_width,
    secret_password, text_field_secret,
};
use crate::context::Ctx;
use crate::i18n::own;
use egui::Ui;
use evolite_api::budget::*;
use evolite_api::features::Feature;
use evolite_api::{Command, CoreError, VotingKeySource};

pub(super) fn now(cx: &Ctx<'_>) -> i64 {
    let wall_time = cx.now.timestamp();
    if crate::is_demo(cx.snap) {
        cx.snap.core_budget.last_synced_at.unwrap_or(wall_time)
    } else {
        wall_time
    }
}

pub(super) fn eligible(budget: &CoreBudget) -> Vec<BudgetVotingNode> {
    budget
        .my_nodes
        .iter()
        .filter(|n| n.eligible())
        .cloned()
        .collect()
}

fn blocked(
    cx: &Ctx<'_>,
    proposal: &BudgetProposal,
    nodes: &[BudgetVotingNode],
) -> Option<BudgetError> {
    let budget = &cx.snap.core_budget;
    if !enabled(cx.snap, Feature::GovernanceVote) {
        return Some(BudgetError::Disabled);
    }
    if budget.offline {
        return Some(BudgetError::Offline);
    }
    if budget.clock.is_none()
        || matches!(
            budget.status,
            CoreBudgetStatus::Idle | CoreBudgetStatus::Syncing
        )
    {
        return Some(BudgetError::Syncing);
    }
    if !details::verified(budget, proposal) {
        return Some(BudgetError::UnprovenCollateral);
    }
    if let Some(reason) = proposal.vote_disabled_reason {
        return Some(reason);
    }
    if !proposal.voting_open || proposal.end_epoch <= now(cx) {
        return Some(BudgetError::Ended);
    }
    if nodes.is_empty() {
        return Some(BudgetError::NoVotingKey);
    }
    if let Some(vote) = proposal.my_vote {
        if vote.pending.is_some() {
            return Some(BudgetError::InFlight);
        }
        if let Some(retry_at) = vote.next_change_at.filter(|at| *at > now(cx)) {
            return Some(BudgetError::UpdateTooSoon { retry_at });
        }
    }
    None
}

pub(super) fn show(
    ui: &mut Ui,
    a: &mut Assets,
    cx: &mut Ctx<'_>,
    proposal: &BudgetProposal,
    page: &mut Page,
) -> Option<Page> {
    match page {
        Page::Choose { answer, .. } => choose(ui, a, cx, proposal, answer),
        Page::Review(review) => review_plan(ui, a, cx, proposal, review),
        Page::Checking { request, .. } => {
            view::header(ui, a, &cx.snap.core_budget, labels::REVIEW);
            view::hint(ui, &a.p, labels::CHECKING);
            button(ui, a, tr!("Back"), ButtonKind::Ghost, None)
                .clicked()
                .then(|| Page::choose(&proposal.hash, Some(request.answer)))
        }
        Page::Sending { .. } => {
            view::header(ui, a, &cx.snap.core_budget, labels::VOTING);
            view::hint(ui, &a.p, labels::SENDING);
            None
        }
        Page::Delivery { plan, votes } => delivery::show(ui, a, cx, plan, votes),
        Page::Unclear { hash } => delivery::unclear(ui, a, cx, hash),
        Page::Problem { answer, reason, .. } => problem(ui, a, cx, proposal, (*reason, *answer)),
        Page::List
        | Page::CreationDisabled { .. }
        | Page::Details { .. }
        | Page::RetryPreview { .. } => None,
    }
}

fn choose(
    ui: &mut Ui,
    a: &mut Assets,
    cx: &mut Ctx<'_>,
    proposal: &BudgetProposal,
    answer: &mut Option<BudgetOutcome>,
) -> Option<Page> {
    let nodes = eligible(&cx.snap.core_budget);
    let prior = proposal.my_vote.and_then(|v| v.outcome);
    if let Some(reason) = blocked(cx, proposal, &nodes) {
        return problem(ui, a, cx, proposal, (reason, *answer));
    }
    let p = a.p;
    let title = if prior.is_some() {
        labels::CHANGE
    } else {
        labels::VOTING
    };
    view::header(ui, a, &cx.snap.core_budget, title);
    view::subject(ui, &p, proposal);
    let total = weight(&nodes)?;
    let count = u32::try_from(nodes.len()).ok()?;
    view::scroll(ui, a, "budget-choice", true, |ui, a| {
        view::panel(ui, &p, |ui| {
            let selected = match prior {
                Some(old) => labels::previous(&own(&strings::say(strings::answer(old)))),
                None => answer.map_or_else(|| labels::UNSELECTED.to_owned(), strings::outcome_line),
            };
            view::pair(ui, &p, &selected, &strings::weight_line(total, count));
            if let [first, second] = nodes.as_slice() {
                view::hint(
                    ui,
                    &p,
                    &labels::weights(
                        first.weight.unwrap_or_default(),
                        second.weight.unwrap_or_default(),
                        total,
                    ),
                );
            } else if count > 1 {
                view::hint(ui, &p, labels::SAME);
            }
            divider(ui, &p);
            view::hint(
                ui,
                &p,
                if prior.is_some() {
                    labels::NEW_ANSWER
                } else {
                    labels::ANSWER
                },
            );
            options(ui, a, answer);
            for node in &nodes {
                node_line(ui, a, cx, node);
            }
            if let Some(old) = prior {
                let previous = own(&strings::say(strings::answer(old)));
                view::inset(ui, &p, labels::OLD_COUNTS, &labels::old_counts(&previous));
            } else {
                view::inset(ui, &p, labels::PUBLIC, labels::PUBLIC_HINT);
            }
        });
    });
    let mut next = None;
    button_row(ui, |ui| {
        if button(ui, a, labels::BACK, ButtonKind::Ghost, None).clicked() {
            next = Some(Page::List);
        }
        let ready = answer.is_some() && *answer != prior;
        if button_enabled(ui, a, labels::CHECK, ButtonKind::Primary, None, ready).clicked()
            && let Some(chosen) = *answer
        {
            next = Some(
                Selection {
                    hash: proposal.hash.clone(),
                    answer: chosen,
                    nodes,
                }
                .preview(cx, None),
            );
        }
    });
    next
}

fn options(ui: &mut Ui, a: &mut Assets, answer: &mut Option<BudgetOutcome>) {
    let choices = [
        BudgetOutcome::Yes,
        BudgetOutcome::No,
        BudgetOutcome::Abstain,
    ];
    let widest = choices
        .iter()
        .map(|&choice| option_card_width(ui, strings::answer(choice), "", false))
        .fold(0.0, f32::max);
    let width = from_columns(ui.available_width(), choices.len(), widest);
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = 8.0;
        for outcome in choices {
            let chosen = *answer == Some(outcome);
            let col = CardColumn { width, icon: false };
            if option_card_in(ui, a, "", strings::answer(outcome), "", chosen, col).clicked() {
                *answer = Some(outcome);
            }
        }
    });
}

fn service<'a>(cx: &'a Ctx<'_>, node: &BudgetVotingNode) -> Option<&'a str> {
    cx.snap
        .wallet
        .as_ref()?
        .masternodes
        .iter()
        .find(|mn| mn.pro_tx == node.pro_tx)
        .and_then(|mn| mn.service.as_deref())
}

fn node_line(ui: &mut Ui, a: &Assets, cx: &Ctx<'_>, node: &BudgetVotingNode) {
    let key = match node.can_vote {
        VotingKeySource::FromPhrase { .. } => labels::PHRASE,
        VotingKeySource::Typed => labels::TYPED,
        VotingKeySource::No => labels::NO_KEY,
    };
    let kind = strings::node_kind(node.weight.unwrap_or_default());
    let text = if let Some(name) = service(cx, node) {
        strings::join(&[&own(name), &kind, key])
    } else {
        strings::join(&[&kind, key])
    };
    view::line(ui, &a.p, &text);
}

fn review_plan(
    ui: &mut Ui,
    a: &mut Assets,
    cx: &mut Ctx<'_>,
    proposal: &BudgetProposal,
    review: &mut Review,
) -> Option<Page> {
    let plan = &review.plan;
    let nodes = eligible(&cx.snap.core_budget);
    let peers = cx.snap.core_budget.peers;
    let disconnected =
        peers.announce_ready.is_some_and(|n| n < 3) || peers.echo_ready.is_some_and(|n| n < 2);
    let reason = blocked(cx, proposal, &nodes)
        .or_else(|| (!same_nodes(&nodes, &plan.nodes)).then_some(BudgetError::Changed))
        .or(disconnected.then_some(BudgetError::NoPeers));
    if let Some(reason) = reason {
        review.password.forget();
        return Some(Page::Problem {
            hash: proposal.hash.clone(),
            answer: Some(plan.outcome),
            reason,
        });
    }
    crate::capture::keep_out();
    let p = a.p;
    view::header(ui, a, &cx.snap.core_budget, labels::REVIEW);
    view::subject(ui, &p, proposal);
    let gate = secret_password::Gate::of(
        cx.snap.wallets.iter().find(|wallet| wallet.open),
        secret_password::refused(review.refusal.as_ref()),
        &mut review.cut,
        cx.now.timestamp(),
    );
    let end_visible = view::scroll(ui, a, "budget-review", true, |ui, a| {
        view::panel(ui, &p, |ui| {
            let choice = own(&strings::say(strings::answer(plan.outcome)));
            let summary = strings::join(&[
                &labels::answer(&choice),
                &strings::weight_line(plan.total_weight, plan.node_count),
            ]);
            view::pair(ui, &p, labels::PLAN_CHECKED, &summary);
            view::hint(ui, &p, labels::CHECKED);
            divider(ui, &p);
            for node in &plan.nodes {
                node_line(ui, a, cx, node);
            }
            let warning = if plan.node_count == 2 {
                labels::after_signing(&choice)
            } else {
                labels::AFTER_SIGNING_HINT.to_owned()
            };
            view::inset(ui, &p, labels::AFTER_SIGNING, &warning);
            field_label(ui, &p, tr!("Wallet password"));
            if text_field_secret(
                ui,
                &p,
                "budget-password",
                &mut review.password,
                labels::ENTER_PASSWORD,
                FieldKind::Password,
                |_| {},
            )
            .changed()
                && matches!(review.refusal, Some(CoreError::WrongPassword))
            {
                review.refusal = None;
            }
            let error = matches!(review.refusal, Some(CoreError::WrongPassword))
                .then_some(labels::WRONG_PASSWORD);
            secret_password::lines(ui, a, &gate, error, cx.now);
        });
    });
    let mut next = None;
    button_row_spend(ui, |ui| {
        if button(ui, a, tr!("Back"), ButtonKind::Ghost, None).clicked() {
            next = Some(Page::choose(&proposal.hash, Some(plan.outcome)));
        }
        let ready = end_visible && !review.password.is_empty() && !gate.paused();
        if secret_password::send_button(
            ui,
            a,
            tr!("Sign and send"),
            ButtonKind::Primary,
            None,
            ready,
            &gate,
        )
        .clicked()
            && ready
            && next.is_none()
        {
            let ask = next_ask();
            let password = review.password.to_password();
            review.password.forget();
            cx.send(Command::BudgetVote {
                ask,
                plan: plan.plan.as_str().into(),
                password,
            });
            next = Some(Page::Sending {
                ask,
                plan: plan.clone(),
            });
        }
    });
    next
}

fn problem(
    ui: &mut Ui,
    a: &mut Assets,
    cx: &mut Ctx<'_>,
    proposal: &BudgetProposal,
    failure: (BudgetError, Option<BudgetOutcome>),
) -> Option<Page> {
    let (error, answer) = failure;
    let p = a.p;
    let budget = &cx.snap.core_budget;
    let changed = matches!(
        error,
        BudgetError::Changed
            | BudgetError::Inactive
            | BudgetError::NotInSml
            | BudgetError::InvalidSelection
    );
    let local_limit = matches!(error, BudgetError::UpdateTooSoon { .. })
        && proposal
            .my_vote
            .and_then(|v| v.next_change_at)
            .is_some_and(|at| at > now(cx));
    let title = match error {
        BudgetError::NoVotingKey => labels::VOTING,
        _ if local_limit => labels::CHANGE,
        _ => labels::REVIEW,
    };
    view::header(ui, a, budget, title);
    view::subject(ui, &p, proposal);
    view::scroll(ui, a, "budget-problem", true, |ui, _| {
        view::panel(ui, &p, |ui| match error {
            BudgetError::UpdateTooSoon { retry_at } => {
                view::heading(ui, &p, labels::TOO_EARLY);
                view::line(ui, &p, &strings::change_at(retry_at));
                if local_limit {
                    if let Some(old) = proposal.my_vote.and_then(|v| v.outcome) {
                        view::hint(
                            ui,
                            &p,
                            &labels::wait_to_change(&own(&strings::say(strings::answer(old)))),
                        );
                    }
                    crate::screens::pause::tick(ui, cx.now);
                } else {
                    view::hint(ui, &p, labels::REJECTED_CHANGE);
                }
            }
            BudgetError::NoVotingKey if !budget.my_nodes.iter().any(|n| n.active) => {
                view::heading(ui, &p, labels::NO_NODES);
                view::line(ui, &p, labels::NO_NODES_HINT);
                view::hint(ui, &p, labels::NO_NODES_NEXT);
                view::hint(ui, &p, labels::NEXT_ACTIVE_NODE);
            }
            BudgetError::NoVotingKey | BudgetError::WrongKey => {
                view::heading(ui, &p, labels::NO_KEY);
                view::line(ui, &p, labels::NO_KEY_HINT);
            }
            BudgetError::NoPeers => {
                view::heading(ui, &p, labels::NO_PEERS);
                if let (Some(announce), Some(echo)) =
                    (budget.peers.announce_ready, budget.peers.echo_ready)
                {
                    view::line(ui, &p, &labels::peers_required(announce, echo));
                }
                view::line(ui, &p, labels::RETRY_SAFE);
            }
            BudgetError::ClockSkew => {
                view::heading(ui, &p, labels::CLOCK);
                view::line(ui, &p, labels::CLOCK_HINT);
                view::hint(ui, &p, labels::NOT_SENT);
            }
            _ if changed => {
                view::heading(ui, &p, labels::CHANGED);
                view::hint(ui, &p, labels::NO_VOTES_SENT);
                let nodes = eligible(budget);
                let count = u32::try_from(nodes.len()).unwrap_or_default();
                view::pair(
                    ui,
                    &p,
                    labels::AVAILABLE,
                    &strings::weight_line(weight(&nodes).unwrap_or_default(), count),
                );
                view::hint(ui, &p, labels::CHECK_NODES);
                view::inset(ui, &p, labels::NEXT, labels::RETURN);
            }
            _ => view::heading(ui, &p, &strings::budget_error(&error)),
        });
    });
    let mut next = None;
    button_row(ui, |ui| {
        if button(ui, a, labels::BACK, ButtonKind::Ghost, None).clicked() {
            next = Some(Page::List);
        }
        if changed {
            if button(ui, a, labels::RECONSIDER, ButtonKind::Primary, None).clicked() {
                next = Some(Page::choose(&proposal.hash, answer));
            }
        } else if local_limit {
            let _ = button_enabled(ui, a, labels::CHECK, ButtonKind::Primary, None, false);
        } else if !matches!(
            error,
            BudgetError::NoVotingKey
                | BudgetError::WrongKey
                | BudgetError::Ended
                | BudgetError::Expired
                | BudgetError::Disabled
        ) {
            let label = if matches!(error, BudgetError::UpdateTooSoon { .. }) {
                labels::RETRY_LATER
            } else {
                tr!("Retry")
            };
            if button(ui, a, label, ButtonKind::Primary, None).clicked() {
                refresh(
                    cx,
                    Some(&proposal.hash),
                    error == BudgetError::UnprovenCollateral,
                );
                next = Some(Page::choose(&proposal.hash, answer));
            }
        }
    });
    next
}

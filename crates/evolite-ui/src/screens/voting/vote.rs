//! N10–N15: the vote window, the node choice, sending and the result.

use super::strings;
use super::{
    Background, Step, VoteDialog, Voting, display_name, eligible_nodes, next_ask, node_vote,
    short_id, weight,
};
use crate::components::{
    Assets, ButtonKind, Dialog, FieldKind, Part, attention_color, attention_line, attention_notice,
    button, button_row, card, checkbox, field_label, named_choice, para, progress_bar,
    secret_password, text_action, text_field, text_field_secret, txt,
};
use crate::context::Ctx;
use crate::theme::{Weight, mono};
use egui::{
    Align, Color32, CornerRadius, Layout, Margin, Rect, Response, Sense, Stroke, StrokeKind, Ui,
    UiBuilder, vec2,
};
use evolite_api::voting::{Choice, Outcome, Readiness, VotesByNode};
use evolite_api::{Command, CoreError, Masternode, MasternodeKind, Wallet};
use std::collections::{BTreeMap, BTreeSet};

pub(super) fn draw(
    ui: &mut Ui,
    a: &mut Assets,
    cx: &mut Ctx,
    state: &mut Voting,
    dialog: &mut VoteDialog,
) -> bool {
    match dialog.step {
        Step::Vote => draw_vote(ui, a, cx, state, dialog),
        Step::Nodes => draw_nodes(ui, a, cx, state, dialog),
        Step::Sending => draw_sending(ui, a, state, dialog),
        Step::Result => draw_result(ui, a, cx, state, dialog),
        Step::Ended => draw_ended(ui, a, dialog),
    }
}

fn vote_title(choice: Option<&Choice>) -> &'static str {
    match choice {
        Some(Choice::For(_)) => strings::vote_for_contender(),
        Some(Choice::Lock) => strings::vote_for_blocking(),
        Some(Choice::Abstain) => strings::vote_for_abstaining(),
        None => strings::cast_vote(),
    }
}

fn node_kind(node: &Masternode) -> &'static str {
    match node.kind {
        MasternodeKind::Evonode => strings::evonode(),
        MasternodeKind::Regular => strings::masternode(),
    }
}

fn node_label(node: &Masternode) -> String {
    let service = node
        .service
        .clone()
        .unwrap_or_else(|| short_id(&node.pro_tx));
    format!("{} · {}", node_kind(node), service)
}

/// The width of a label drawn with [`txt`] including the mono runs it gives addresses and ids.
fn node_text_width(ui: &Ui, text: &str, size: f32, weight: Weight) -> f32 {
    let shown = crate::i18n::t(text).into_owned();
    crate::components::ids_galley(
        ui.painter(),
        &shown,
        crate::theme::sans(size, weight),
        Color32::WHITE,
        f32::INFINITY,
    )
    .size()
    .x
}

struct Availability {
    ready: BTreeSet<String>,
    last: BTreeSet<String>,
    ready_weight: u32,
    reasons: Vec<(Readiness, usize)>,
}

fn availability(
    wallet: &Wallet,
    votes: &BTreeMap<String, VotesByNode>,
    contest: &evolite_api::voting::Contest,
    choice: &Choice,
) -> Availability {
    let mut ready = BTreeSet::new();
    let mut last = BTreeSet::new();
    let mut ready_weight = 0u32;
    let mut reasons: Vec<(Readiness, usize)> = Vec::new();
    for node in eligible_nodes(wallet, votes) {
        match node_vote(votes, node, contest).ready_for(choice) {
            Readiness::Ready => {
                ready.insert(node.pro_tx.clone());
                ready_weight = ready_weight.saturating_add(weight(node));
            }
            Readiness::Last => {
                last.insert(node.pro_tx.clone());
            }
            why => {
                if let Some(entry) = reasons.iter_mut().find(|(known, _)| *known == why) {
                    entry.1 += 1;
                } else {
                    reasons.push((why, 1));
                }
            }
        }
    }
    Availability {
        ready,
        last,
        ready_weight,
        reasons,
    }
}

fn chosen_weight(wallet: &Wallet, selected: &BTreeSet<String>) -> u32 {
    wallet
        .masternodes
        .iter()
        .filter(|node| selected.contains(&node.pro_tx))
        .map(weight)
        .sum()
}

fn option_row(
    ui: &mut Ui,
    a: &mut Assets,
    title: &str,
    votes: u32,
    on: bool,
    enabled: bool,
) -> Response {
    let p = a.p;
    let sense = if enabled {
        Sense::click()
    } else {
        Sense::hover()
    };
    let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 38.0), sense);
    let stroke_color = if on { p.ink } else { p.line };
    let fill = if on || (resp.hovered() && enabled) {
        p.raised
    } else {
        p.bg
    };
    ui.painter().rect(
        rect,
        CornerRadius::same(10),
        fill,
        Stroke::new(1.0, stroke_color),
        StrokeKind::Inside,
    );
    let fade = |c: Color32| if enabled { c } else { c.gamma_multiply(0.45) };
    let color = fade(if on { p.text } else { p.muted });
    let center = egui::pos2(rect.left() + 18.0, rect.center().y);
    ui.painter().circle_stroke(
        center,
        8.0,
        Stroke::new(1.5, fade(if on { p.ink } else { p.muted })),
    );
    if on {
        ui.painter().circle_filled(center, 4.0, fade(p.ink));
    }
    let mut child = ui.new_child(
        UiBuilder::new()
            .max_rect(Rect::from_min_max(
                egui::pos2(rect.left() + 36.0, rect.top()),
                egui::pos2(rect.right() - 12.0, rect.bottom()),
            ))
            .layout(Layout::left_to_right(Align::Center)),
    );
    child.style_mut().interaction.selectable_labels = false;
    child.spacing_mut().item_spacing.x = 12.0;
    child.label(txt(title, 13.0, Weight::SemiBold, color));
    child.with_layout(Layout::right_to_left(Align::Center), |ui| {
        ui.label(
            egui::RichText::new(crate::format::count(votes as u64))
                .font(mono(13.0, Weight::Medium))
                .color(color),
        );
    });
    let spoken = crate::i18n::own(&crate::i18n::spoken(title));
    named_choice(&resp, egui::WidgetType::RadioButton, on, &spoken);
    if enabled {
        resp.on_hover_cursor(egui::CursorIcon::PointingHand)
    } else {
        resp
    }
}

fn option_click(
    dialog: &mut VoteDialog,
    wallet: &Wallet,
    votes: &BTreeMap<String, VotesByNode>,
    choice: Choice,
) {
    let contest = dialog.contest.clone();
    let ready = availability(wallet, votes, &contest, &choice).ready;
    dialog.choice = Some(choice);
    dialog.selected = ready;
    dialog.password_error = None;
}

fn draw_vote(
    ui: &mut Ui,
    a: &mut Assets,
    cx: &mut Ctx,
    state: &mut Voting,
    dialog: &mut VoteDialog,
) -> bool {
    let contest = dialog.contest.clone();
    let name = display_name(&contest);
    let title = strings::name_title(&name);
    let under = strings::contest_under(&contest, cx.now.timestamp());
    let varied: BTreeSet<&str> = contest
        .contenders
        .iter()
        .map(|c| c.label.as_str())
        .collect();
    let varied = varied.len() > 1;
    let wallet = cx.wallet();
    let votes = &state.votes;
    let eligible_count = eligible_nodes(wallet, votes).len();
    let avail = dialog
        .choice
        .as_ref()
        .map(|choice| availability(wallet, votes, &contest, choice));
    let no_nodes = dialog.choice.is_some()
        && avail
            .as_ref()
            .is_some_and(|av| av.ready.is_empty() && av.last.is_empty());
    let mut to_nodes = false;
    let mut close_from_none = false;
    let closed = Dialog::titled("vote", "vote", &title, 536.0)
        .under(&under)
        .show(ui, a, |ui, a, part| {
            let p = a.p;
            if part == Part::Middle {
                ui.spacing_mut().item_spacing.y = 10.0;
                if no_nodes {
                    attention_notice(ui, a, strings::no_node_can_vote());
                    let line = strings::all_nodes_unavailable(eligible_count);
                    ui.add(para(&line, 13.0, Weight::SemiBold, p.text));
                    if let Some(av) = &avail {
                        for (why, count) in &av.reasons {
                            let line = strings::reason_line(strings::no_node_reason(*why), *count);
                            ui.add(para(&line, 12.0, Weight::Regular, p.muted));
                        }
                    }
                    ui.add_space(4.0);
                }
                let caption = if varied {
                    strings::give_to_contender_spelling()
                } else {
                    strings::give_to_contender_id()
                };
                ui.horizontal(|ui| {
                    ui.label(txt(caption, 12.0, Weight::Medium, p.muted));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.label(txt(strings::votes_header(), 12.0, Weight::Medium, p.muted));
                    });
                });
                for contender in &contest.contenders {
                    let choice = Choice::For(contender.identity.clone());
                    let on = dialog.choice.as_ref() == Some(&choice);
                    let label = if varied {
                        crate::i18n::own(&format!("{} {}", contender.label, contender.identity))
                    } else {
                        crate::i18n::own(&contender.identity)
                    };
                    let resp =
                        option_row(ui, a, &label, contender.votes, on && !no_nodes, !no_nodes);
                    if resp.clicked() && !no_nodes {
                        option_click(dialog, wallet, votes, choice);
                    }
                }
                let lock = option_row(
                    ui,
                    a,
                    strings::block_name(),
                    contest.locked,
                    dialog.choice == Some(Choice::Lock) && !no_nodes,
                    !no_nodes,
                );
                if lock.clicked() && !no_nodes {
                    option_click(dialog, wallet, votes, Choice::Lock);
                }
                let abstain = option_row(
                    ui,
                    a,
                    strings::abstain(),
                    contest.abstained,
                    dialog.choice == Some(Choice::Abstain) && !no_nodes,
                    !no_nodes,
                );
                if abstain.clicked() && !no_nodes {
                    option_click(dialog, wallet, votes, Choice::Abstain);
                }

                if !no_nodes {
                    if let Some(av) = &avail {
                        let ready_count = av.ready.len();
                        let all_ready_selected = ready_count > 0
                            && av.ready.iter().all(|id| dialog.selected.contains(id));
                        let last_unmarked = av
                            .last
                            .iter()
                            .filter(|id| !dialog.selected.contains(*id))
                            .count();
                        let selected_count = dialog
                            .selected
                            .iter()
                            .filter(|id| av.ready.contains(*id) || av.last.contains(*id))
                            .count();
                        let mut toggle = all_ready_selected;
                        let mut open_nodes = false;
                        card(&p, Margin::symmetric(12, 10)).show(ui, |ui| {
                            ui.spacing_mut().item_spacing.y = 4.0;
                            ui.horizontal(|ui| {
                                if ready_count > 0 {
                                    let line =
                                        strings::all_ready_line(ready_count, av.ready_weight);
                                    checkbox(ui, a, &mut toggle, &line);
                                }
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    if text_action(ui, a, "chevron-right", strings::choose_nodes())
                                        .clicked()
                                    {
                                        open_nodes = true;
                                    }
                                });
                            });
                            if last_unmarked > 0 {
                                let line = strings::not_marked_line(last_unmarked);
                                ui.add(para(&line, 12.0, Weight::Regular, p.muted));
                            }
                            if !av.reasons.is_empty() {
                                let total_reasons: usize = av.reasons.iter().map(|(_, n)| *n).sum();
                                let line = strings::unavailable_summary(total_reasons, &av.reasons);
                                ui.add(para(&line, 12.0, Weight::Regular, p.muted));
                            }
                        });
                        if toggle != all_ready_selected {
                            if toggle {
                                dialog.selected.extend(av.ready.iter().cloned());
                            } else {
                                for id in &av.ready {
                                    dialog.selected.remove(id);
                                }
                            }
                        }
                        if open_nodes {
                            to_nodes = true;
                        }
                        ui.add(para(strings::weight_hint(), 12.0, Weight::Regular, p.muted));
                        if selected_count > 1 {
                            attention_notice(ui, a, strings::several_nodes_warning());
                        }
                    } else {
                        ui.add(para(strings::choose_hint(), 13.0, Weight::Regular, p.muted));
                    }
                }
                false
            } else if part == Part::Footer {
                if no_nodes {
                    button_row(ui, |ui| {
                        if button(ui, a, strings::close(), ButtonKind::Primary, None).clicked() {
                            close_from_none = true;
                        }
                    });
                    return close_from_none;
                }
                field_label(ui, &p, strings::wallet_password());
                let changed = text_field_secret(
                    ui,
                    &p,
                    "vote-password",
                    &mut dialog.password,
                    "",
                    FieldKind::Password,
                    |_| {},
                )
                .changed();
                if changed {
                    dialog.password_error = None;
                }
                let refused = dialog.refused;
                let gate = secret_password::Gate::of(
                    cx.snap.wallets.iter().find(|w| w.open),
                    refused,
                    &mut dialog.cut,
                    cx.now.timestamp(),
                );
                let error = match &dialog.password_error {
                    Some(CoreError::WrongPassword) => Some(strings::wrong_password().to_owned()),
                    Some(CoreError::TooManyTries { .. }) => None,
                    Some(other) => Some(crate::text::error_text(other)),
                    None => None,
                };
                secret_password::lines(ui, a, &gate, error.as_deref(), cx.now);
                let choice_now = dialog.choice.clone();
                let available_selected = match choice_now.as_ref() {
                    Some(choice) => eligible_nodes(wallet, votes)
                        .into_iter()
                        .filter(|node| {
                            dialog.selected.contains(&node.pro_tx)
                                && matches!(
                                    node_vote(votes, node, &contest).ready_for(choice),
                                    Readiness::Ready | Readiness::Last
                                )
                        })
                        .count(),
                    None => 0,
                };
                let label = if available_selected == 0 {
                    strings::cast_vote().to_owned()
                } else {
                    strings::cast_vote_nodes(available_selected)
                };
                let ready = choice_now.is_some()
                    && available_selected > 0
                    && !dialog.password.is_empty()
                    && !gate.paused();
                let mut send = false;
                button_row(ui, |ui| {
                    if button(ui, a, strings::cancel(), ButtonKind::Ghost, None).clicked() {
                        close_from_none = true;
                    }
                    if secret_password::send_button(
                        ui,
                        a,
                        &label,
                        ButtonKind::Primary,
                        None,
                        ready,
                        &gate,
                    )
                    .clicked()
                    {
                        send = true;
                    }
                });
                if send {
                    if let Some(choice) = choice_now {
                        let mut attempt_nodes = Vec::new();
                        let mut last_ok = false;
                        for node in &wallet.masternodes {
                            if !dialog.selected.contains(&node.pro_tx) {
                                continue;
                            }
                            match node_vote(votes, node, &contest).ready_for(&choice) {
                                Readiness::Ready => attempt_nodes.push(node.pro_tx.clone()),
                                Readiness::Last => {
                                    last_ok = true;
                                    attempt_nodes.push(node.pro_tx.clone());
                                }
                                _ => {}
                            }
                        }
                        if !attempt_nodes.is_empty() && !dialog.password.is_empty() {
                            let ask = next_ask();
                            let password = dialog.password.to_password();
                            dialog.password.forget();
                            dialog.password_error = None;
                            dialog.ask = Some(ask);
                            dialog.attempt_nodes = attempt_nodes.clone();
                            dialog.outcomes.clear();
                            dialog.show_nodes = false;
                            dialog.step = Step::Sending;
                            let contest_label = dialog.contest.normalized.clone();
                            cx.send(Command::Vote {
                                ask,
                                contest: contest_label,
                                choice,
                                nodes: attempt_nodes,
                                last_ok,
                                password,
                            });
                        }
                    }
                }
                close_from_none
            } else {
                false
            }
        });
    if closed {
        dialog.password.forget();
        return false;
    }
    if to_nodes {
        dialog.step = Step::Nodes;
        dialog.search.clear();
    }
    true
}

fn matches_search(node: &Masternode, query: &str) -> bool {
    if query.is_empty() {
        return true;
    }
    let service = node.service.as_deref().unwrap_or("");
    node.pro_tx.to_lowercase().contains(query) || service.to_lowercase().contains(query)
}

fn draw_nodes(
    ui: &mut Ui,
    a: &mut Assets,
    cx: &mut Ctx,
    state: &mut Voting,
    dialog: &mut VoteDialog,
) -> bool {
    let contest = dialog.contest.clone();
    let under = strings::name_title(&display_name(&contest));
    let wallet = cx.wallet();
    let votes = &state.votes;
    let choice = dialog.choice.clone();
    let mut visible_rows = 0usize;
    let mut done = false;
    let closed = Dialog::titled("vote", "vote", strings::which_nodes(), 536.0)
        .under(&under)
        .show(ui, a, |ui, a, part| {
            let p = a.p;
            if part == Part::Middle {
                ui.spacing_mut().item_spacing.y = 8.0;
                crate::a11y::name_next_field(ui, strings::ip_hint());
                text_field(
                    ui,
                    &p,
                    "vote-nodes-search",
                    &mut dialog.search,
                    strings::ip_hint(),
                    FieldKind::Text,
                    |_| {},
                );
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    if let Some(choice) = &choice {
                        if button(ui, a, strings::all_ready(), ButtonKind::Secondary, None)
                            .clicked()
                        {
                            dialog.selected.extend(
                                availability(wallet, votes, &contest, choice)
                                    .ready
                                    .into_iter(),
                            );
                        }
                        if button(ui, a, strings::clear_all(), ButtonKind::Ghost, None).clicked() {
                            dialog.selected.clear();
                        }
                    }
                });
                let query = dialog.search.trim().to_lowercase();
                let mut visible = 0usize;
                for node in eligible_nodes(wallet, votes) {
                    if !matches_search(node, &query) {
                        continue;
                    }
                    let vote = node_vote(votes, node, &contest);
                    let readiness = choice
                        .as_ref()
                        .map(|c| vote.ready_for(c))
                        .unwrap_or(Readiness::NoKey);
                    let selectable = matches!(readiness, Readiness::Ready | Readiness::Last);
                    let title = node_label(node);
                    let mut checked = dialog.selected.contains(&node.pro_tx);
                    let before = checked;
                    let (status, status_color, status_weight, status_icon) = if selectable {
                        let mut parts: Vec<String> = Vec::new();
                        if let Some(current) = &vote.current {
                            parts.push(strings::currently_line(current));
                        }
                        parts.push(strings::remaining_line(
                            vote.allowed.saturating_sub(vote.used),
                        ));
                        if readiness == Readiness::Last {
                            parts.push(strings::last_vote_line());
                        }
                        let icon = readiness == Readiness::Last;
                        (
                            parts.join(" · "),
                            if icon { attention_color(&p) } else { p.muted },
                            if icon {
                                Weight::SemiBold
                            } else {
                                Weight::Regular
                            },
                            icon,
                        )
                    } else {
                        (
                            strings::unavailable_line(readiness),
                            p.muted,
                            Weight::Regular,
                            false,
                        )
                    };
                    let title_w = node_text_width(
                        ui,
                        &title,
                        if selectable { 14.0 } else { 13.0 },
                        Weight::Regular,
                    );
                    let status_w = node_text_width(ui, &status, 12.0, status_weight)
                        + if status_icon { 24.0 } else { 0.0 };
                    // A checkbox has a 20 px box and a 12 px gap; the disabled row adds 22 px
                    // plus the row's 10 px gap, so both titles start 32 px in.
                    let title_left = 32.0;
                    let stacked =
                        title_left + title_w + 10.0 + status_w + 1.0 > ui.available_width();
                    let row = ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing.y = 2.0;
                        if stacked {
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 10.0;
                                if selectable {
                                    checkbox(ui, a, &mut checked, &title);
                                } else {
                                    ui.add_space(22.0);
                                    ui.label(txt(&title, 13.0, Weight::Regular, p.muted));
                                }
                            });
                            ui.horizontal_top(|ui| {
                                ui.spacing_mut().item_spacing.x = 10.0;
                                ui.add_space(22.0);
                                if status_icon {
                                    ui.add(a.icons.icon("warning", status_color, &p, 14.0));
                                }
                                ui.add(para(&status, 12.0, status_weight, status_color));
                            });
                        } else {
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 10.0;
                                if selectable {
                                    checkbox(ui, a, &mut checked, &title);
                                } else {
                                    ui.add_space(22.0);
                                    ui.label(txt(&title, 13.0, Weight::Regular, p.muted));
                                }
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    if status_icon {
                                        ui.add(a.icons.icon("warning", status_color, &p, 14.0));
                                    }
                                    ui.label(txt(&status, 12.0, status_weight, status_color));
                                });
                            });
                        }
                    });
                    if row.response.rect.intersects(ui.clip_rect()) {
                        visible += 1;
                    }
                    if selectable && checked != before {
                        if checked {
                            dialog.selected.insert(node.pro_tx.clone());
                        } else {
                            dialog.selected.remove(&node.pro_tx);
                        }
                    }
                }
                visible_rows = visible;
                ui.add(para(
                    strings::last_vote_hint(),
                    12.0,
                    Weight::Regular,
                    p.muted,
                ));
                false
            } else if part == Part::Footer {
                let eligible = eligible_nodes(wallet, votes);
                let total = eligible.len();
                let chosen = dialog
                    .selected
                    .iter()
                    .filter(|id| {
                        eligible.iter().any(|node| {
                            &node.pro_tx == *id
                                && choice.as_ref().is_some_and(|c| {
                                    matches!(
                                        node_vote(votes, node, &contest).ready_for(c),
                                        Readiness::Ready | Readiness::Last
                                    )
                                })
                        })
                    })
                    .count();
                let weight_sum = chosen_weight(wallet, &dialog.selected);
                let marked = strings::marked_line(chosen, total, weight_sum);
                let shown = strings::shown_line(visible_rows, total);
                ui.horizontal(|ui| {
                    ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing.y = 2.0;
                        ui.label(txt(&marked, 12.0, Weight::Medium, p.muted));
                        ui.label(txt(&shown, 12.0, Weight::Regular, p.muted));
                    });
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if button(ui, a, strings::done_button(), ButtonKind::Primary, None)
                            .clicked()
                        {
                            done = true;
                        }
                    });
                });
                false
            } else {
                false
            }
        });
    if closed {
        dialog.password.forget();
        return false;
    }
    if done {
        dialog.step = Step::Vote;
    }
    true
}

fn hand_off(state: &mut Voting, dialog: &VoteDialog) {
    let remaining = dialog
        .attempt_nodes
        .len()
        .saturating_sub(dialog.outcomes.len());
    if remaining > 0 {
        if let Some(ask) = dialog.ask {
            state.background = Some(Background {
                ask,
                left: remaining,
            });
        }
    } else {
        state.pending_refresh = true;
    }
}

fn draw_sending(ui: &mut Ui, a: &mut Assets, state: &mut Voting, dialog: &mut VoteDialog) -> bool {
    let title = vote_title(dialog.choice.as_ref());
    let total = dialog.attempt_nodes.len();
    let processed = dialog.outcomes.len();
    let counted = dialog
        .outcomes
        .values()
        .filter(|outcome| matches!(outcome, Outcome::Counted))
        .count();
    let unclear = dialog
        .outcomes
        .values()
        .filter(|outcome| matches!(outcome, Outcome::Unclear))
        .count();
    let queued = total.saturating_sub(processed);
    let mut close = false;
    let closed = Dialog::titled("vote", "vote", title, 536.0).show(ui, a, |ui, a, part| {
        let p = a.p;
        if part == Part::Middle {
            ui.spacing_mut().item_spacing.y = 12.0;
            let fraction = if total == 0 {
                0.0
            } else {
                processed as f32 / total as f32
            };
            progress_bar(ui, &p, fraction);
            let line = strings::processed_line(processed, total);
            ui.add(para(&line, 15.0, Weight::SemiBold, p.text));
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing.x = 14.0;
                if counted > 0 {
                    let line = strings::counter(strings::counted(), counted);
                    ui.label(txt(&line, 13.0, Weight::SemiBold, p.accent));
                }
                if unclear > 0 {
                    let line = strings::counter(strings::unclear(), unclear);
                    ui.label(txt(&line, 13.0, Weight::SemiBold, p.accent));
                }
                if queued > 0 {
                    let line = strings::counter(strings::queued(), queued);
                    ui.label(txt(&line, 13.0, Weight::SemiBold, p.muted));
                }
            });
            ui.add(para(
                strings::sending_unclear_note(),
                12.0,
                Weight::Regular,
                p.muted,
            ));
            if queued > 0 {
                attention_line(ui, a, strings::locked_note());
            }
            ui.add(para(
                strings::background_note(),
                12.0,
                Weight::Regular,
                p.muted,
            ));
            false
        } else if part == Part::Footer {
            button_row(ui, |ui| {
                if button(ui, a, strings::close(), ButtonKind::Secondary, None).clicked() {
                    close = true;
                }
            });
            close
        } else {
            false
        }
    });
    if closed || close {
        hand_off(state, dialog);
        return false;
    }
    true
}

fn wallet_service(cx: &Ctx, pro_tx: &str) -> Option<String> {
    cx.wallet()
        .masternodes
        .iter()
        .find(|node| node.pro_tx == pro_tx)
        .map(node_label)
}

fn draw_result(
    ui: &mut Ui,
    a: &mut Assets,
    cx: &mut Ctx,
    state: &mut Voting,
    dialog: &mut VoteDialog,
) -> bool {
    let title = vote_title(dialog.choice.as_ref());
    let mut counted = 0usize;
    let mut unclear = 0usize;
    let mut unsent: BTreeMap<String, usize> = BTreeMap::new();
    let mut rejected: BTreeMap<u32, usize> = BTreeMap::new();
    let mut not_sent = 0usize;
    for outcome in dialog.outcomes.values() {
        match outcome {
            Outcome::Counted => counted += 1,
            Outcome::Unclear => unclear += 1,
            Outcome::NotSent(why) => {
                not_sent += 1;
                *unsent.entry(strings::not_sent_reason(why)).or_default() += 1;
            }
            Outcome::Rejected { code } => {
                *rejected.entry(*code).or_default() += 1;
            }
        }
    }
    let mut recheck = false;
    let closed = Dialog::titled("vote", "vote", title, 536.0).show(ui, a, |ui, a, part| {
        let p = a.p;
        if part == Part::Middle {
            ui.spacing_mut().item_spacing.y = 10.0;
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing.x = 14.0;
                if counted > 0 {
                    let line = strings::counter(strings::counted(), counted);
                    ui.label(txt(&line, 13.0, Weight::SemiBold, p.accent));
                }
                if unclear > 0 {
                    let line = strings::counter(strings::unclear(), unclear);
                    ui.label(txt(&line, 13.0, Weight::SemiBold, p.accent));
                }
                if not_sent > 0 {
                    let line = strings::counter(strings::unsent(), not_sent);
                    ui.label(txt(&line, 13.0, Weight::SemiBold, p.danger));
                }
                let rejected_count: usize = rejected.values().sum();
                if rejected_count > 0 {
                    let line = strings::counter(strings::rejected(), rejected_count);
                    ui.label(txt(&line, 13.0, Weight::SemiBold, p.danger));
                }
            });
            if unclear > 0 {
                ui.add(para(
                    strings::result_unclear_note(),
                    12.0,
                    Weight::Regular,
                    p.muted,
                ));
            }
            if not_sent > 0 {
                let reasons = unsent
                    .iter()
                    .map(|(why, n)| format!("{why}: {}", crate::format::count(*n as u64)))
                    .collect::<Vec<_>>()
                    .join(" · ");
                let line = strings::unsent_line(not_sent, &reasons);
                ui.add(para(&line, 12.0, Weight::Regular, p.muted));
            }
            for (code, n) in &rejected {
                if *code == 40304 {
                    if *n > 0 {
                        ui.add(para(
                            strings::rejected_existing(),
                            12.0,
                            Weight::Regular,
                            p.muted,
                        ));
                    }
                } else {
                    let line = strings::rejected_code(*code);
                    ui.add(para(&line, 12.0, Weight::Regular, p.muted));
                }
            }
            let toggle = if dialog.show_nodes {
                strings::hide_nodes()
            } else {
                strings::show_nodes()
            };
            if button(ui, a, toggle, ButtonKind::Ghost, None).clicked() {
                dialog.show_nodes = !dialog.show_nodes;
            }
            if dialog.show_nodes {
                let groups = [
                    ("counted", strings::counted()),
                    ("unclear", strings::unclear()),
                    ("unsent", strings::unsent()),
                    ("rejected", strings::rejected()),
                ];
                for (key, label) in groups {
                    let entries: Vec<(&String, &Outcome)> = dialog
                        .attempt_nodes
                        .iter()
                        .filter_map(|node| {
                            let outcome = dialog.outcomes.get(node)?;
                            let same = match key {
                                "counted" => matches!(outcome, Outcome::Counted),
                                "unclear" => matches!(outcome, Outcome::Unclear),
                                "unsent" => matches!(outcome, Outcome::NotSent(_)),
                                _ => matches!(outcome, Outcome::Rejected { .. }),
                            };
                            same.then_some((node, outcome))
                        })
                        .collect();
                    if entries.is_empty() {
                        continue;
                    }
                    let line = strings::counter(label, entries.len());
                    ui.add(para(&line, 12.0, Weight::SemiBold, p.text));
                    for (node, outcome) in entries {
                        let service = wallet_service(cx, node).unwrap_or_else(|| short_id(node));
                        let detail = strings::outcome_line(outcome);
                        ui.horizontal(|ui| {
                            ui.label(txt(&service, 12.0, Weight::Regular, p.text));
                            ui.label(txt(&detail, 12.0, Weight::Regular, p.muted));
                        });
                    }
                }
            }
            false
        } else if part == Part::Footer {
            let mut done = false;
            button_row(ui, |ui| {
                if button(ui, a, strings::check_again(), ButtonKind::Secondary, None).clicked() {
                    recheck = true;
                }
                if button(ui, a, strings::done_button(), ButtonKind::Primary, None).clicked() {
                    done = true;
                }
            });
            done
        } else {
            false
        }
    });
    if recheck {
        state.recheck_reads(cx);
    }
    if closed {
        dialog.password.forget();
        return false;
    }
    true
}

fn draw_ended(ui: &mut Ui, a: &mut Assets, dialog: &mut VoteDialog) -> bool {
    let p = a.p;
    let name = display_name(&dialog.contest);
    let title = strings::name_title(&name);
    let mut close = false;
    let closed = Dialog::titled("vote", "vote", &title, 536.0).show(ui, a, |ui, a, part| {
        if part == Part::Middle {
            ui.spacing_mut().item_spacing.y = 10.0;
            attention_notice(ui, a, strings::contest_ended());
            ui.add(para(
                strings::contest_ended_body(),
                13.0,
                Weight::Regular,
                p.text,
            ));
            ui.add(para(
                strings::choose_another(),
                13.0,
                Weight::Regular,
                p.muted,
            ));
            false
        } else if part == Part::Footer {
            button_row(ui, |ui| {
                if button(ui, a, strings::close(), ButtonKind::Primary, None).clicked() {
                    close = true;
                }
            });
            close
        } else {
            false
        }
    });
    if closed || close {
        dialog.password.forget();
        return false;
    }
    true
}

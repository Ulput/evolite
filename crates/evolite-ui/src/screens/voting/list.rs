//! N6–N9: the list of open contested names with the filter, search and the reading states.

use super::strings;
use super::{
    ContestState, ContestSummary, Filter, Voting, by_deadline, contest_state, display_name,
    is_nodes_loading,
};
use crate::components::{
    Assets, ButtonKind, FieldKind, attention_color, back_link, button, card, divider,
    notice_with_action, page_header, para, pill, text_field, txt, word_chip,
};
use crate::context::Ctx;
use crate::theme::{Palette, Weight};
use egui::{Align, Layout, Margin, Sense, Ui, UiBuilder, vec2};
use evolite_api::voting::Contest;

fn header(ui: &mut Ui, a: &mut Assets) -> bool {
    let p = a.p;
    if back_link(ui, a, strings::place_masternodes()).clicked() {
        return false;
    }
    page_header(ui, a, strings::title(), None, |_, _| {});
    ui.add_space(4.0);
    ui.add(para(strings::lead(), 13.0, Weight::Regular, p.muted).line_height(18.0));
    ui.add_space(12.0);
    true
}

fn reading_or_error(ui: &mut Ui, a: &mut Assets, cx: &mut Ctx, state: &mut Voting) -> bool {
    let p = a.p;
    let wallet = cx.wallet();
    if is_nodes_loading(wallet) {
        ui.add(para(
            strings::nodes_loading(),
            15.0,
            Weight::SemiBold,
            p.text,
        ));
        return true;
    }
    if state.contests.is_none() || !state.votes_done {
        ui.add(para(
            strings::reading_contests(),
            15.0,
            Weight::SemiBold,
            p.text,
        ));
        ui.add_space(4.0);
        if state.reading_slow() {
            ui.add(para(strings::no_answer(), 13.0, Weight::Regular, p.muted));
            ui.add_space(12.0);
            if button(ui, a, strings::check_again(), ButtonKind::Primary, None).clicked() {
                state.recheck(cx);
            }
        } else {
            ui.add(para(
                strings::reading_proof(),
                13.0,
                Weight::Regular,
                p.muted,
            ));
            if let Some(left) = state.reading_left() {
                ui.ctx().request_repaint_after(left);
            }
        }
        return true;
    }
    if state.contests_error {
        ui.add(para(
            strings::could_not_read(),
            15.0,
            Weight::SemiBold,
            p.text,
        ));
        ui.add_space(4.0);
        ui.add(para(strings::no_answer(), 13.0, Weight::Regular, p.muted));
        ui.add_space(12.0);
        if button(ui, a, strings::check_again(), ButtonKind::Primary, None).clicked() {
            state.recheck(cx);
        }
        return true;
    }
    false
}

fn filters(
    ui: &mut Ui,
    p: &Palette,
    total: usize,
    needs: usize,
    filter: &mut Filter,
    search: &mut String,
) {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 8.0;
        if pill(ui, p, &strings::all_pill(total), *filter == Filter::All).clicked() {
            *filter = Filter::All;
        }
        if pill(
            ui,
            p,
            &strings::not_all_pill(needs),
            *filter == Filter::NotAllVoted,
        )
        .clicked()
        {
            *filter = Filter::NotAllVoted;
        }
    });
    ui.add_space(8.0);
    crate::a11y::name_next_field(ui, strings::name_hint());
    text_field(
        ui,
        p,
        "voting-search",
        search,
        strings::name_hint(),
        FieldKind::Text,
        |_| {},
    );
    ui.add_space(8.0);
}

fn filter_summaries<'a>(
    summaries: &'a [(Contest, ContestSummary)],
    filter: Filter,
    query: &str,
) -> Vec<&'a (Contest, ContestSummary)> {
    let mut filtered: Vec<&(Contest, ContestSummary)> = summaries
        .iter()
        .filter(|(contest, summary)| {
            let pass_filter = match filter {
                Filter::All => true,
                Filter::NotAllVoted => summary.needs_vote,
            };
            let name = display_name(contest);
            let pass_search = query.is_empty()
                || name.to_lowercase().contains(query)
                || contest.normalized.to_lowercase().contains(query);
            pass_filter && pass_search
        })
        .collect();
    filtered.sort_by(|(a, _), (b, _)| by_deadline(a, b));
    filtered
}

fn draw_rows(
    ui: &mut Ui,
    p: &Palette,
    filtered: &[&(Contest, ContestSummary)],
    now: evolite_api::Timestamp,
    total: usize,
    updated: Option<chrono::DateTime<chrono::Local>>,
    query: &str,
) -> (usize, Option<Contest>) {
    let mut visible_rows = 0usize;
    let mut open_contest = None;
    let filtered_total = filtered.len();
    let footer_line_h = 8.0 + footer_line_height(ui) + ui.spacing().item_spacing.y;
    let updated_reserve = if updated.is_some() {
        footer_line_h
    } else {
        0.0
    };
    let list_height = filtered_total as f32 * 64.0 + filtered_total.saturating_sub(1) as f32;
    let full_height = ui.available_height();
    let reserve_shown = filtered_total < total
        || (filtered_total > 0 && list_height > full_height - updated_reserve - 4.5);
    let mut footer_reserve = updated_reserve + if reserve_shown { footer_line_h } else { 0.0 };
    if footer_reserve > 0.0 {
        footer_reserve += 4.0;
    }
    if !query.is_empty() && filtered.is_empty() {
        ui.add(para(
            strings::no_contest_matches(),
            13.0,
            Weight::Regular,
            p.muted,
        ));
    } else {
        egui::ScrollArea::vertical()
            .auto_shrink(false)
            .max_height((full_height - footer_reserve).max(0.0))
            .show(ui, |ui| {
                card(p, Margin::same(0)).show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 0.0;
                    for (i, (contest, summary)) in filtered.iter().enumerate() {
                        if i > 0 {
                            divider(ui, p);
                        }
                        ui.push_id(&contest.normalized, |ui| {
                            let name = display_name(contest);
                            let (chip, chip_color, bordered) = match &summary.state {
                                ContestState::NotConfirmed(n) => (
                                    strings::votes_not_confirmed(*n as u32),
                                    attention_color(p),
                                    true,
                                ),
                                ContestState::NotVoted => (strings::not_voted(), p.muted, true),
                                ContestState::Differently => {
                                    (strings::nodes_differently(), attention_color(p), true)
                                }
                                ContestState::Voted(v, t) => {
                                    (strings::voted_line(*v, *t), p.text, false)
                                }
                                ContestState::Abstained(n, t) => {
                                    (strings::abstained_line(*n, *t), p.muted, true)
                                }
                            };
                            let meta = contest_meta(contest, now);
                            let accessible = format!(
                                "{}, {}, {}",
                                crate::i18n::spoken(&crate::i18n::own(&name)),
                                crate::i18n::spoken(&meta),
                                crate::i18n::spoken(&chip)
                            );
                            let (rect, resp) = ui.allocate_exact_size(
                                vec2(ui.available_width(), 64.0),
                                Sense::click(),
                            );
                            if rect.intersects(ui.clip_rect()) {
                                visible_rows += 1;
                            }
                            if resp.hovered() || resp.has_focus() {
                                ui.painter().rect_filled(rect, 4, p.raised);
                            }
                            resp.widget_info(|| {
                                egui::WidgetInfo::labeled(
                                    egui::WidgetType::Button,
                                    true,
                                    &accessible,
                                )
                            });
                            let mut child = ui.new_child(
                                UiBuilder::new()
                                    .max_rect(rect.shrink2(vec2(16.0, 10.0)))
                                    .layout(Layout::left_to_right(Align::Center)),
                            );
                            child.style_mut().interaction.selectable_labels = false;
                            child.spacing_mut().item_spacing.x = 12.0;
                            child.vertical(|ui| {
                                ui.spacing_mut().item_spacing.y = 2.0;
                                ui.label(txt(&name, 15.0, Weight::SemiBold, p.text));
                                ui.label(txt(&meta, 12.0, Weight::Regular, p.muted));
                            });
                            child.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                word_chip(ui, p, &chip, chip_color, bordered);
                            });
                            if resp.clicked() {
                                open_contest = Some(contest.clone());
                            }
                        });
                    }
                });
            });
    }
    (visible_rows, open_contest)
}

pub(super) fn draw(ui: &mut Ui, a: &mut Assets, cx: &mut Ctx, state: &mut Voting) {
    let p = a.p;
    if !header(ui, a) {
        state.close();
        return;
    }
    if reading_or_error(ui, a, cx, state) {
        return;
    }
    let wallet = cx.wallet();
    let contests = match &state.contests {
        Some(contests) => contests.clone(),
        None => return,
    };
    let summaries: Vec<(Contest, ContestSummary)> = contests
        .into_iter()
        .map(|contest| {
            let summary = contest_state(wallet, &state.votes, &contest);
            (contest, summary)
        })
        .collect();
    let total = summaries.len();
    let needs = summaries.iter().filter(|(_, s)| s.needs_vote).count();
    let all_voted = total > 0 && summaries.iter().all(|(_, s)| !s.needs_vote);
    let partial = state.contests_partial;
    let updated = state.updated;
    let mut filter = state.filter;
    let mut search = state.search.clone();
    let mut recheck_clicked = false;
    let mut show_all = false;

    if partial {
        let clicked = notice_with_action(
            ui,
            a,
            "warning",
            attention_color(&p),
            strings::partial_contests(),
            strings::check_again(),
        );
        if clicked {
            recheck_clicked = true;
        }
        ui.add_space(10.0);
    }

    if total == 0 {
        ui.add(para(
            strings::no_open_contests(),
            15.0,
            Weight::SemiBold,
            p.text,
        ));
        if let Some(updated) = updated {
            ui.add_space(12.0);
            let line = strings::updated_line(&updated.format("%H:%M").to_string());
            ui.add(para(&line, 12.0, Weight::Regular, p.muted));
        }
        if recheck_clicked {
            state.recheck(cx);
        }
        return;
    }

    filters(ui, &p, total, needs, &mut filter, &mut search);

    let query = search.trim().to_lowercase();
    let filtered = filter_summaries(&summaries, filter, &query);

    if filter == Filter::NotAllVoted && all_voted && filtered.is_empty() && query.is_empty() {
        ui.add_space(8.0);
        ui.add(para(strings::all_voted(), 15.0, Weight::SemiBold, p.text));
        ui.add_space(4.0);
        ui.add(para(
            strings::no_contests_left(),
            13.0,
            Weight::Regular,
            p.muted,
        ));
        ui.add_space(12.0);
        if button(
            ui,
            a,
            strings::show_all_contests(),
            ButtonKind::Secondary,
            None,
        )
        .clicked()
        {
            show_all = true;
        }
        if recheck_clicked {
            state.recheck(cx);
        }
        state.search = search;
        state.filter = filter;
        if show_all {
            state.filter = Filter::All;
        }
        return;
    }

    let filtered_total = filtered.len();
    let now = cx.now.timestamp();
    let (visible_rows, open_contest) = draw_rows(ui, &p, &filtered, now, total, updated, &query);

    let shown_rows = if filtered_total < total {
        filtered_total
    } else {
        visible_rows
    };
    if shown_rows > 0 && shown_rows < total {
        ui.add_space(8.0);
        let line = strings::shown_line(shown_rows, total);
        ui.add(para(&line, 12.0, Weight::Regular, p.muted));
    }
    if let Some(updated) = updated {
        ui.add_space(8.0);
        let line = strings::updated_line(&updated.format("%H:%M").to_string());
        ui.add(para(&line, 12.0, Weight::Regular, p.muted));
    }
    if recheck_clicked {
        state.recheck(cx);
    }
    state.search = search;
    state.filter = filter;
    if show_all {
        state.filter = Filter::All;
    }
    if let Some(contest) = open_contest {
        state.open_dialog(contest, cx);
    }
}

fn footer_line_height(ui: &Ui) -> f32 {
    crate::components::ids_galley(
        ui.painter(),
        "Ag",
        crate::theme::sans(12.0, Weight::Regular),
        egui::Color32::WHITE,
        f32::INFINITY,
    )
    .size()
    .y
}

fn contest_meta(contest: &Contest, now: evolite_api::Timestamp) -> String {
    let contenders = strings::contender_count(contest.contenders.len());
    let max_votes = contest
        .contenders
        .iter()
        .fold(0u32, |top, c| top.max(c.votes));
    let leaders = contest
        .contenders
        .iter()
        .filter(|c| c.votes == max_votes && max_votes > 0)
        .count();
    let summary = if contest.locked > max_votes {
        strings::lock_votes(contest.locked)
    } else if max_votes > 0 && leaders > 1 {
        strings::tie(max_votes)
    } else if max_votes > 0 {
        strings::leader(max_votes)
    } else if contest.locked > 0 {
        strings::lock_votes(contest.locked)
    } else {
        strings::no_votes_yet()
    };
    let details = format!("{contenders} · {summary}");
    match contest.ends_at {
        Some(ends_at) => format!("{} · {details}", strings::time_left(ends_at, now)),
        None => details,
    }
}

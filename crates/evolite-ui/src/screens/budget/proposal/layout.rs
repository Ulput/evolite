//! Responsive budget page primitives. Headers and actions stay outside the scroll area.
pub(super) use super::super::details::untrusted_text;
use super::super::view::paragraph;
use super::labels;
use crate::components::{
    Assets, ButtonKind, button_enabled, button_width, card, fade_up, more_below, para,
};
use crate::theme::{Palette, Weight, mono};
use crate::{format, i18n};
use egui::{Align, Layout, Margin, ScrollArea, Ui, vec2};
use evolite_api::{CoreBudget, Duffs, ProposalSubmitTransport};

pub(super) fn compact(ui: &Ui) -> bool {
    ui.ctx().content_rect().width() < 960.0 || ui.ctx().content_rect().height() <= 520.0
}

pub(super) fn header(ui: &mut Ui, p: &Palette, title: &str, step: &str, budget: &CoreBudget) {
    let small = compact(ui);
    ui.horizontal_top(|ui| {
        let w = ui.available_width();
        ui.allocate_ui(vec2(w * 0.57, 0.0), |ui| {
            paragraph(
                ui,
                title,
                if small { 22.0 } else { 26.0 },
                Weight::Bold,
                p.text,
            );
        });
        ui.with_layout(Layout::top_down(Align::Max), |ui| {
            ui.spacing_mut().item_spacing.y = 3.0;
            if !step.is_empty() {
                paragraph(
                    ui,
                    step,
                    if small { 11.0 } else { 12.0 },
                    Weight::Medium,
                    p.muted,
                );
            }
            if let Some(clock) = budget.clock {
                muted(
                    ui,
                    p,
                    &labels::superblock(crate::text::date_long(clock.eta)),
                );
            }
        });
    });
    ui.add_space(if small { 8.0 } else { 28.0 });
}

pub(super) fn body(ui: &mut Ui, p: &Palette, id: &str, content: impl FnOnce(&mut Ui)) -> bool {
    let small = compact(ui);
    let footer = if small { 78.0 } else { 88.0 };
    let height = (ui.available_height() - footer).max(40.0);
    let shown = ui
        .scope(|ui| {
            ui.spacing_mut().scroll.bar_width = 4.0;
            ScrollArea::vertical()
                .id_salt(id)
                .max_height(height)
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = if small { 6.0 } else { 10.0 };
                    content(ui)
                })
        })
        .inner;
    let more = more_below(&shown);
    if more {
        fade_up(ui, shown.inner_rect, p.bg, 18.0);
        ui.horizontal(|ui| {
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                muted(ui, p, tr!("More below"));
            });
        });
    }
    ui.add_space(if small { 8.0 } else { 12.0 });
    !more
}

pub(super) fn panel<R>(ui: &mut Ui, p: &Palette, content: impl FnOnce(&mut Ui) -> R) -> R {
    let pad = if compact(ui) { 13 } else { 20 };
    card(p, Margin::same(pad))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            content(ui)
        })
        .inner
}

/// Call one closure twice so a pair of columns can share mutable form state.
pub(super) fn split(ui: &mut Ui, ratio: f32, mut content: impl FnMut(&mut Ui, bool)) {
    let w = ui.available_width();
    if w < 500.0 {
        content(ui, true);
        content(ui, false);
        return;
    }
    let gap = if compact(ui) { 12.0 } else { 22.0 };
    let first = ((w - gap) * ratio).round();
    ui.horizontal_top(|ui| {
        ui.spacing_mut().item_spacing.x = gap;
        for (is_first, width) in [(true, first), (false, w - gap - first)] {
            ui.allocate_ui_with_layout(vec2(width, 0.0), Layout::top_down(Align::Min), |ui| {
                ui.set_width(width);
                ui.spacing_mut().item_spacing.x = 8.0;
                content(ui, is_first);
            });
        }
    });
}

pub(super) fn heading(ui: &mut Ui, p: &Palette, text: &str) {
    let size = if compact(ui) { 13.0 } else { 15.0 };
    paragraph(ui, text, size, Weight::SemiBold, p.text);
}

pub(super) fn muted(ui: &mut Ui, p: &Palette, text: &str) {
    let size = if compact(ui) { 11.0 } else { 12.0 };
    paragraph(ui, text, size, Weight::Regular, p.muted);
}

pub(super) fn line(ui: &mut Ui, p: &Palette, text: &str) {
    let size = if compact(ui) { 12.0 } else { 13.0 };
    paragraph(ui, text, size, Weight::Regular, p.text);
}

pub(super) fn danger(ui: &mut Ui, p: &Palette, text: &str) {
    let size = if compact(ui) { 11.0 } else { 12.0 };
    paragraph(ui, text, size, Weight::Medium, p.danger);
}

pub(super) fn technical(ui: &mut Ui, p: &Palette, value: &str) {
    ui.add(
        para(&untrusted_text(value), 11.0, Weight::Regular, p.text)
            .font(mono(11.0, Weight::Regular)),
    );
}

pub(super) fn row(ui: &mut Ui, p: &Palette, label: &str, value: &str) {
    let w = ui.available_width();
    let size = if compact(ui) { 11.0 } else { 12.0 };
    let label_w =
        crate::components::text_width(ui, label, crate::theme::sans(size, Weight::Regular));
    if w * 0.37 < label_w {
        muted(ui, p, label);
        line(ui, p, value);
        return;
    }
    ui.horizontal_top(|ui| {
        ui.allocate_ui(vec2(w * 0.37, 0.0), |ui| muted(ui, p, label));
        ui.vertical(|ui| line(ui, p, value));
    });
}

pub(super) fn action(ui: &mut Ui, a: &mut Assets, label: &str, enabled: bool) -> bool {
    let width = ui.available_width();
    button_enabled(ui, a, label, ButtonKind::Secondary, Some(width), enabled).clicked()
}

pub(super) fn link(ui: &mut Ui, a: &mut Assets, label: &str) -> bool {
    button_enabled(ui, a, label, ButtonKind::Ghost, None, true).clicked()
}

pub(super) enum Press {
    None,
    Back,
    Proceed,
}

pub(super) fn footer(ui: &mut Ui, a: &mut Assets, back: &str, next: &str, enabled: bool) -> Press {
    footer_with_note(ui, a, back, "", next, enabled)
}

pub(super) fn footer_with_note(
    ui: &mut Ui,
    a: &mut Assets,
    back: &str,
    note: &str,
    next: &str,
    enabled: bool,
) -> Press {
    let mut pressed = Press::None;
    ui.horizontal(|ui| {
        if link(ui, a, back) {
            pressed = Press::Back;
        }
        if !next.is_empty() {
            let w = button_width(ui, next).max(150.0).min(ui.available_width());
            if !note.is_empty() {
                let width = (ui.available_width() - w - ui.spacing().item_spacing.x).max(0.0);
                ui.allocate_ui(vec2(width, 0.0), |ui| muted(ui, &a.p, note));
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if button_enabled(ui, a, next, ButtonKind::Primary, Some(w), enabled).clicked() {
                    pressed = Press::Proceed;
                }
            });
        }
    });
    pressed
}

pub(super) fn dash(amount: Duffs) -> String {
    format!("{} DASH", format::dash_field_text(amount))
}

pub(super) fn payments(amount: Duffs, count: u32) -> String {
    format!(
        tr!("{amount} a month × {count}"),
        amount = i18n::own(&dash(amount)),
        count = count
    )
}

pub(super) fn transport(mode: ProposalSubmitTransport) -> &'static str {
    match mode {
        ProposalSubmitTransport::P2p => labels::P2P,
        ProposalSubmitTransport::Rpc => labels::CONNECTED_CORE_NODE_RPC,
        ProposalSubmitTransport::Auto => tr!("Automatic"),
    }
}

pub(super) fn warning(ui: &mut Ui, p: &Palette) {
    line(ui, p, labels::DEPOSIT_WARNING);
}

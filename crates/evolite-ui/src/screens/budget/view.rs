//! Shared responsive geometry. Only the body scrolls, so both actions stay in reach.

use super::{labels, strings};
use crate::components::{Assets, card, fade_up, more_below, named, para};
use crate::theme::{Palette, Weight};
use egui::{Align, Color32, Layout, Margin, ScrollArea, Ui, WidgetType};
use evolite_api::Network;
use evolite_api::budget::{BudgetProposal, CoreBudget};

pub(super) fn compact(ui: &Ui) -> bool {
    ui.ctx().content_rect().height() <= 520.0
}

/// The marker under the demo budget screen: the proposals are examples, not a real wallet.
pub(super) fn demo_marker(ui: &mut Ui, p: &Palette, network: Network) {
    let network = match network {
        Network::Testnet => tr!("Testnet"),
        Network::Mainnet => tr!("Mainnet"),
    };
    let text = format!(tr!("{} · example"), crate::i18n::own(network));
    ui.with_layout(Layout::top_down(Align::Max), |ui| {
        paragraph(ui, &text, 11.0, Weight::Regular, p.muted);
    });
}

pub(super) fn header(ui: &mut Ui, a: &mut Assets, budget: &CoreBudget, title: &str) {
    let small = compact(ui);
    ui.horizontal_top(|ui| {
        let w = ui.available_width();
        ui.allocate_ui(egui::vec2(w * 0.6, 0.0), |ui| {
            ui.add(para(
                title,
                if small { 22.0 } else { 26.0 },
                Weight::Bold,
                a.p.text,
            ));
        });
        if let Some(clock) = budget.clock {
            let when = crate::i18n::own(&crate::text::date_long(clock.eta));
            let date = labels::superblock(&when);
            ui.with_layout(egui::Layout::top_down(egui::Align::Max), |ui| {
                ui.add_space(if small { 5.0 } else { 9.0 });
                hint(ui, &a.p, &date);
            });
        }
    });
    ui.add_space(if small { 8.0 } else { 24.0 });
}

pub(super) fn subject(ui: &mut Ui, p: &Palette, proposal: &BudgetProposal) {
    let name = super::details::untrusted_text(&proposal.name);
    pair(ui, p, &name, &strings::payments(proposal));
    ui.add_space(if compact(ui) { 6.0 } else { 18.0 });
}

pub(super) fn panel<R>(ui: &mut Ui, p: &Palette, body: impl FnOnce(&mut Ui) -> R) -> R {
    let margin = if compact(ui) { 12 } else { 21 };
    card(p, Margin::same(margin))
        .show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = if compact(ui) { 6.0 } else { 10.0 };
            body(ui)
        })
        .inner
}

pub(super) fn paragraph(ui: &mut Ui, text: &str, size: f32, weight: Weight, color: Color32) {
    let response = ui.add(para(text, size, weight, color));
    if crate::i18n::rtl() {
        // A single Arabic line is painted in visual order. Screen readers need
        // the original reading order even when the paragraph did not wrap.
        named(&response, WidgetType::Label, ui.is_enabled(), text);
    }
}

pub(super) fn heading(ui: &mut Ui, p: &Palette, text: &str) {
    let size = if compact(ui) { 13.0 } else { 16.0 };
    paragraph(ui, text, size, Weight::SemiBold, p.text);
}

pub(super) fn line(ui: &mut Ui, p: &Palette, text: &str) {
    let size = if compact(ui) { 12.0 } else { 14.0 };
    paragraph(ui, text, size, Weight::Regular, p.text);
}

pub(super) fn hint(ui: &mut Ui, p: &Palette, text: &str) {
    let size = if compact(ui) { 11.0 } else { 13.0 };
    paragraph(ui, text, size, Weight::Regular, p.muted);
}

pub(super) fn pair(ui: &mut Ui, p: &Palette, main: &str, meta: &str) {
    let size = if compact(ui) { 13.0 } else { 16.0 };
    let secondary = if compact(ui) { 11.0 } else { 13.0 };
    let width =
        crate::components::text_width(ui, meta, crate::theme::sans(secondary, Weight::Regular));
    let available = ui.available_width();
    if width > available * 0.52 {
        heading(ui, p, main);
        hint(ui, p, meta);
        return;
    }
    ui.horizontal_top(|ui| {
        let rest = (available - width - 18.0).max(0.0);
        ui.allocate_ui(egui::vec2(rest, 0.0), |ui| {
            ui.add(para(main, size, Weight::SemiBold, p.text));
        });
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Min), |ui| {
            hint(ui, p, meta);
        });
    });
}

pub(super) fn inset(ui: &mut Ui, p: &Palette, title: &str, text: &str) {
    let inset = if compact(ui) { 8 } else { 13 };
    card(p, Margin::same(inset))
        .fill(p.bg)
        .corner_radius(12)
        .show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 4.0;
            ui.add(para(
                title,
                if compact(ui) { 12.0 } else { 13.0 },
                Weight::SemiBold,
                p.text,
            ));
            hint(ui, p, text);
        });
}

/// True if the end of the disclosure is in view.
pub(super) fn scroll(
    ui: &mut Ui,
    a: &mut Assets,
    id: &str,
    footer: bool,
    draw: impl FnOnce(&mut Ui, &mut Assets),
) -> bool {
    let p = a.p;
    let room = (ui.available_height() - if footer { 84.0 } else { 24.0 }).max(48.0);
    let shown = ui
        .scope(|ui| {
            ui.spacing_mut().scroll.bar_width = 4.0;
            ScrollArea::vertical()
                .id_salt(id)
                .auto_shrink([false, true])
                .max_height(room)
                .show(ui, |ui| {
                    ui.set_min_width(ui.available_width());
                    draw(ui, a);
                })
        })
        .inner;
    let more = more_below(&shown);
    if more {
        fade_up(ui, shown.inner_rect, p.bg, 18.0);
        ui.horizontal(|ui| {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.add(a.icons.icon("chevron-down", p.muted, &p, 12.0));
                let hint = crate::i18n::own(&strings::say(labels::MORE_BELOW));
                ui.add(para(&hint, 11.0, Weight::Regular, p.muted));
            });
        });
    }
    if footer {
        ui.add_space(if compact(ui) { 6.0 } else { 16.0 });
    }
    !more
}

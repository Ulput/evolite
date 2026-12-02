//! 01 · Welcome: the logo, the motto and the three ways in.

use super::{Screen, txt};
use crate::components::{Assets, ButtonKind, button};
use crate::context::Ctx;
use crate::icons::Logo;
use crate::theme::Weight;
use egui::{Align, Layout, Ui, vec2};

/// 01 · Welcome: everything centred, column 440, gap 28.
pub fn welcome(
    ui: &mut Ui,
    a: &mut Assets,
    cx: &mut Ctx,
    settings: &mut super::settings::SettingsState,
    other_wallets: usize,
    // `--screen first-run-mode`: the demo's wallets not counted (a first run has none).
    first_run: bool,
) {
    let p = a.p;
    let low = low_window(ui);
    let adding = cx.snap.adding_wallet;
    // FEAT-0050 UC-1: the very first run asks the mode first.
    let wallets = if first_run { 0 } else { cx.snap.wallets.len() };
    if super::onboarding::mode::to_ask(settings, wallets, other_wallets, adding) {
        super::onboarding::mode::ask(ui, a, settings, cx.snap.network);
        return;
    }
    // An empty network beside one with wallets says where they are (FEAT-0037 AC-A2, L2m);
    // the very first run, with none anywhere, says nothing.
    let elsewhere = !adding && cx.snap.wallets.is_empty() && other_wallets > 0;
    // Below 640 px with that line (the designer's L2mS): the words 520 wide and 12 apart, so the
    // three buttons stay in sight.
    let tight = low && elsewhere;
    let column = if tight { 520.0 } else { 440.0 };
    // Below 640 px high the logo is compact (BUG-140).
    let content_h = if low {
        536.0 - (119.0 - COMPACT_LOGO)
    } else {
        536.0
    };
    // Figma 31: another wallet beside the ones here. Its top bar (`App`: «‹ Back to …», the
    // logo, the network) floats over the window's top: the screen starts under it and never
    // scrolls under it. In a low window the title was drawn under the bar's logo (BUG-149).
    if adding {
        let bar_bottom = ui.ctx().content_rect().top() + ADDING_BAR;
        ui.add_space((bar_bottom - ui.cursor().top()).max(0.0));
    }
    // A window too low for the screen scrolls it (BUG-138, as the unlock screen, BUG-127): the
    // third button and the foot stay within reach. Centred in the window's height when it fits.
    let room = ui.available_height();
    let shown = egui::ScrollArea::vertical()
        .id_salt("welcome-screen")
        .auto_shrink([false, false])
        .show(ui, |ui| {
    let top = if low { LOW_TOP } else { ((room - content_h) / 2.0).max(24.0) };
    ui.add_space(top);
    let content = ui.vertical_centered(|ui| {
        ui.spacing_mut().item_spacing.y = if tight { 12.0 } else { 28.0 };
        // The top bar has the logo and the network already, so neither is repeated here
        // (designer review №23).
        if !adding {
            login_logo(ui, a, low, 119.0);
        }
        let (title, lead) = if adding {
            let names: Vec<String> = cx
                .snap
                .wallets
                .iter()
                .map(|w| format!("«{}»", crate::i18n::own(&w.name)))
                .collect();
            let stay = match names.len() {
                0 => String::new(),
                1 => format!(tr!(" {} stays — switch in the menu on the left."), names[0]),
                n => format!(
                    tr!(" {} and {} stay — switch between them in the menu on the left."),
                    names[..n - 1].join(", "),
                    names[n - 1]
                ),
            };
            (
                tr!("A new wallet on this computer").to_owned(),
                format!(tr!("It will have its own phrase, password and history.{stay}"), stay = stay),
            )
        } else {
            (
                tr!("Evolution you can verify.").to_owned(),
                tr!("A light wallet for Dash Core and Dash Platform. Only you hold the keys; network data is verified on this computer.").to_owned(),
            )
        };
        ui.label(txt(&title, 20.0, Weight::Medium, p.text));
        ui.allocate_ui(vec2(column, 80.0), |ui| {
            ui.with_layout(Layout::top_down(Align::Center), |ui| {
                ui.label(txt(&lead, 15.0, Weight::Regular, p.muted).line_height(Some(22.5)));
            });
        });
        if elsewhere {
            let line = match cx.snap.network {
                evolite_api::Network::Mainnet => tr!("There are no mainnet wallets on this computer yet. Your testnet wallets are in the network switch at the top."),
                evolite_api::Network::Testnet => tr!("There are no testnet wallets on this computer yet. Your mainnet wallets are in the network switch at the top."),
            };
            ui.allocate_ui(vec2(column, 0.0), |ui| {
                crate::components::notice(ui, a, "info", p.muted, line);
            });
        }
        ui.spacing_mut().item_spacing.y = 10.0;
        ui.add_space(if tight { 0.0 } else { -10.0 });
        use super::onboarding::Flow;
        for (label, kind, flow) in [
            (tr!("Create a wallet"), ButtonKind::Primary, Flow::Create),
            (tr!("Restore from phrase"), ButtonKind::Secondary, Flow::Restore),
            (tr!("Import from DashPay"), ButtonKind::Secondary, Flow::DashPay),
        ] {
            if button(ui, a, label, kind, Some(320.0)).clicked() {
                cx.go(Screen::Onboarding(flow));
            }
        }
        ui.add_space(40.0);
        if adding {
            let footer = format!(tr!("Wallets on this computer: {}"), cx.snap.wallets.len());
            ui.label(txt(&footer, 13.0, Weight::Regular, p.muted));
        } else {
            // The language and the theme can be changed here, before any wallet (BUG-53).
            super::settings::language_and_theme(ui, a, cx.snap.network, settings);
        }
    });
    // Room under the foot when scrolled to the end.
    ui.add_space(24.0);
    content.response.rect.bottom()
        });
    more_below_fade(ui, a, &shown);
    dash_evolution_logo(ui, a, shown.inner);
}

/// Whether the window is low for the login screens (BUG-140): the menu's rule, below 640 px
/// high (FEAT-0036).
pub(crate) fn low_window(ui: &Ui) -> bool {
    super::sidebar::low(ui.ctx().content_rect().height())
}

/// The top room of a login screen in a low window: 24, not centred (BUG-140).
pub(crate) const LOW_TOP: f32 = 24.0;

/// The compact logo's height: the mark's (BUG-140).
pub(crate) const COMPACT_LOGO: f32 = 40.0;

/// The logo at the top of a login screen: stacked at `height`; in a low window compact, the
/// mark 40 with the word beside it in one line (the brand's horizontal lockup), ≈ 60 px less
/// (BUG-140).
pub(crate) fn login_logo(ui: &mut Ui, a: &mut Assets, low: bool, height: f32) -> egui::Response {
    let p = a.p;
    let logo = if low {
        a.icons.logo(Logo::Horizontal, &p, COMPACT_LOGO)
    } else {
        a.icons.logo(Logo::Stacked, &p, height)
    };
    let resp = ui.add(logo);
    #[cfg(test)]
    ui.data_mut(|d| d.insert_temp(egui::Id::new("evolite-login-logo"), (resp.rect, low)));
    resp
}

/// The fade's height at the foot of a login screen with more below (BUG-140, as the menu's and
/// the dialogs').
const LOW_FADE: f32 = 16.0;

/// A fade into the window's colour at the bottom of a login screen while there is more below.
pub(crate) fn more_below_fade<R>(
    ui: &Ui,
    a: &Assets,
    shown: &egui::scroll_area::ScrollAreaOutput<R>,
) {
    let fade = crate::components::more_below(shown)
        .then(|| crate::components::fade_up(ui, shown.inner_rect, a.p.bg, LOW_FADE));
    #[cfg(test)]
    ui.data_mut(|d| d.insert_temp(egui::Id::new("evolite-login-fade"), fade));
    #[cfg(not(test))]
    let _ = fade;
}

/// How far down the window the add-wallet top bar reaches (`App`: the logo at 18, 28 high; the
/// back link at 22), with room under it (BUG-149).
pub(crate) const ADDING_BAR: f32 = 62.0;

/// The Dash Evolution logo, alone and centred at the foot of the welcome and unlock screens:
/// the network the wallet stands on, under its own logo, never in the way. 40 px high (≈ 96
/// wide: its "Dash Evolution" lettering stays readable), 28 px from the bottom; left out when
/// the window is too low for it, under the screen's content that ends at `content_bottom`.
pub(crate) fn dash_evolution_logo(ui: &mut Ui, a: &mut Assets, content_bottom: f32) {
    let p = a.p;
    let area = ui.max_rect();
    let height = 40.0;
    let logo = a.icons.dash_evolution(&p, height);
    let size = logo.size().unwrap_or(vec2(height * 2.4, height));
    let bottom = area.bottom() - 28.0;
    // Below what the screen drew, with room to spare.
    if bottom - height < content_bottom + 16.0 {
        return;
    }
    let rect =
        egui::Rect::from_center_size(egui::pos2(area.center().x, bottom - height / 2.0), size);
    logo.paint_at(ui, rect);
    let resp = ui.interact(rect, ui.id().with("dash-evolution"), egui::Sense::hover());
    crate::components::named(&resp, egui::WidgetType::Image, true, "Dash Evolution");
}

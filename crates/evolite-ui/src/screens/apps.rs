//! 10 · Apps (FEAT-0023 round 4, L1/L2): the apps signed in as the identity by App Connect v2,
//! each with what it may do, how much of its limit is spent and until when; «Renew» and
//! «Disconnect»; the disconnected ones below with «Remove from the list». How much is left
//! comes from Platform (R-3): asked once a visit.

use super::app_requests::{self, AppRequests, app_label};
use super::connect2::{self, binding_title};
use super::txt;
use crate::components::{
    Assets, ButtonKind, attention_color, button, button_enabled, card, inner, notice,
    notice_closable, page_header, paint_letter_box,
};
use crate::context::Ctx;
use crate::text;
use crate::theme::Weight;
use egui::{CornerRadius, Margin, Sense, Stroke, Ui, vec2};
use evolite_api::{ConnectedApp, SessionKey, SessionKeyState, Timestamp};

/// An example link, so the request can be seen without a real app (the demo).
#[cfg(demo_core)]
const EXAMPLE: &str = "dashpay://connect?v=2&n=t&r=AQ";

/// Where a connection stands, by its keys (the design's table).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AppState {
    Active,
    /// A key's budget is used up: the app can write nothing more.
    UsedUp,
    /// The primary key's end has passed.
    Expired(Timestamp),
    Disconnected,
}

pub fn state_of(app: &ConnectedApp) -> AppState {
    if app.disconnected_at.is_some() {
        return AppState::Disconnected;
    }
    if app.session.iter().any(|k| k.remaining == Some(0)) {
        return AppState::UsedUp;
    }
    match app.session.first() {
        Some(k) if k.state == SessionKeyState::Expired => AppState::Expired(k.expires_at),
        _ => AppState::Active,
    }
}

/// How often an open «Apps» asks for the budgets again, seconds (BUG-147).
const BUDGETS_AGAIN: f64 = 30.0;

/// Whether an app's budgets are asked for now: not yet in this visit, or [`BUDGETS_AGAIN`] ago.
fn budgets_due(asked: Option<f64>, time: f64) -> bool {
    asked.is_none_or(|at| time - at >= BUDGETS_AGAIN)
}

/// «Spent X of Y · until Z» of a key; until Platform was asked in this run, «checking» instead
/// of X: never a 0 that is not one (BUG-147).
fn spent_line(key: &SessionKey, now: chrono::DateTime<chrono::Local>) -> String {
    let limit = format!(
        "{} {}",
        crate::format::short_number(key.budget),
        crate::format::unit_name()
    );
    // Already in the language: kept whole (`own`), or a date with words of its own («18 de feb
    // de 2027») takes the line apart and leaves it half English (BUG-250, B3).
    let limit = crate::i18n::own(&limit);
    let until = crate::i18n::own(&text::date_short(key.expires_at, now));
    // BUG-302: after a renewal what the earlier keys spent stays on the card, apart from this
    // key's limit.
    // Not known (the read before the renewal failed): said so, never as 0 (§8d).
    let spent = key
        .remaining
        .map(|left| crate::format::short_number(key.budget - left));
    match (spent, key.spent_before) {
        (Some(spent), Some(0)) => format!(tr!("Spent {} of {} · until {}"), spent, limit, until),
        (Some(spent), Some(earlier)) => format!(
            tr!("Spent {} of {} · until {} · {} by the earlier keys"),
            spent,
            limit,
            until,
            crate::format::short_number(earlier)
        ),
        (Some(spent), None) => format!(
            tr!("Spent {} of {} · until {} · by the earlier keys: not known"),
            spent, limit, until
        ),
        (None, Some(0)) => format!(tr!("Spent: checking… of {} · until {}"), limit, until),
        (None, Some(earlier)) => format!(
            tr!("Spent: checking… of {} · until {} · {} by the earlier keys"),
            limit,
            until,
            crate::format::short_number(earlier)
        ),
        (None, None) => format!(
            tr!("Spent: checking… of {} · until {} · by the earlier keys: not known"),
            limit, until
        ),
    }
}

/// The spent part of a key's budget, 0 until read.
fn spent_fraction(key: &SessionKey) -> f32 {
    match key.remaining {
        Some(left) if key.budget > 0 => (key.budget - left) as f32 / key.budget as f32,
        _ => 0.0,
    }
}

/// A 4 px bar in `color` (the design: text when active, accent when used up, muted after).
fn bar(ui: &mut Ui, track: egui::Color32, color: egui::Color32, fraction: f32) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 4.0), Sense::hover());
    ui.painter().rect_filled(rect, CornerRadius::same(2), track);
    let mut done = rect;
    done.set_width(rect.width() * fraction.clamp(0.0, 1.0));
    ui.painter().rect_filled(done, CornerRadius::same(2), color);
}

/// A state chip: quiet for «Active» and «Disconnected», an accent border otherwise; never red.
fn state_chip(ui: &mut Ui, a: &mut Assets, state: AppState, now: chrono::DateTime<chrono::Local>) {
    let p = a.p;
    let (icon, words, accent) = match state {
        AppState::Active => ("check", crate::i18n::t(tr!("Active")).into_owned(), false),
        AppState::UsedUp => (
            "warning",
            crate::i18n::t(tr!("Limit used up")).into_owned(),
            true,
        ),
        AppState::Expired(at) => (
            "calendar",
            format!(tr!("Expired on {}"), text::date_short(at, now)),
            true,
        ),
        AppState::Disconnected => (
            "close",
            crate::i18n::t(tr!("Disconnected")).into_owned(),
            false,
        ),
    };
    let color = if accent { attention_color(&p) } else { p.muted };
    egui::Frame::new()
        .fill(if accent { p.surface } else { p.raised })
        .stroke(Stroke::new(if accent { 1.0 } else { 0.0 }, color))
        .corner_radius(CornerRadius::same(10))
        .inner_margin(Margin::symmetric(10, 4))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                // The card's row runs right to left, and so does this one inside it: the words
                // go in first there, so that the icon stands before them, as in every status
                // (the designer's r4 note 2).
                let image = a.icons.icon(icon, color, &p, 14.0);
                let words = txt(&words, 12.0, Weight::Medium, color);
                if ui.layout().prefer_right_to_left() {
                    ui.label(words);
                    ui.add(image);
                } else {
                    ui.add(image);
                    ui.label(words);
                }
            });
        });
}

/// What one card asks for.
#[derive(Default)]
struct CardAnswer {
    renew: bool,
    disconnect: bool,
    remove: bool,
}

/// One app's card (L1; L2 when disconnected).
fn app_card(
    ui: &mut Ui,
    a: &mut Assets,
    app: &ConnectedApp,
    who: &str,
    now: chrono::DateTime<chrono::Local>,
) -> CardAnswer {
    let p = a.p;
    let state = state_of(app);
    let label = if app.label.is_empty() {
        app_label(&app.name)
    } else {
        app.label.clone()
    };
    let mut answer = CardAnswer::default();
    let total = ui.available_width();
    card(&p, Margin::same(20)).show(ui, |ui| {
        ui.set_width(inner(total, 20));
        ui.spacing_mut().item_spacing.y = 10.0;
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 12.0;
            let (logo, _) = ui.allocate_exact_size(vec2(40.0, 40.0), Sense::hover());
            paint_letter_box(ui, &p, logo, &label);
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 2.0;
                ui.label(txt(&label, 15.0, Weight::SemiBold, p.text));
                let under = match app.disconnected_at {
                    Some(at) => format!(
                        tr!("disconnected on {} · the keys on the identity are disabled"),
                        text::date_short(at, now)
                    ),
                    None => {
                        // FEAT-0051 R-5: the contract whole when the line has room for it.
                        let room = ui.available_width() - 140.0;
                        let font = crate::theme::sans(12.0, crate::theme::Weight::Regular);
                        let id = crate::components::fit_id(&app.id, &|s: &str| {
                            let line = format!(
                                "{} · {} · {}",
                                crate::i18n::t(tr!("what the app calls itself")),
                                crate::i18n::t(&format!(tr!("contract {}"), s)),
                                who
                            );
                            crate::components::text_width(ui, &line, font.clone()) <= room
                        });
                        let contract = format!(tr!("contract {}"), id);
                        format!(
                            "{} · {} · {}",
                            crate::i18n::t(tr!("what the app calls itself")),
                            crate::i18n::t(&contract),
                            who
                        )
                    }
                };
                ui.label(txt(&under, 12.0, Weight::Regular, p.muted));
            });
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                state_chip(ui, a, state, now);
            });
        });
        if state != AppState::Disconnected {
            for key in &app.session {
                ui.horizontal(|ui| {
                    ui.label(txt(
                        &binding_title(&key.binding, &label),
                        13.0,
                        Weight::Regular,
                        p.text,
                    ));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.label(txt(&spent_line(key, now), 12.0, Weight::Regular, p.muted));
                    });
                });
                let color = match state {
                    AppState::UsedUp => attention_color(&p),
                    AppState::Expired(_) => p.muted,
                    _ => p.text,
                };
                bar(ui, p.line, color, spent_fraction(key));
            }
            if state == AppState::UsedUp {
                notice(
                    ui,
                    a,
                    "info",
                    p.muted,
                    tr!("The app can no longer write anything in your name. Renew the connection to set a new limit."),
                );
            }
        }
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 12.0;
            match state {
                AppState::Disconnected => {
                    if button(ui, a, tr!("Remove from the list"), ButtonKind::Ghost, None).clicked()
                    {
                        answer.remove = true;
                    }
                }
                _ => {
                    if button(ui, a, tr!("Renew"), ButtonKind::Secondary, None).clicked() {
                        answer.renew = true;
                    }
                    if button(ui, a, tr!("Disconnect"), ButtonKind::Ghost, None)
                        .on_hover_text(
                            crate::i18n::t(&format!(
                                tr!("{} will no longer be able to sign in as {who}"),
                                label,
                                who = who
                            ))
                            .into_owned(),
                        )
                        .clicked()
                    {
                        answer.disconnect = true;
                    }
                }
            }
        });
    });
    answer
}

#[allow(
    clippy::too_many_lines,
    reason = "kept as one piece when the rule came in (TECH-quality-stage1); split it when it next changes"
)]
pub fn apps(ui: &mut Ui, a: &mut Assets, cx: &mut Ctx, requests: &mut AppRequests) {
    // BUG-262: no identity — its empty state; an app signs in as an identity.
    ui.spacing_mut().item_spacing.y = 22.0;
    if super::no_identity::page(ui, a, cx, tr!("Apps"), super::no_identity::Needs::Apps) {
        return;
    }
    let p = a.p;
    let wallet = cx.wallet();
    let name = wallet.identity.as_ref().and_then(|i| i.name());
    let who = name.map_or_else(|| "identity".to_string(), |n| format!("@{n}"));
    let now = cx.now;
    ui.spacing_mut().item_spacing.y = 22.0;
    // «Scan QR» (UC-4): an app's link goes where «Paste a link» sends it; a picture may also be
    // dropped on the screen.
    let screen = ui.max_rect();
    if !requests.pasting
        && requests.open.is_none()
        && let Some(picture) = crate::qr_scan::dropped(ui.ctx())
    {
        requests.scanner.start(ui.ctx(), picture);
    }
    if let Some(scanned) = requests.scanner.poll() {
        match app_link_from_qr(&scanned) {
            Ok(link) => {
                requests.qr_error = None;
                cx.send(requests.read(link));
            }
            Err(why) => requests.qr_error = why,
        }
    }
    // R-3: what is left comes from Platform, asked on each visit for each connected app and again
    // every [`BUDGETS_AGAIN`] while the screen is open (BUG-147).
    let time = ui.input(|i| i.time);
    let mut connected = false;
    for app in wallet.apps.iter().filter(|a| a.disconnected_at.is_none()) {
        connected = true;
        if budgets_due(requests.budgets_asked.get(&app.id).copied(), time) {
            requests.budgets_asked.insert(app.id.clone(), time);
            cx.send(evolite_api::Command::ReadAppBudgets { id: app.id.clone() });
        }
    }
    if connected {
        ui.ctx()
            .request_repaint_after(std::time::Duration::from_secs_f64(BUDGETS_AGAIN));
    }
    let mut scan_now = false;
    page_header(ui, a, tr!("Apps"), None, |ui, a| {
        let scanning = requests.scanner.busy();
        let scan = button_enabled(ui, a, tr!("Scan QR"), ButtonKind::Primary, None, !scanning);
        crate::components::qr_menu_under(ui, a, "apps", &scan, &mut requests.scanner);
        if button(ui, a, tr!("Paste a link"), ButtonKind::Secondary, None).clicked() {
            requests.start_pasting();
            requests.qr_error = None;
        }
    });
    // BUG-204, BUG-212: the files of this screen that did not read and were set aside.
    crate::screens::set_aside::banners(ui, a, cx, &[evolite_api::LocalFile::ConnectedApps]);
    if let Some(why) = requests.qr_error {
        crate::components::qr_note(ui, a, &crate::components::QrNote::Error(why));
    }
    if !requests.pasting && requests.open.is_none() && crate::qr_scan::dragging_picture(ui.ctx()) {
        crate::components::drop_overlay(ui.ctx(), a, screen);
    }

    let connected: Vec<&ConnectedApp> = wallet
        .apps
        .iter()
        .filter(|a| a.disconnected_at.is_none())
        .collect();
    let disconnected: Vec<&ConnectedApp> = wallet
        .apps
        .iter()
        .filter(|a| a.disconnected_at.is_some())
        .collect();
    // `--screen apps-…` (dev-tools): a dialog of the list open, or the list at its end.
    let mut to_end = false;
    if !wallet.apps.is_empty()
        && let Some(preset) = requests.preset.take()
    {
        let name = |a: &ConnectedApp| a.label.clone();
        match (preset, connected.first(), disconnected.first()) {
            ("renew", Some(app), _) => {
                let line = app.session.first().map(|k| spent_line(k, now));
                requests.renewing = Some((name(app), line.unwrap_or_default()));
            }
            ("disconnect", Some(app), _) => {
                requests.disconnecting = Some((app.id.clone(), name(app)));
            }
            ("remove", _, Some(app)) => requests.removing = Some((app.id.clone(), name(app))),
            ("to-end", ..) => to_end = true,
            _ => {}
        }
    }
    let mut list = egui::ScrollArea::vertical().auto_shrink(false);
    if to_end {
        list = list.vertical_scroll_offset(10_000.0);
    }
    list.show(ui, |ui| {
        ui.spacing_mut().item_spacing.y = 16.0;
        let total = ui.available_width();
        ui.add(
            crate::components::para(
                    tr!("Apps on Dash Platform you allowed to sign in as your identity. Each connection has its own spending limit and period; the app cannot spend more."),
                    14.0,
                    Weight::Regular,
                    p.muted,
                )
                .line_height(21.0),
        );
        // The demo's example: a real app gives a real link.
        #[cfg(demo_core)]
        if cx.snap.demo
            && crate::components::text_action(ui, a, "link", tr!("Show an example")).clicked()
        {
            cx.send(requests.read(EXAMPLE.to_string()));
        }
        if let Some(done) = requests.connected.clone() {
            let answer = notice_closable(ui, a, "confirmed", &done, "", None);
            if answer.closed {
                requests.connected = None;
            }
        }
        if wallet.apps.is_empty() {
            card(&p, Margin::ZERO).show(ui, |ui| {
                ui.set_width(inner(total, 0));
                ui.add_space(32.0);
                // With the next step (designer review №17): the app's link is the way in.
                ui.vertical_centered(|ui| {
                    ui.spacing_mut().item_spacing.y = 12.0;
                    ui.label(txt(tr!("No connected apps"), 14.0, Weight::Regular, p.muted));
                    ui.label(txt(
                        tr!("To connect one, paste the link the app shows."),
                        13.0,
                        Weight::Regular,
                        p.muted,
                    ));
                    if button(ui, a, tr!("Paste a link"), ButtonKind::Secondary, None).clicked() {
                        requests.start_pasting();
                    }
                });
                ui.add_space(32.0);
            });
        }
        for (title, apps) in [
            (format!(tr!("Connected · {}"), connected.len()), &connected),
            (format!(tr!("Disconnected · {}"), disconnected.len()), &disconnected),
        ] {
            if apps.is_empty() {
                continue;
            }
            ui.label(txt(
                &title,
                13.0,
                Weight::SemiBold,
                p.muted,
            ));
            for app in apps.iter() {
                let answer = app_card(ui, a, app, &who, now);
                let label = if app.label.is_empty() {
                    app_label(&app.name)
                } else {
                    app.label.clone()
                };
                if answer.disconnect {
                    // It disables keys and costs credits: asked once more first.
                    requests.disconnecting = Some((app.id.clone(), label.clone()));
                    requests.disconnect_result = None;
                }
                if answer.renew {
                    let line = app
                        .session
                        .first()
                        .map(|k| spent_line(k, now))
                        .unwrap_or_default();
                    requests.renewing = Some((label.clone(), line));
                }
                if answer.remove {
                    requests.removing = Some((app.id.clone(), label));
                }
            }
        }
    });
    if let Some((app, line)) = requests.renewing.clone() {
        let mut closed = false;
        match connect2::renew_how(ui, a, &app, &line, &mut closed) {
            Some(true) => requests.start_pasting(),
            Some(false) => scan_now = true,
            None => {}
        }
        if closed {
            requests.renewing = None;
        }
    }
    if scan_now {
        requests.scanner.open_menu(ui.ctx());
    }
    if let Some((id, app)) = requests.removing.clone() {
        let mut closed = false;
        if connect2::remove_dialog(ui, a, &app, &mut closed) {
            cx.send(evolite_api::Command::ForgetApp { id });
        }
        if closed {
            requests.removing = None;
        }
    }
    app_requests::show(ui, a, cx, requests);
    app_requests::disconnect_dialog(ui, a, cx, requests);
}

/// What a QR brings to «Apps» (UC-4, AC-T8): an app's link, else why not (`None`: the file
/// dialog was closed, nothing to say).
fn app_link_from_qr(scanned: &crate::qr_scan::Scanned) -> Result<String, Option<&'static str>> {
    use crate::qr_scan::{Kind, Scanned};
    match scanned {
        Scanned::Found {
            text,
            kind: Kind::AppLink,
        } => Ok(text.clone()),
        Scanned::Found { .. } | Scanned::NotDash => {
            Err(Some(tr!("This is not a Dash app request")))
        }
        other => Err(crate::components::qr_error(other)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use evolite_api::{AppBinding, CoreError, KeyLevel};

    /// BUG-302: after a renewal the card keeps what the earlier keys spent, beside this key's
    /// limit; none before, nothing more said.
    #[test]
    fn a_renewed_key_says_what_the_earlier_keys_spent() {
        let mut key = SessionKey {
            id: 10,
            level: KeyLevel::High,
            binding: AppBinding::Group { id: "G".into() },
            budget: 1_000_000,
            expires_at: 1_900_000_000,
            state: evolite_api::SessionKeyState::Live,
            remaining: Some(929_404),
            spent_before: Some(0),
        };
        let now = chrono::Local::now();
        assert!(!spent_line(&key, now).contains("earlier"));
        key.spent_before = Some(164_575);
        let line = spent_line(&key, now);
        assert!(line.contains("by the earlier keys"), "{line}");
        key.remaining = None;
        assert!(spent_line(&key, now).contains("by the earlier keys"));
        // BUG-302 r1: not read before the renewal: «not known», never «0».
        key.spent_before = None;
        for remaining in [None, Some(929_404)] {
            key.remaining = remaining;
            let line = spent_line(&key, now);
            assert!(line.contains("by the earlier keys: not known"), "{line}");
            assert!(!line.contains("0 by the earlier"), "{line}");
        }
    }

    #[test]
    fn only_an_app_link_from_a_qr_goes_to_the_core() {
        use crate::qr_scan::{Kind, Scanned};
        let found = |text: &str, kind| Scanned::Found {
            text: text.into(),
            kind,
        };
        assert_eq!(
            app_link_from_qr(&found("dashpay://connect?v=2", Kind::AppLink)),
            Ok("dashpay://connect?v=2".into())
        );
        for other in [
            found("yXk3Tq9mD8vJw2RfL6pN4sB7cH1eZ5aG9f", Kind::Address),
            found("@bob", Kind::Name),
            Scanned::NotDash,
        ] {
            assert_eq!(
                app_link_from_qr(&other),
                Err(Some("This is not a Dash app request"))
            );
        }
        assert_eq!(
            app_link_from_qr(&Scanned::NoQr),
            Err(Some("There is no QR code in the picture"))
        );
        assert_eq!(app_link_from_qr(&Scanned::Cancelled), Err(None));
    }

    fn key(remaining: Option<i64>, state: SessionKeyState) -> SessionKey {
        SessionKey {
            id: 6,
            level: KeyLevel::High,
            binding: AppBinding::Group { id: "G".into() },
            budget: 50_000_000,
            expires_at: 1_000,
            state,
            remaining,
            spent_before: Some(0),
        }
    }

    fn app(session: Vec<SessionKey>, disconnected_at: Option<i64>) -> ConnectedApp {
        ConnectedApp {
            id: "C".into(),
            name: "@yappr".into(),
            label: "Yappr".into(),
            domain: String::new(),
            last_used: 0,
            session,
            disconnected_at,
        }
    }

    /// The design's table: active, used up (any key at 0), expired (the primary key's end),
    /// disconnected first of all.
    #[test]
    fn a_connection_is_active_used_up_expired_or_disconnected() {
        use SessionKeyState::{Expired, Live};
        assert_eq!(
            state_of(&app(vec![key(Some(1), Live)], None)),
            AppState::Active
        );
        assert_eq!(
            state_of(&app(vec![key(None, Live)], None)),
            AppState::Active,
            "not read"
        );
        assert_eq!(
            state_of(&app(vec![key(Some(1), Live), key(Some(0), Live)], None)),
            AppState::UsedUp
        );
        assert_eq!(
            state_of(&app(vec![key(Some(9), Expired)], None)),
            AppState::Expired(1_000)
        );
        assert_eq!(
            state_of(&app(vec![key(Some(0), Live)], Some(5))),
            AppState::Disconnected
        );
    }

    #[test]
    fn spent_is_what_platform_says_is_gone() {
        assert_eq!(
            spent_fraction(&key(Some(48_000_000), SessionKeyState::Live)),
            0.04
        );
        assert_eq!(spent_fraction(&key(None, SessionKeyState::Live)), 0.0);
        assert_eq!(spent_fraction(&key(Some(0), SessionKeyState::Live)), 1.0);
    }

    #[test]
    fn a_disconnect_closes_its_dialog_only_when_done() {
        let mut requests = AppRequests {
            disconnecting: Some(("C".into(), "@yappr".into())),
            ..Default::default()
        };
        // Not asked yet: an answer is someone else's.
        requests.on_disconnected(Some(0), Ok(()));
        assert!(requests.disconnecting.is_some());
        requests
            .disconnect_flow
            .set_stage(crate::components::spend_flow::Stage::Waiting { ask: 0, signed: () });
        requests.on_disconnected(Some(0), Err(CoreError::NotEnough));
        assert!(requests.disconnecting.is_some() && requests.disconnect_result.is_some());
        requests
            .disconnect_flow
            .set_stage(crate::components::spend_flow::Stage::Waiting { ask: 0, signed: () });
        requests.on_disconnected(Some(0), Ok(()));
        assert!(requests.disconnecting.is_none());
    }
}

#[cfg(test)]
mod budgets_due_tests {
    use super::{budgets_due, spent_line};
    use evolite_api::{AppBinding, KeyLevel, SessionKey, SessionKeyState};

    /// BUG-147 AC-T3: a budget not read in this run is «checking», not «Spent 0»; once read,
    /// the limit less what is left.
    #[test]
    fn an_unread_budget_is_checking_not_0() {
        let now = chrono::Local::now();
        let mut key = SessionKey {
            id: 8,
            level: KeyLevel::High,
            binding: AppBinding::Group { id: "G".into() },
            budget: 9_000_000,
            expires_at: now.timestamp() + 86_400,
            state: SessionKeyState::Live,
            remaining: None,
            spent_before: Some(0),
        };
        // The limit and the date are kept whole (`own`, BUG-250): read without their marks.
        let bare = |s: String| s.replace(['\u{2068}', '\u{2069}'], "");
        let unread = bare(spent_line(&key, now));
        assert!(unread.starts_with("Spent: checking… of 0.09"), "{unread}");
        key.remaining = Some(8_000_000);
        let read = bare(spent_line(&key, now));
        assert!(read.starts_with("Spent 0.01 of 0.09"), "{read}");
    }

    /// BUG-147 AC-T1: asked at once on a visit, then not again for 30 s while the screen stays.
    #[test]
    fn an_open_apps_screen_asks_at_most_every_30_s() {
        assert!(budgets_due(None, 12.0));
        assert!(!budgets_due(Some(12.0), 12.5));
        assert!(!budgets_due(Some(12.0), 41.9));
        assert!(budgets_due(Some(12.0), 42.0));
    }
}

//! App Connect v2 on screen (FEAT-0023 round 4, docs/design/app-connect-v2-2026-11-11.md):
//! the request (A1, A1b, renewal R2), the refusals (E1–E3), how renewing works (R1) and
//! removing a disconnected app from the list (D2).
//!
//! One spending limit and one period for the whole connection: the keys share the limit, so
//! the optional ones get what they ask, at most an equal share, and the primary one the rest
//! ([`split`]). The person can only lower what the app asks; the core checks the same limits.

use super::app_requests::{AppRequests, Consent, Pick};
use super::txt;
use crate::components::{
    Assets, ButtonKind, FieldKind, Part, attention_color, button, button_enabled, checkbox,
    dialog_with_footer, kv_row, notice, segmented, text_field,
};
use crate::context::Ctx;
use crate::text;
use crate::theme::{Weight, mono};
use chrono::{DateTime, Local};
use egui::{Frame, Margin, Stroke, Ui};
use evolite_api::{
    AppBinding, AppLinkRefusal, AppRequest, AppRequestKind, ConnectRead, Duffs, EncryptionOffer,
    Renewal, SessionGrant, SessionLimits, SessionOffer, Timestamp,
};

const DAY: Timestamp = 24 * 60 * 60;

/// What the person chose in the request dialog: the limit (a preset or their amount), the
/// period (a preset or their date) and which optional keys stay.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Choice {
    /// Of [`SessionLimits::budget_presets`], or past them: «Your amount».
    pub budget: usize,
    pub amount: String,
    /// Of [`SessionLimits::term_presets_days`], or past them: «Your date».
    pub term: usize,
    pub date: String,
    /// Per asked key; the primary is always kept.
    pub kept: Vec<bool>,
    /// The request these choices are for.
    pub for_request: u64,
}

impl Choice {
    /// What is selected when a request opens: what the app asks for (within the wallet's limits,
    /// as the core offered it), else the wallet's defaults — 5 DASH and 90 days.
    pub fn of(request: &AppRequest, now: Timestamp) -> Self {
        let AppRequestKind::Connect2 {
            sessions,
            limits,
            renews,
            ..
        } = &request.kind;
        let primary = sessions.first();
        // The connection's one limit: what the app asks for all its keys, at most 5 DASH (the
        // architect, round 4; the core offered each within the wallet's limits).
        let budget = match sessions.iter().map(|s| s.budget).sum::<Duffs>() {
            0 => SessionLimits::DEFAULT_BUDGET,
            asked => asked.min(limits.max_budget),
        };
        // BUG-301: a renewal selects the limit the person chose before, when it is less than
        // what the app asks: more only by their own choice.
        let budget = match renews {
            Some(old) if old.limit > 0 => budget.min(old.limit),
            _ => budget,
        };
        let end = primary.map_or(now + SessionLimits::DEFAULT_TERM_DAYS * DAY, |s| {
            s.expires_at
        });
        let (budget, amount) = match limits.budget_presets.iter().position(|&p| p == budget) {
            Some(i) => (i, String::new()),
            None => (
                limits.budget_presets.len(),
                crate::format::input_text(budget),
            ),
        };
        // A period of whole days the app asks is one of the presets when it is within a day.
        let term = limits
            .term_presets_days
            .iter()
            .position(|&d| (now + d * DAY - end).abs() < DAY);
        let (term, date) = match term {
            Some(i) => (i, String::new()),
            None => (limits.term_presets_days.len(), text::date_input(end)),
        };
        Self {
            budget,
            amount,
            term,
            date,
            kept: vec![true; sessions.len()],
            for_request: request.id,
        }
    }

    /// The limit chosen, if it is one the wallet takes.
    pub fn limit(&self, limits: &SessionLimits) -> Option<Duffs> {
        let amount = match limits.budget_presets.get(self.budget) {
            Some(&preset) => preset,
            None => crate::format::parse_amount(&self.amount)?,
        };
        (1..=limits.max_budget).contains(&amount).then_some(amount)
    }

    /// The end chosen (Unix seconds), if it is one the wallet takes: an hour to a year away.
    pub fn end(&self, limits: &SessionLimits, now: Timestamp) -> Option<Timestamp> {
        let end = match limits.term_presets_days.get(self.term) {
            Some(&days) => now + days * DAY,
            None => text::date_from_input(&self.date)?,
        };
        (now + limits.min_term..=now + limits.max_term)
            .contains(&end)
            .then_some(end)
    }
}

/// The kept optional keys' budgets out of `limit` (the architect, round 4): what each asks,
/// while that leaves the primary key something; else all scaled down in proportion to half of
/// `limit`. `None` when even that leaves a key or the primary one with nothing.
pub fn optional_budgets(asks: &[Duffs], limit: Duffs) -> Option<Vec<Duffs>> {
    let asked: Duffs = asks.iter().sum();
    if asked < limit {
        return Some(asks.to_vec());
    }
    let room = limit / 2;
    let scaled: Vec<Duffs> = asks
        .iter()
        .map(|&ask| (ask as i128 * room as i128 / asked.max(1) as i128) as Duffs)
        .collect();
    let given: Duffs = scaled.iter().sum();
    (scaled.iter().all(|&b| b > 0) && limit - given > 0).then_some(scaled)
}

/// The grant for the core: the kept keys share `limit` — the optional ones as
/// [`optional_budgets`] gives them, the primary one the rest — and all end at `end`. Together
/// never more than `limit`, the primary key never nothing, an optional one never more than it
/// asks. `None`: the limit is less than the app needs.
pub fn split(
    sessions: &[SessionOffer],
    kept: &[bool],
    limit: Duffs,
    end: Timestamp,
) -> Option<SessionGrant> {
    let optional: Vec<usize> = (0..sessions.len())
        .filter(|&i| kept[i] && !sessions[i].primary)
        .collect();
    let asks: Vec<Duffs> = optional.iter().map(|&i| sessions[i].budget).collect();
    let budgets = optional_budgets(&asks, limit)?;
    let mut keys: Vec<Option<(Duffs, Timestamp)>> = vec![None; sessions.len()];
    for (&i, &budget) in optional.iter().zip(&budgets) {
        keys[i] = Some((budget, end));
    }
    let primary = sessions.iter().position(|s| s.primary)?;
    let left = limit - budgets.iter().sum::<Duffs>();
    (left > 0).then_some(())?;
    keys[primary] = Some((left, end));
    Some(SessionGrant { keys })
}

/// What an app may do with a key, in the person's words.
pub fn binding_words(binding: &AppBinding, app: &str) -> String {
    match binding {
        AppBinding::Group { .. } | AppBinding::Contract { .. } => {
            format!(tr!("Write to the {} contracts in your name"), app)
        }
        AppBinding::DashPayProfile => tr!("Change your DashPay profile").to_string(),
        AppBinding::DocumentType { name, .. } => {
            format!(tr!("Write {} documents in your name"), name)
        }
    }
}

/// The same, shorter, for the list.
pub fn binding_title(binding: &AppBinding, app: &str) -> String {
    match binding {
        AppBinding::Group { .. } | AppBinding::Contract { .. } => {
            format!(tr!("Write to the {} contracts"), app)
        }
        AppBinding::DashPayProfile => tr!("Change your DashPay profile").to_string(),
        AppBinding::DocumentType { name, .. } => format!(tr!("Write {} documents"), name),
    }
}

/// An encryption key the wallet sends the app (`given`: a new one added, or the identity's own
/// current one): its private key goes to the app, so it is said in the request and in its
/// summary over the password. The icon (a key for the app's own contract, a warning for another
/// one), a title naming which half of the pair and whose contract, and the line under it.
/// `None`: the app gets no key for it.
pub fn key_words(
    enc: &EncryptionOffer,
    app_id: &str,
    app: &str,
) -> Option<(&'static str, String, String)> {
    if !enc.given {
        return None;
    }
    let own = enc.contract == app_id;
    let other = text::whole(&enc.contract);
    let title = match (enc.encryption, own) {
        (true, true) => format!(
            tr!("Get your private encryption key for the {} contract"),
            app
        ),
        (false, true) => format!(
            tr!("Get your private decryption key for the {} contract"),
            app
        ),
        (true, false) => format!(
            tr!("Get your private encryption key for another contract, {}"),
            other
        ),
        (false, false) => format!(
            tr!("Get your private decryption key for another contract, {}"),
            other
        ),
    };
    // Each sentence in the interface's language, then together: the catalog has them apart.
    let said = |s: &str| crate::i18n::t_in(crate::i18n::current(), s).into_owned();
    let mut under = vec![
        said(tr!(
            "The app receives the private key itself and can read what is encrypted to you under this contract. Disconnecting the app does not take the key back."
        )),
        if enc.added {
            said(tr!(
                "evolite adds this new key to the identity; it spends nothing."
            ))
        } else {
            said(tr!(
                "It is the key your identity already has for this contract, so what was encrypted to you before can be read too."
            ))
        },
    ];
    if !own {
        under.push(said(tr!(
            "This is not the app's own contract: what other apps keep encrypted to you there, this app can read too."
        )));
    }
    Some((if own { "key" } else { "warning" }, title, under.join(" ")))
}

/// "a minute ago"-style age of a request.
fn age(seconds: Timestamp) -> String {
    let minutes = (seconds / 60).max(1) as u32;
    text::plural(minutes, tr!("minute"), tr!("minutes"))
}

/// A limit with its unit, without trailing zeros (0.5 DASH, as the mockups write it).
fn dash(d: Duffs) -> String {
    format!(
        "{} {}",
        crate::format::short_number(d),
        crate::format::unit_name()
    )
}

/// The number alone, for the presets.
fn number(d: Duffs) -> String {
    crate::format::short_number(d)
}

/// The explanation under the limit and period (A1b, point 9).
/// `sessions`: all the keys asked; the app's amount is what it asks for all of them together
/// (the one limit, the architect, round 4), its period the primary key's.
fn explanation(
    sessions: &[SessionOffer],
    renews: Option<&Renewal>,
    now: DateTime<Local>,
) -> String {
    let rules = tr!(
        "evolite allows at most 5 DASH, and a period from an hour to a year. After that the limit changes only with a new sign-in."
    );
    let Some(primary) = sessions.first() else {
        return String::new();
    };
    let proposed: Duffs = sessions.iter().filter_map(|s| s.proposed_budget).sum();
    let total = (proposed > 0).then_some(proposed);
    let asked = match (total, primary.proposed_expiry) {
        (Some(amount), Some(until)) => format!(
            tr!(
                "The app asks for {amount} and {days} — until {date}. That is what is selected; you can choose less."
            ),
            amount = dash(amount),
            days = text::plural(
                // Rounded: the request was made a moment before it is shown.
                ((until - now.timestamp() + DAY / 2) / DAY).max(1) as u32,
                tr!("day"),
                tr!("days")
            ),
            date = text::date_long(until),
        ),
        (None, _) => {
            tr!("The app did not name an amount; evolite sets 5 DASH. You can choose less.")
                .to_string()
        }
        (Some(amount), None) => format!(
            tr!("The app asks for {}. That is what is selected; you can choose less."),
            dash(amount)
        ),
    };
    // BUG-301: a renewal selected the person's limit before, under what the app asks.
    let asked = match (renews, total) {
        (Some(old), Some(amount)) if old.limit > 0 && old.limit < amount => format!(
            tr!(
                "The app asks for {}. Your limit before, {}, is selected: more only if you choose it."
            ),
            dash(amount),
            dash(old.limit)
        ),
        _ => asked,
    };
    let allowed: Duffs = sessions
        .iter()
        .map(|s| s.budget)
        .sum::<Duffs>()
        .min(SessionLimits::MAX_BUDGET);
    let lowered = match total {
        Some(asked) if asked > allowed => {
            format!(
                tr!("The app asks for {asked}; evolite lowered it to {allowed}."),
                asked = dash(asked),
                allowed = dash(allowed)
            ) + " "
        }
        _ => String::new(),
    };
    format!(
        "{lowered}{} {}",
        crate::i18n::t(&asked),
        crate::i18n::t(rules)
    )
}

fn wrapped(ui: &mut Ui, text: &str, size: f32, color: egui::Color32) {
    ui.add(crate::components::para(text, size, Weight::Regular, color).line_height(size * 1.5));
}

fn section(ui: &mut Ui, a: &Assets, text: &str) {
    ui.label(txt(text, 13.0, Weight::SemiBold, a.p.muted));
}

/// A line of what the app will be able to do, or not: a tick, a checkbox or a cross.
fn can_line(
    ui: &mut Ui,
    a: &mut Assets,
    icon: &str,
    title: &str,
    under: Option<&str>,
    muted: bool,
) {
    let p = a.p;
    ui.horizontal_top(|ui| {
        ui.spacing_mut().item_spacing.x = 12.0;
        ui.add(
            a.icons
                .icon(icon, if muted { p.muted } else { p.text }, &p, 18.0),
        );
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 2.0;
            ui.label(txt(
                title,
                14.0,
                Weight::Regular,
                if muted { p.muted } else { p.text },
            ));
            if let Some(under) = under {
                wrapped(ui, under, 12.0, p.muted);
            }
        });
    });
}

/// The «attention» frame of the warning about older apps (R-6): accent border, warning icon.
fn permanent(ui: &mut Ui, a: &mut Assets, identity: &str) {
    let p = a.p;
    Frame::new()
        .stroke(Stroke::new(1.0, attention_color(&p)))
        .corner_radius(10)
        .inner_margin(Margin::symmetric(14, 12))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal_top(|ui| {
                ui.spacing_mut().item_spacing.x = 10.0;
                ui.add(a.icons.icon("warning", attention_color(&p), &p, 18.0));
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 4.0;
                    ui.label(txt(
                        &format!(tr!("This is permanent for {}"), identity),
                        14.0,
                        Weight::SemiBold,
                        p.text,
                    ));
                    wrapped(
                        ui,
                        tr!("After you connect, this identity will no longer open in older apps: Yappr on yap.pr (except /staging) and DashPay 11.9.1 and earlier. This cannot be undone, even if you disconnect the app later."),
                        13.0,
                        p.text,
                    );
                });
            });
        });
}

/// FEAT-0051 r2 (the architect): V1's warning in one amber line, pinned with what is agreed to
/// — the password gives it; the whole warning ([`permanent`]) stays in the middle.
fn irreversible_line(ui: &mut Ui, a: &mut Assets, identity: &str) {
    let p = a.p;
    ui.horizontal_top(|ui| {
        ui.spacing_mut().item_spacing.x = 8.0;
        ui.add(a.icons.icon("warning", attention_color(&p), &p, 16.0));
        ui.add(
            egui::Label::new(txt(
                &format!(
                    tr!("Irreversible: {} will stop opening in older apps"),
                    identity
                ),
                13.0,
                Weight::Medium,
                attention_color(&p),
            ))
            .wrap(),
        );
    });
}

/// FEAT-0051 r3: the footer's one line of consent in a low window — amber, 28 high, 16 icon,
/// 12 Medium. Too long, only the names in it are shortened in their middle, the app's first,
/// then the @name; what is given and «irreversible» never (the designer). Shortened: whole under
/// the pointer.
fn consent_line(
    ui: &mut Ui,
    a: &mut Assets,
    icon: &str,
    (app, who): (&str, &str),
    line: &dyn Fn(&str, &str) -> String,
) {
    let p = a.p;
    let color = attention_color(&p);
    ui.horizontal(|ui| {
        ui.set_min_height(28.0);
        ui.spacing_mut().item_spacing.x = 8.0;
        ui.add(a.icons.icon(icon, color, &p, 16.0));
        let font = crate::theme::sans(12.0, Weight::Medium);
        let room = ui.available_width();
        let fits = |s: &str| crate::components::text_width(ui, s, font.clone()) <= room;
        let said = line(app, who);
        let (mut app_shown, mut who_shown) = (app.to_owned(), who.to_owned());
        if !fits(&said) {
            app_shown = text::middle_fit(app, &|s: &str| fits(&line(s, who)), text::NAME_ENDS);
        }
        if !fits(&line(&app_shown, who)) {
            who_shown =
                text::middle_fit(who, &|s: &str| fits(&line(&app_shown, s)), text::NAME_ENDS);
        }
        let shown = line(&app_shown, &who_shown);
        let shortened = shown != said;
        let resp =
            ui.add(egui::Label::new(egui::RichText::new(shown).font(font).color(color)).wrap());
        if shortened {
            resp.on_hover_text(said);
        }
    });
}

/// The renewal note in place of the warning (R2).
fn renewal_note(ui: &mut Ui, a: &mut Assets, app: &str, old: &Renewal) {
    let p = a.p;
    let spent = old.spent.map_or_else(|| "—".to_owned(), dash);
    notice(
        ui,
        a,
        "info",
        p.muted,
        &format!(
            "{}\n{}",
            crate::i18n::t(tr!("This is a renewal")),
            crate::i18n::t(&format!(
                tr!(
                    "The old {} keys (spent {} of {}, until {}) will be disabled in the same identity update."
                ),
                app,
                spent,
                // BUG-301 r2: of the connection's limit, not of its first key's budget.
                dash(old.limit),
                text::date_long(old.until)
            ))
        ),
    );
}

/// The request's fields as the dialog's parts read them, with the keys the app gets.
struct Asked<'r> {
    app: &'r str,
    app_id: &'r str,
    owner: &'r str,
    owner_name: &'r Option<String>,
    identity: &'r str,
    sessions: &'r [SessionOffer],
    limits: &'r SessionLimits,
    breaks_old_clients: bool,
    renews: &'r Option<Renewal>,
    created_at: Timestamp,
    cost: Duffs,
    /// The encryption keys whose private key the app gets: said in the middle and the summary.
    keys: Vec<(&'static str, String, String)>,
    now: DateTime<Local>,
}

/// The request dialog (A1, A1b; R2 for a renewal). Returns what the person picked.
pub fn request(
    ui: &mut Ui,
    a: &mut Assets,
    cx: &mut Ctx,
    state: &mut AppRequests,
    request: &AppRequest,
) -> Option<Pick> {
    let AppRequestKind::Connect2 {
        app_id,
        label,
        owner,
        owner_name,
        identity,
        sessions,
        encryption,
        limits,
        breaks_old_clients,
        renews,
        created_at,
        cost,
        ..
    } = &request.kind;
    let now = cx.now;
    if state.choice.for_request != request.id {
        state.choice = Choice::of(request, now.timestamp());
    }
    let app = label.as_str();
    // The encryption keys whose private key the app gets: said in the middle and the summary.
    let keys: Vec<_> = encryption
        .iter()
        .filter_map(|e| key_words(e, app_id, app))
        .collect();
    let title = match renews {
        Some(_) => format!(tr!("Renew the {} connection"), app),
        None => tr!("Connect an app").to_string(),
    };
    let asked = Asked {
        app,
        app_id,
        owner,
        owner_name,
        identity,
        sessions,
        limits,
        breaks_old_clients: *breaks_old_clients,
        renews,
        created_at: *created_at,
        cost: *cost,
        keys,
        now,
    };
    let mut pick = None;
    // The dev presets that show the end of the request.
    if state.body_to_end {
        crate::components::dialog_middle_at_end(ui.ctx(), "app-connect-v2");
    }
    let cx = &*cx;
    let closed = crate::components::dialog_with_summary(
        ui,
        a,
        "app-connect-v2",
        "app-connect",
        &title,
        560.0,
        |ui, a, part| {
            ui.spacing_mut().item_spacing.y = 12.0;
            // BUG-249 r3 and F1: pinned over the password, a line each — each encryption key the
            // app gets, the limit, the period's end, what adding the keys costs and who pays. The
            // rights with their heading, who the app is and the explanations scroll in the middle
            // (FEAT-0051, 2026-11-25: the heading no longer parted from its list).
            // r2 (the architect): over the key lines, V1's «Irreversible» in one amber line, the
            // whole warning left in the middle. In a window too low for the summary to stay put
            // (BUG-249's one scroll) the amounts scroll and one line of consent stays in the
            // footer: V1's when there is one, else the keys the app gets.
            let v1 = asked.renews.is_none() && asked.breaks_old_clients;
            let scrolls = crate::components::dialog_summary_scrolls(ui.ctx(), "app-connect-v2");
            if part == Part::Summary {
                request_summary(ui, a, cx, state, &asked, scrolls, v1);
                return false;
            }
            if part == Part::Footer {
                if let Some(picked) = request_footer(ui, a, state, &asked, scrolls, v1) {
                    pick = Some(picked);
                }
                return false;
            }
            request_heading(ui, a, cx, &asked);
            app_card(ui, a, &asked);
            sign_in_as(ui, a, cx, asked.identity);
            rights(ui, a, state, &asked);
            limit_choice(ui, a, state, asked.limits);
            period_choice(ui, a, state, asked.limits);
            let p = a.p;
            wrapped(
                ui,
                &explanation(asked.sessions, asked.renews.as_ref(), asked.now),
                12.0,
                p.muted,
            );
            match asked.renews {
                Some(old) => renewal_note(ui, a, asked.app, old),
                None if asked.breaks_old_clients => permanent(ui, a, asked.identity),
                None => {}
            }
            false
        },
    );
    if closed && pick.is_none() {
        pick = Some(Pick::Close);
    }
    pick
}

/// The request's pinned part (BUG-249 r3, F1): V1's amber line, the keys, the limit and period,
/// what adding the keys costs, who pays, the credits after and the large-spend tick.
fn request_summary(
    ui: &mut Ui,
    a: &mut Assets,
    cx: &Ctx,
    state: &mut AppRequests,
    asked: &Asked,
    scrolls: bool,
    v1: bool,
) {
    let p = a.p;
    if !scrolls {
        // A line over the pinned part, the middle's end apart from it (the designer).
        crate::components::divider(ui, &p);
        if v1 {
            irreversible_line(ui, a, asked.identity);
        }
    }
    // Out of the scrolled summary when the footer keeps them in sight.
    let pinned_keys = scrolls && !v1;
    let keys_here: &[(&'static str, String, String)] = if pinned_keys { &[] } else { &asked.keys };
    summary(ui, a, state, asked.limits, keys_here, asked.now.timestamp());
    kv_row(
        ui,
        &p,
        if asked.renews.is_some() {
            tr!("New keys and disabling the old ones")
        } else {
            tr!("Adding keys")
        },
        &format!("≈ {}", dash(asked.cost)),
        mono(13.0, Weight::Medium),
    );
    kv_row(
        ui,
        &p,
        tr!("Pays"),
        &format!(tr!("{} · credits"), asked.identity),
        mono(13.0, Weight::Medium),
    );
    // FEAT-0057 П3: the credits now and after the keys are added; in BUG-249's one
    // scroll it scrolls with the amounts (the coordinator, 2026-11-25).
    crate::components::credits_after(
        ui,
        a,
        asked.identity,
        state
            .flow
            .credits(crate::components::Credits::of(cx.wallet())),
        // R-3.3: `fee_of_keys` is an upper bound — «after» at least.
        crate::components::Charge::AtMost(asked.cost),
    );
    // FEAT-0004 FR-7: the large-spend tick with what it agrees to.
    if state.consent == Consent::Asking {
        state.flow.password.summary_tick(ui, &p);
    }
}

/// The request's pinned footer: the one line of consent in a low window, the password, the
/// buttons, why «Connect» is off and a failed connection. Returns what was pressed.
fn request_footer(
    ui: &mut Ui,
    a: &mut Assets,
    state: &mut AppRequests,
    asked: &Asked,
    scrolls: bool,
    v1: bool,
) -> Option<Pick> {
    let p = a.p;
    // r2: the one line of consent, in sight with the password when the summary
    // scrolls.
    if scrolls && state.consent == Consent::Asking {
        footer_consent_line(ui, a, asked, v1);
    }
    // Pinned: the password and the buttons (asked always: this cannot be undone). The
    // app asks, not the person: Enter in the field never connects (rule b′, BUG-30).
    if state.consent == Consent::Asking {
        state
            .flow
            .password
            .field(ui, &p, "app-request-password", true);
    }
    let end = state.choice.end(asked.limits, asked.now.timestamp());
    let limit = state.choice.limit(asked.limits);
    let fits = limit.is_some_and(|l| split(asked.sessions, &state.choice.kept, l, 0).is_some());
    let ready = state.flow.password.ready(true) && end.is_some() && limit.is_some() && fits;
    let yes = if asked.renews.is_some() {
        tr!("Renew")
    } else {
        tr!("Connect")
    };
    let pick = request_buttons(ui, a, state.consent, yes, ready);
    if state.consent == Consent::Asking {
        let why = if !state.flow.password.ready(true) {
            Some(tr!("Enter the password"))
        } else if limit.is_none() {
            Some(tr!("Choose a limit of at most 5 DASH"))
        } else if end.is_none() {
            Some(tr!("Choose a date between an hour and a year from now"))
        } else if !fits {
            Some(tr!("The limit is less than the app needs"))
        } else {
            None
        };
        if let Some(why) = why {
            ui.label(txt(why, 12.0, Weight::Regular, p.muted));
        }
    }
    if let Some(Err(e)) = &state.result
        && !state.flow.password.is_wrong()
    {
        crate::components::error_notice(
            ui,
            a,
            &text::failed(tr!("Not connected"), e),
            text::error_details(e).as_deref(),
        );
    }
    pick
}

/// r3 (the designer, the architect: F1): one amber line, the key the app gets
/// always in it — with V1 too, «irreversible» beside it; only V1, its line.
fn footer_consent_line(ui: &mut Ui, a: &mut Assets, asked: &Asked, v1: bool) {
    let p = a.p;
    let t = |s: String| crate::i18n::t(&s).into_owned();
    let n = asked.keys.len();
    let line = |app: &str, who: &str| -> String {
        let mut parts = Vec::new();
        if n == 1 {
            parts.push(t(format!(
                tr!("Gives your private encryption key for {}"),
                app
            )));
        } else if n > 1 {
            parts.push(t(text::plural_in(
                n as u32,
                tr!("Gives your private encryption keys for {} contract"),
                tr!("Gives your private encryption keys for {} contracts"),
            )));
        }
        if v1 {
            parts.push(t(if n == 0 {
                format!(tr!("Irreversible: {} will stop opening in older apps"), who)
            } else {
                format!(tr!("irreversible for {}"), who)
            }));
        }
        parts.join(" · ")
    };
    let icon = if n == 0 { "warning" } else { "key" };
    ui.vertical(|ui| {
        ui.spacing_mut().item_spacing.y = 6.0;
        crate::components::divider(ui, &p);
        if v1 || n > 0 {
            consent_line(ui, a, icon, (asked.app, asked.identity), &line);
        }
    });
}

/// «Decline» and «Connect» («Renew»), «Sending…» while it goes, «Close» once answered.
fn request_buttons(
    ui: &mut Ui,
    a: &mut Assets,
    consent: Consent,
    yes: &str,
    ready: bool,
) -> Option<Pick> {
    let mut pick = None;
    crate::components::button_row_destructive_if(ui, true, |ui| match consent {
        Consent::Asking => {
            if button(ui, a, tr!("Decline"), ButtonKind::Ghost, None).clicked() {
                pick = Some(Pick::No);
            }
            if button_enabled(ui, a, yes, ButtonKind::Primary, None, ready).clicked() {
                pick = Some(Pick::Yes);
            }
        }
        Consent::Sending => {
            button_enabled(ui, a, tr!("Decline"), ButtonKind::Ghost, None, false);
            button_enabled(ui, a, tr!("Sending…"), ButtonKind::Primary, None, false);
        }
        Consent::Sent | Consent::Failed => {
            if button(ui, a, tr!("Close"), ButtonKind::Primary, None).clicked() {
                pick = Some(Pick::Close);
            }
        }
    });
    pick
}

/// The network and how long ago the app asked.
fn request_heading(ui: &mut Ui, a: &mut Assets, cx: &Ctx, asked: &Asked) {
    let p = a.p;
    ui.horizontal(|ui| {
        crate::components::network_chip(ui, a, cx.snap.network);
        ui.label(txt(
            &format!(
                tr!("App Connect v2 · request made {} ago"),
                age(asked.now.timestamp() - asked.created_at)
            ),
            12.0,
            Weight::Regular,
            p.muted,
        ));
    });
}

/// The app: its own words, and who owns its contract (R-8).
fn app_card(ui: &mut Ui, a: &mut Assets, asked: &Asked) {
    let p = a.p;
    let app = asked.app;
    Frame::new()
        .stroke(Stroke::new(1.0, p.line))
        .corner_radius(12)
        .inner_margin(Margin::same(14))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal_top(|ui| {
                let (logo, _) =
                    ui.allocate_exact_size(egui::vec2(40.0, 40.0), egui::Sense::hover());
                crate::components::paint_letter_box(ui, &p, logo, app);
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 2.0;
                    ui.label(txt(app, 15.0, Weight::SemiBold, p.text));
                    ui.label(txt(
                        tr!("what the app calls itself"),
                        12.0,
                        Weight::Regular,
                        p.muted,
                    ));
                    // FEAT-0051 UC-4: what the person signs in to, in full, in mono, with
                    // nothing to copy — the contract and its owner.
                    ui.label(txt(tr!("contract"), 12.0, Weight::Regular, p.muted));
                    crate::components::full_id(ui, a, asked.app_id, false);
                    ui.label(txt(tr!("owner"), 12.0, Weight::Regular, p.muted));
                    match asked.owner_name {
                        Some(n) => {
                            ui.label(txt(&format!("@{n}"), 13.0, Weight::Medium, p.text));
                        }
                        None => crate::components::full_id(ui, a, asked.owner, false),
                    }
                });
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Min), |ui| {
                    crate::components::chip(ui, a, "confirmed", tr!("Contract found"), false);
                });
            });
        });
}

/// BUG-29 (c): a row of text, the identity of «Work as»; with more than one, where
/// to change it.
fn sign_in_as(ui: &mut Ui, a: &mut Assets, cx: &Ctx, identity: &str) {
    let p = a.p;
    section(ui, a, tr!("Sign in as"));
    ui.label(txt(identity, 14.0, Weight::Medium, p.text));
    if cx.wallet().identities.len() > 1 {
        ui.add(crate::components::para(
            tr!("Signs in with the identity chosen in “Work as”; you can change it there."),
            12.0,
            Weight::Regular,
            p.muted,
        ));
    }
}

/// «The app will be able to»: each key asked (the optional ones with a checkbox), the
/// encryption keys it gets and what it cannot do.
fn rights(ui: &mut Ui, a: &mut Assets, state: &mut AppRequests, asked: &Asked) {
    let p = a.p;
    let app = asked.app;
    section(ui, a, tr!("The app will be able to"));
    let limit = state.choice.limit(asked.limits).unwrap_or(0);
    // What each optional key would get now: its ask, or less when the limit is small.
    let shares = split(asked.sessions, &state.choice.kept, limit, 0);
    for (i, offer) in asked.sessions.iter().enumerate() {
        if offer.primary {
            can_line(
                ui,
                a,
                "check",
                &binding_words(&offer.binding, app),
                Some(&format!(
                    tr!("fees come from the {} credits, within the limit below"),
                    asked.identity
                )),
                false,
            );
        } else {
            let mut on = state.choice.kept[i];
            let up_to = shares
                .as_ref()
                .and_then(|g| g.keys[i].map(|(b, _)| b))
                .unwrap_or(offer.budget);
            // The line under it as close as under the primary key, not the body's
            // 12 px (the designer's r4 note 3).
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 2.0;
                checkbox(ui, a, &mut on, &binding_words(&offer.binding, app));
                ui.horizontal(|ui| {
                    ui.add_space(32.0);
                    ui.label(txt(
                        &format!(
                            tr!("up to {} from the same limit · you can leave it off"),
                            dash(up_to)
                        ),
                        12.0,
                        Weight::Regular,
                        p.muted,
                    ));
                });
            });
            state.choice.kept[i] = on;
        }
    }
    for (icon, title, under) in &asked.keys {
        can_line(ui, a, icon, title, Some(under.as_str()), false);
    }
    can_line(ui, a, "close", tr!("Transfer credits and DASH"), None, true);
    can_line(
        ui,
        a,
        "close",
        tr!("See the phrase and other keys"),
        None,
        true,
    );
    crate::components::divider(ui, &p);
}

/// «Spending limit, DASH»: the presets, or «Your amount» with its field.
fn limit_choice(ui: &mut Ui, a: &mut Assets, state: &mut AppRequests, limits: &SessionLimits) {
    let p = a.p;
    section(ui, a, tr!("Spending limit, DASH"));
    let mut items: Vec<String> = limits.budget_presets.iter().map(|&d| number(d)).collect();
    items.push(crate::i18n::t(tr!("Your amount")).into_owned());
    let refs: Vec<&str> = items.iter().map(String::as_str).collect();
    segmented(ui, &p, &refs, &mut state.choice.budget, false);
    if state.choice.budget >= limits.budget_presets.len() {
        crate::a11y::name_next_field(ui, tr!("Your amount"));
        text_field(
            ui,
            &p,
            "app-connect-amount",
            &mut state.choice.amount,
            // BUG-341: an example in the chosen unit and format, as the presets beside.
            &number(25_000_000),
            FieldKind::Amount,
            |_| {},
        );
        // BUG-161: what is not one amount is said under the field, as under the others.
        if let Some(hint) = crate::format::amount_hint(&state.choice.amount) {
            wrapped(ui, &hint, 12.0, p.danger);
        }
    }
}

/// «Period»: the presets, or «Your date» with its field.
fn period_choice(ui: &mut Ui, a: &mut Assets, state: &mut AppRequests, limits: &SessionLimits) {
    let p = a.p;
    section(ui, a, tr!("Period"));
    let mut items: Vec<String> = limits
        .term_presets_days
        .iter()
        .map(|&d| match d {
            365 => crate::i18n::t(tr!("1 year")).into_owned(),
            d => text::plural(d as u32, tr!("day"), tr!("days")),
        })
        .collect();
    items.push(crate::i18n::t(tr!("Your date")).into_owned());
    let refs: Vec<&str> = items.iter().map(String::as_str).collect();
    segmented(ui, &p, &refs, &mut state.choice.term, false);
    if state.choice.term >= limits.term_presets_days.len() {
        crate::a11y::name_next_field(ui, tr!("Your date"));
        text_field(
            ui,
            &p,
            "app-connect-date",
            &mut state.choice.date,
            tr!("dd.mm.yyyy"),
            FieldKind::Text,
            |_| {},
        );
    }
}

/// BUG-249 and F1: the request's pinned summary — the encryption keys whose private key the app
/// gets ([`key_words`]: the password is the consent to give them), its limit and its period's
/// end ("—" while the choice is not one the wallet takes; a limit says nothing without its
/// term, and a renewal changes the term). The rights as chosen, under their heading, stay in
/// the middle with their choices (the designer and the architect, FEAT-0051, 2026-11-25).
fn summary(
    ui: &mut Ui,
    a: &mut Assets,
    state: &AppRequests,
    limits: &SessionLimits,
    keys: &[(&'static str, String, String)],
    now: Timestamp,
) {
    let p = a.p;
    if !keys.is_empty() {
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 6.0;
            for (icon, title, _) in keys {
                can_line(ui, a, icon, title, None, false);
            }
        });
    }
    kv_row(
        ui,
        &p,
        tr!("Limit"),
        &state
            .choice
            .limit(limits)
            .map_or_else(|| "—".to_owned(), dash),
        mono(13.0, Weight::Medium),
    );
    kv_row(
        ui,
        &p,
        tr!("Period"),
        &state
            .choice
            .end(limits, now)
            .map_or_else(|| "—".to_owned(), text::date_long),
        mono(13.0, Weight::Medium),
    );
}

/// The grant the dialog's choices make, if they are ones the wallet takes.
pub fn grant(request: &AppRequest, choice: &Choice, now: Timestamp) -> Option<SessionGrant> {
    let AppRequestKind::Connect2 {
        sessions, limits, ..
    } = &request.kind;
    let limit = choice.limit(limits)?;
    let end = choice.end(limits, now)?;
    split(sessions, &choice.kept, limit, end)
}

/// A refused link in words (E1–E3 and the rest): title, what happened, what to do. Nothing was
/// spent.
pub fn refusal_words(why: &AppLinkRefusal, app: &str) -> (String, String, String) {
    let nothing = tr!("Nothing was spent.");
    let t = |s: &str| crate::i18n::t(s).into_owned();
    match why {
        AppLinkRefusal::Version { v } => (
            t(tr!("Cannot connect")),
            format!(
                tr!(
                    "evolite works only with App Connect v2, and this link is another version (v={})."
                ),
                v
            ),
            t(tr!(
                "Ask the app for an App Connect v2 link. Nothing was spent."
            )),
        ),
        AppLinkRefusal::Stale => (
            t(tr!("The request is out of date")),
            t(tr!(
                "The link is more than 10 minutes old: the app no longer waits for an answer to it."
            )),
            format!(
                tr!("Refresh the {} page and paste the new link. Nothing was spent."),
                app
            ),
        ),
        // TECH-mainnet-all: DIP-0015 keeps the transitional link off mainnet — the app has the
        // other one.
        AppLinkRefusal::MainnetCarrier => (
            t(tr!("This link is not for mainnet")),
            t(tr!(
                "It is a transitional link (dash-key:): on mainnet only dashpay://connect links are used."
            )),
            t(tr!(
                "Ask the app for a dashpay://connect link. Nothing was spent."
            )),
        ),
        // A request of the other network: its name, and where to switch (the analyst; each
        // direction its own words, nothing put in).
        AppLinkRefusal::LinkForNetwork {
            network: evolite_api::Network::Mainnet,
        } => (
            t(tr!("A request for mainnet")),
            t(tr!(
                "This request is for mainnet, and evolite is running on testnet now."
            )),
            t(tr!(
                "Switch evolite to mainnet in Settings › Network and nodes, then open the link again. Nothing was spent."
            )),
        ),
        AppLinkRefusal::LinkForNetwork {
            network: evolite_api::Network::Testnet,
        } => (
            t(tr!("A request for testnet")),
            t(tr!(
                "This request is for testnet, and evolite is running on mainnet now."
            )),
            t(tr!(
                "Switch evolite to testnet in Settings › Network and nodes, then open the link again. Nothing was spent."
            )),
        ),
        // BUG-323: Platform answered and the answer was not read — which read, not «the network
        // refused»; a contract perhaps newer than this evolite (the architect).
        AppLinkRefusal::ReadFailed {
            stage,
            id,
            undecoded,
            ..
        } => {
            // FEAT-0051 R-5: the id whole; the paragraph wraps it.
            let short = crate::i18n::own(id);
            let body = match stage {
                ConnectRead::Group => format!(
                    tr!("Could not read the app's contract group {} from Platform."),
                    short
                ),
                // r1 (Should 1): «newer» only when the answer came and was not taken.
                ConnectRead::Contract if *undecoded => format!(
                    tr!(
                        "Could not read the app's contract {}: it may be newer than this version of evolite."
                    ),
                    short
                ),
                ConnectRead::Contract => format!(
                    tr!("Could not read the app's contract {} from Platform."),
                    short
                ),
                ConnectRead::EncKeys => format!(
                    tr!("Could not read the identity's keys for contract {} from Platform."),
                    short
                ),
            };
            (
                t(tr!("Could not read the app's request")),
                body,
                t(tr!(
                    "Nothing was spent. Try again; if it happens again, “Details” shows what Platform answered."
                )),
            )
        }
        other => {
            let reason = match other {
                AppLinkRefusal::SystemContract => {
                    t(tr!("The app asks for access to a system contract."))
                }
                AppLinkRefusal::OthersContract => t(tr!(
                    "The app asks for a contract or group that belongs to someone else."
                )),
                AppLinkRefusal::UnknownField => {
                    t(tr!("The request has a field evolite does not know."))
                }
                AppLinkRefusal::NoContract => t(tr!("The app's contract is not on the network.")),
                AppLinkRefusal::NoEncryptionKeys => t(tr!(
                    "The app asks for an encryption key of a contract that keeps none."
                )),
                AppLinkRefusal::OldNetwork => t(tr!(
                    "The network does not take keys with a limit and a period yet."
                )),
                AppLinkRefusal::NoSignInKey => t(tr!(
                    "The identity has no sign-in key (HIGH): add one in Keys."
                )),
                _ => t(tr!("The request is not well formed.")),
            };
            (t(tr!("Cannot connect")), reason, t(nothing))
        }
    }
}

/// The refusal dialog (E1–E3): «attention» tone, never red. Returns true when closed; with
/// `again` the person asks to paste another link; with `retry` (BUG-323) to open this one again.
pub fn refusal(
    ui: &mut Ui,
    a: &mut Assets,
    why: &AppLinkRefusal,
    again: &mut bool,
    retry: &mut Option<String>,
) -> bool {
    let (title, body, hint) = refusal_words(why, tr!("app"));
    // BUG-323: a failed read's own text, under «Details», for the person and for QA.
    let read_failed = match why {
        AppLinkRefusal::ReadFailed { details, link, .. } => Some((details.clone(), link.clone())),
        _ => None,
    };
    let details_id = ui.id().with("app-link-refused-details");
    let mut shown = ui.data(|d| d.get_temp::<bool>(details_id)).unwrap_or(false);
    let closed = dialog_with_footer(
        ui,
        a,
        "app-link-refused",
        "warning",
        &title,
        470.0,
        |ui, a, part| {
            let p = a.p;
            if part == Part::Footer {
                // The footer (BUG-122): always in the window.
                let mut close = false;
                crate::components::button_row(ui, |ui| {
                    if matches!(why, AppLinkRefusal::Stale)
                        && button(ui, a, tr!("Paste another"), ButtonKind::Ghost, None).clicked()
                    {
                        *again = true;
                        close = true;
                    }
                    if let Some((_, link)) = &read_failed {
                        let toggle = if shown {
                            tr!("Hide details")
                        } else {
                            tr!("Details")
                        };
                        if button(ui, a, toggle, ButtonKind::Ghost, None).clicked() {
                            shown = !shown;
                        }
                        if button(ui, a, tr!("Try again"), ButtonKind::Secondary, None).clicked() {
                            *retry = Some(link.clone());
                            close = true;
                        }
                    }
                    if button(ui, a, tr!("Got it"), ButtonKind::Primary, None).clicked() {
                        close = true;
                    }
                });
                return close;
            }
            ui.spacing_mut().item_spacing.y = 14.0;
            wrapped(ui, &body, 14.0, p.text);
            notice(ui, a, "info", p.muted, &hint);
            if let (true, Some((details, _))) = (shown, &read_failed) {
                ui.add(crate::components::para(
                    details,
                    12.0,
                    Weight::Regular,
                    p.muted,
                ));
            }
            false
        },
    );
    ui.data_mut(|d| d.insert_temp(details_id, shown && !closed));
    closed
}

/// «Renew» (R1): the limit cannot be raised in place; a new sign-in with the same connection
/// renews it. Returns what was clicked: `Some(true)` paste, `Some(false)` scan.
pub fn renew_how(
    ui: &mut Ui,
    a: &mut Assets,
    app: &str,
    now_line: &str,
    closed: &mut bool,
) -> Option<bool> {
    let mut pick = None;
    *closed = dialog_with_footer(
        ui,
        a,
        "app-renew",
        "import",
        &format!(tr!("Renew the {} connection"), app),
        470.0,
        |ui, a, part| {
            let p = a.p;
            if part == Part::Footer {
                // The footer (BUG-122): always in the window.
                let mut close = false;
                crate::components::button_row(ui, |ui| {
                    if button(ui, a, tr!("Cancel"), ButtonKind::Ghost, None).clicked() {
                        close = true;
                    }
                    if button(ui, a, tr!("Scan QR"), ButtonKind::Secondary, None).clicked() {
                        pick = Some(false);
                        close = true;
                    }
                    if button(ui, a, tr!("Paste a link"), ButtonKind::Primary, None).clicked() {
                        pick = Some(true);
                        close = true;
                    }
                });
                return close;
            }
            ui.spacing_mut().item_spacing.y = 12.0;
            wrapped(
                ui,
                &format!(
                    tr!(
                        "The limit and period cannot simply be raised: it takes a new sign-in. Open {app}, sign in again and paste or scan its link."
                    ),
                    app = app
                ),
                14.0,
                p.text,
            );
            wrapped(
                ui,
                tr!(
                    "evolite recognises this connection, issues new keys with the new limit and period, and disables the old ones in the same identity update."
                ),
                14.0,
                p.text,
            );
            kv_row(ui, &p, tr!("Now"), now_line, mono(13.0, Weight::Medium));
            false
        },
    );
    pick
}

/// «Remove from the list» (D2): only the record on this computer; no password, nothing spent.
/// Returns true to remove; `closed` when the dialog goes.
pub fn remove_dialog(ui: &mut Ui, a: &mut Assets, app: &str, closed: &mut bool) -> bool {
    let mut remove = false;
    *closed = dialog_with_footer(
        ui,
        a,
        "app-remove",
        "close",
        tr!("Remove from the list?"),
        470.0,
        |ui, a, part| {
            let p = a.p;
            if part == Part::Footer {
                // The footer (BUG-122): always in the window.
                let mut close = false;
                crate::components::button_row(ui, |ui| {
                    if button(ui, a, tr!("Cancel"), ButtonKind::Ghost, None).clicked() {
                        close = true;
                    }
                    if button(
                        ui,
                        a,
                        tr!("Remove from the list"),
                        ButtonKind::Primary,
                        None,
                    )
                    .clicked()
                    {
                        remove = true;
                        close = true;
                    }
                });
                return close;
            }
            ui.spacing_mut().item_spacing.y = 12.0;
            wrapped(
                ui,
                &format!(
                    tr!(
                        "{} is already disconnected. Only the record on this computer leaves the list."
                    ),
                    app
                ),
                14.0,
                p.text,
            );
            notice(
                ui,
                a,
                "info",
                p.muted,
                tr!(
                    "Disabled keys stay on the identity forever: that is how the network works. Nothing is spent, no password is needed."
                ),
            );
            false
        },
    );
    remove
}

/// «… connected: limit … until …» over the list once a sign-in is done (A1, after).
pub fn connected_banner(request: &AppRequest, grant: &SessionGrant) -> String {
    let total: Duffs = grant.keys.iter().flatten().map(|(b, _)| b).sum();
    let until = grant
        .keys
        .iter()
        .flatten()
        .map(|(_, e)| *e)
        .max()
        .unwrap_or(0);
    let app = match &request.kind {
        AppRequestKind::Connect2 { label, .. } => label.clone(),
    };
    format!(
        tr!("{} connected: limit {} until {}"),
        app,
        dash(total),
        text::date_long(until)
    )
}

#[cfg(test)]
mod tests;

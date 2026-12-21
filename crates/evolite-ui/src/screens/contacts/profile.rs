//! The parts of a contact's profile (22): its header, footer, dates, payments and notes.

use super::*;
use crate::components::{error_notice, muted_txt, warning_notice};

/// The profile's header: the picture, the name, the @name (or none) and the identity id.
pub(super) fn profile_header(
    ui: &mut Ui,
    a: &mut Assets,
    c: &Contact,
    name: &str,
    asked: &mut Vec<Command>,
) {
    let p = a.p;
    let (face, _) = ui.allocate_exact_size(vec2(72.0, 72.0), Sense::hover());
    avatar(
        ui,
        a,
        face,
        &c.identity_id,
        name,
        c.profile.avatar.as_deref(),
        &mut |cmd| asked.push(cmd),
    );
    ui.vertical(|ui| {
        ui.spacing_mut().item_spacing.y = 4.0;
        ui.label(txt(name, 20.0, Weight::Bold, p.text));
        let handle = match &c.name {
            Some(n) => format!(tr!("@{n} · name verified"), n = n),
            None => tr!("no DPNS name").into(),
        };
        ui.label(txt(&handle, 14.0, Weight::Medium, p.muted));
        ui.label(
            egui::RichText::new(crate::i18n::t(&crate::text::whole(&c.identity_id)))
                .font(mono(12.0, Weight::Regular))
                .color(p.muted),
        )
        .on_hover_text(crate::i18n::t(&c.identity_id).into_owned());
    });
}

/// The profile's footer: «Close», and «Send» for a contact (which sets `pay`). Returns whether
/// «Close» was pressed.
pub(super) fn profile_footer(ui: &mut Ui, a: &mut Assets, c: &Contact, pay: &mut bool) -> bool {
    let mut close = false;
    button_row(ui, |ui| {
        if button(ui, a, tr!("Close"), ButtonKind::Ghost, None).clicked() {
            close = true;
        }
        if c.state == ContactState::Established
            && button_enabled(
                ui,
                a,
                tr!("Send"),
                ButtonKind::Primary,
                None,
                !c.channel_broken && !c.channel_preparing,
            )
            .clicked()
        {
            *pay = true;
            // Left open: «Cancel» on Send comes back to it (R-1).
        }
    });
    close
}

/// The profile's dates: who added whom and when, and for a contact what was paid each way.
/// П5: each side's date, the day of the write in Platform (R-5.3),
/// and what was paid each way with how many payments (R-5.5) — no third date.
pub(super) fn profile_dates(
    ui: &mut Ui,
    a: &mut Assets,
    c: &Contact,
    rescan: bool,
    value: &egui::FontId,
) {
    let p = a.p;
    let day = |at: Option<evolite_api::Timestamp>| at.map_or("—".to_string(), text::date_long);
    match c.state {
        ContactState::Established => {
            kv_row(
                ui,
                &p,
                tr!("You added"),
                &day(c.record.you_added),
                value.clone(),
            );
            kv_row(
                ui,
                &p,
                tr!("They added"),
                &day(c.record.they_added),
                value.clone(),
            );
            ui.label(muted_txt(&p, tr!("Time of the write in Platform"), 11.0));
            let way = |total: evolite_api::Duffs, count: u32, exact: bool| {
                let amount = crate::format::balance(total);
                // A fee not known: the sum has it in it (Must 3, §8d).
                let amount = if exact {
                    amount
                } else {
                    format!("≈ {amount}")
                };
                if count == 0 {
                    amount
                } else {
                    format!(
                        "{amount} · {}",
                        crate::i18n::t(&plural(count, tr!("payment"), tr!("payments")))
                    )
                }
            };
            let sums = mono(13.0, Weight::Medium);
            crate::components::kv_row_eye(
                ui,
                a,
                tr!("Sent"),
                &way(c.record.sent, c.record.sent_count, c.record.sent_exact),
                sums.clone(),
            );
            kv_row(
                ui,
                &p,
                tr!("Received"),
                &way(c.record.received, c.record.received_count, true),
                sums,
            );
            // §8d: the contacts' receiving accounts still being rescanned.
            if rescan {
                ui.label(muted_txt(&p, tr!("still looking for payments…"), 12.0));
            }
        }
        ContactState::Outgoing => {
            kv_row(
                ui,
                &p,
                tr!("Request sent"),
                &day(c.record.you_added),
                value.clone(),
            );
        }
        ContactState::Incoming => {
            kv_row(
                ui,
                &p,
                tr!("Request received"),
                &day(c.record.they_added),
                value.clone(),
            );
        }
    }
}

/// A contact's payments: how many and when the last, then the latest five.
pub(super) fn profile_payments(
    ui: &mut Ui,
    p: &crate::theme::Palette,
    c: &Contact,
    activity: &[Activity],
    now: DateTime<Local>,
    value: &egui::FontId,
) {
    let count = plural(c.payments, tr!("payment"), tr!("payments"));
    let payments = match c.last_payment {
        _ if c.payments == 0 => tr!("not yet").into(),
        Some(last) => format!(
            tr!("{count} · last {}"),
            text::when(last, now),
            count = count
        ),
        None => count,
    };
    // The latest of them, as the history names them — and hides them.
    // The card's one «Hide amounts» is beside «Sent» (П5), above: one
    // eye a screen.
    let handle = c.handle();
    let latest: Vec<_> = paid(activity, &handle).take(5).collect();
    kv_row(ui, p, tr!("Payments"), &payments, value.clone());
    for act in latest {
        kv_row(
            ui,
            p,
            &text::when(act.at, now),
            &crate::format::signed_balance(act.amount),
            mono(12.0, Weight::Regular),
        );
    }
}

/// The profile's notes: whose words it holds, and what stands in the way of paying or being
/// paid. Returns whether «Send the request again» was pressed.
pub(super) fn profile_notices(
    ui: &mut Ui,
    a: &mut Assets,
    c: &Contact,
    state: &ContactsState,
) -> bool {
    let p = a.p;
    let mut resend = false;
    notice(
        ui,
        a,
        "shield",
        p.accent,
        &format!(
            tr!(
                "The name and “About” are {}'s own words: Platform confirms only the @name. The avatar is a picture by link: evolite checks its fingerprint from the profile and draws it in a separate process with no access to keys."
            ),
            c.handle()
        ),
    );
    // R-9, R-11: it cannot pay us until we send a new request.
    if crate::screens::identity::resend::blocked(state.owed.as_ref(), &c.identity_id) {
        error_notice(
            ui,
            a,
            crate::screens::identity::resend::blocked_words(),
            None,
        );
    } else if waits_for_us(state.owed.as_ref(), c) {
        warning_notice(
            ui,
            a,
            tr!("This contact cannot pay you until you send them a new request."),
        );
        if button(
            ui,
            a,
            tr!("Send the request again"),
            ButtonKind::Secondary,
            None,
        )
        .clicked()
        {
            resend = true;
        }
    }
    if c.channel_preparing
        && !c.channel_broken
        && let Some(problem) = payment_problem(c)
    {
        crate::components::pending_notice(ui, a, &problem);
    }
    // R-3: keep the reason visible above the disabled action.
    if needs_request(c).is_some() {
        error_notice(
            ui,
            a,
            tr!(
                "You cannot pay this contact by DashPay yet: their contact request cannot be used for payments. Payments will work again once they send you a new contact request."
            ),
            None,
        );
    }
    resend
}

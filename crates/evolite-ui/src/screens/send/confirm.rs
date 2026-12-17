//! The last look before signing.

use super::*;
use crate::components::Part;
use crate::components::{danger_txt, muted_txt, primary_if};
use crate::format::{Precision, amount_as};

/// How long the last look waits for the core's answer to its password before closing all the same
/// The check is quick; a right password is answered only once the network has the
/// payment, and the form must be free meanwhile. A later refusal comes into view on the form.
pub(super) const SIGNING_HOLD: std::time::Duration = std::time::Duration::from_secs(5);

/// A payment of this amount (with at most `fee` on top) to `to` within the last hour: signing
/// it again may be a repeat of one that already went.
pub(super) fn similar_payment<'a>(
    activity: &'a [Activity],
    to: &str,
    amount: Duffs,
    fee: Duffs,
    now: Timestamp,
) -> Option<&'a Activity> {
    activity.iter().find(|act| {
        matches!(&act.kind, ActivityKind::Sent { to: paid } if paid == to)
            && now - act.at < 60 * 60
            && (amount..=amount.saturating_add(fee)).contains(&-act.amount)
    })
}

/// The last look before signing: where the money comes from, who gets it and the full address
/// it goes to (from Core the core says which: a contact's is the next address of its key), the
/// amount and the most the fee can be; with `ask_password`, the wallet password too.
pub(super) fn confirm(
    ui: &mut Ui,
    a: &mut Assets,
    cx: &mut Ctx,
    form: &mut SendForm,
    (amount, rate, coin_plan): (
        Duffs,
        Option<&super::currency::Rate>,
        Option<Result<evolite_api::coin_plan::CoinPlan, Duffs>>,
    ),
    ask_password: bool,
) {
    // Chosen coins: what the payment takes from them; one gone since — said, and
    // nothing signed (R-6, R-10).
    let coins_gone = form.coins.gone(&form.coins.chosen.clone());
    let coin_plan = coin_plan.and_then(Result::ok);
    let to = form.recipient.trim().to_string();
    // From «Mixed»: the core's plan for this amount — its fee, its excess and whether
    // the person must agree to it — or its refusal (P4).
    let mixed_quote = form.mixed.quote_for(&to, amount).cloned();
    let mut all = sources(cx.wallet(), &to, amount);
    // (R-7): the same rate as the form, shown and signed.
    let fee_rate = super::fee::rate(cx, form, &to);
    super::fee::rate_core(&mut all, fee_rate, &cx.wallet().fees);
    apply_quote(&mut all, usable(mixed_quote.as_ref()));
    let source = &all[form.source.min(all.len() - 1)];
    let from_mixed = source.source == Source::Mixed;
    let mixed = usable(mixed_quote.as_ref()).filter(|_| from_mixed).cloned();
    let mixed_refused = refused(mixed_quote.as_ref()).filter(|_| from_mixed);
    // FR-7 (AC-T7): the payment as it would be signed, for the tick — by the very
    // function the core refuses by; another amount takes the tick off.
    let preview = spend_preview(source, &to, amount, mixed.as_ref());
    let large = crate::components::large_spend(cx.snap, &preview);
    if large != form.large || to != form.large_to {
        form.large_ticked = false;
    }
    form.large = large;
    form.large_to = to.clone();
    // The excess block stands in the last look: the person goes back to the amount from it.
    let change_amount = mixed_refused.is_some() || mixed.as_ref().and_then(shown_excess).is_some();
    let from_core = source.source == Source::Core;
    // Shown, and signed, only once the core has said where the payment goes.
    let address = match &form.preview {
        Some(Ok(address)) if form.previewed == to => Some(address.clone()),
        _ => None,
    };
    let resolved = match &form.resolution {
        Some(Ok(name)) if form.asked == to => Some(name.clone()),
        _ => None,
    };
    let repeat = repeat_of(cx, form, &to, amount, source.fee);
    let lookalike = lookalike_of(cx, &to);
    let signing = form.signing.is_some();
    // A slow answer does not hold the dialog for ever: the form says it is awaited.
    let timed_out = form.signing.is_some_and(|at| at.elapsed() >= SIGNING_HOLD);
    if signing {
        ui.ctx().request_repaint_after(SIGNING_HOLD);
    }
    let look = LastLook {
        to: &to,
        resolved: &resolved,
        lookalike: &lookalike,
        from_core,
        from_mixed,
        address: &address,
    };
    let mut send_now = false;
    // P2: the tick that agrees to the excess, drawn in the summary, read by the button.
    let mut agreed = true;
    let closed =
        crate::components::Dialog::titled("send-confirm", "send", tr!("Check the payment"), 420.0)
            .summary()
            .show(ui, a, |ui, a, part| {
                ui.spacing_mut().item_spacing.y = 14.0;
                // What is agreed to, pinned over the password: the amount, the fee and the
                // total, that it cannot be undone, and the ticks the button waits for (
                // FR-7, P2) — read before the button.
                if part == Part::Summary {
                    summary(
                        ui,
                        a,
                        form,
                        (&coin_plan, &mixed, mixed_refused),
                        (amount, rate, from_mixed),
                        (source, fee_rate),
                    );
                    agreed = summary_ticks(ui, a, form, mixed.as_ref(), mixed_refused);
                    return false;
                }
                if part == Part::Footer {
                    let mixed_ready = !from_mixed || (mixed.is_some() && agreed);
                    let footer = FooterState {
                        ask_password,
                        not_refused: mixed_refused.is_none(),
                        mixed_ready,
                        change_amount,
                        signing,
                        coins_kept: coins_gone.is_none(),
                    };
                    let close = confirm_footer(ui, a, form, &look, footer, &mut send_now);
                    return close || timed_out;
                }
                let body = ConfirmBody {
                    source,
                    coin_plan: &coin_plan,
                    mixed: mixed.as_ref(),
                    look,
                    coins_gone: coins_gone.as_deref(),
                    repeat: repeat.as_deref(),
                };
                confirm_body(ui, a, cx, form, body);
                false
            });
    if send_now {
        match &mixed {
            Some(q) => {
                super::mixed::sign_and_send_mixed(cx, form, to, (amount, rate), q, ask_password)
            }
            None => sign_and_send(cx, form, (source.source, to), (amount, rate), ask_password),
        }
    }
    if closed {
        form.confirming = false;
        form.mixed.revealed = None;
        form.signing = None;
        form.password_wrong = false;
        form.password.zeroize();
    }
}

/// The payment as it would be signed (from «Mixed» with its plan's excess), for the large-spend
/// tick.
fn spend_preview(
    source: &SourceView,
    to: &str,
    amount: Duffs,
    mixed: Option<&evolite_api::MixedQuote>,
) -> Spend {
    match mixed {
        Some(q) => Spend::SendMixed {
            id: 0,
            to: to.to_owned(),
            amount,
            note: None,
            rate: None,
            accept_excess: q.excess,
        },
        None => Spend::Send {
            coins: None,
            fee_rate: None,
            fee_shown: None,
            id: 0,
            from: source.source,
            to: to.to_owned(),
            amount,
            note: None,
            rate: None,
        },
    }
}

/// When such a payment to `to` went within the last hour, if one did: signing it again may be a
/// repeat.
fn repeat_of(cx: &Ctx, form: &SendForm, to: &str, amount: Duffs, fee: Duffs) -> Option<String> {
    similar_payment(&cx.wallet().activity, to, amount, fee, cx.now.timestamp())
        // Once signed the payment is in the history itself: it is no repeat of itself.
        .filter(|_| form.signing.is_none())
        .map(|act| crate::text::when(act.at, cx.now))
}

/// An address only like one from the book or the history: a planted lookalike.
fn lookalike_of(cx: &Ctx, to: &str) -> Option<String> {
    let w = cx.wallet();
    let known = w.address_book.iter().map(|s| s.address.as_str()).chain(
        w.activity
            .iter()
            .filter(|act| act.amount < 0)
            .filter_map(|act| act.address.as_deref()),
    );
    crate::text::lookalike(to, known).map(str::to_owned)
}

/// The ticks under the summary that the button waits for: the large spend (FR-7),
/// the excess from «Mixed» agreed to (P2). Returns whether the excess is agreed.
fn summary_ticks(
    ui: &mut Ui,
    a: &mut Assets,
    form: &mut SendForm,
    mixed: Option<&evolite_api::MixedQuote>,
    mixed_refused: Option<(Duffs, Duffs)>,
) -> bool {
    if form.large.is_some() && mixed_refused.is_none() {
        crate::components::checkbox(
            ui,
            a,
            &mut form.large_ticked,
            crate::components::tick_text(),
        );
    }
    match mixed {
        Some(q) => super::mixed::agreement(ui, a, form, q),
        None => true,
    }
}

/// The last look's footer: the password, the way back and «Sign and send», ready only when
/// everything the payment needs is there (which sets `send_now`). Returns whether the dialog
/// closes.
fn confirm_footer(
    ui: &mut Ui,
    a: &mut Assets,
    form: &mut SendForm,
    look: &LastLook,
    state: FooterState,
    send_now: &mut bool,
) -> bool {
    let LastLook {
        to,
        from_core,
        from_mixed,
        address,
        ..
    } = *look;
    let FooterState {
        ask_password,
        not_refused,
        mixed_ready,
        change_amount,
        signing,
        coins_kept,
    } = state;
    // Enter in the password field signs, as the button does: the row presses its
    // primary (`components::button_row`).
    // From «Mixed» refused (P4): no password, nothing to sign.
    if ask_password && not_refused {
        password_field(ui, a, form);
    }
    let mut close = false;
    crate::components::button_row_spend(ui, |ui| {
        // It is with the core: nothing to cancel any more, only its answer to wait
        // for. With an excess the way back is to the amount.
        let back = if change_amount {
            tr!("Change the amount")
        } else {
            tr!("Cancel")
        };
        if !signing && button(ui, a, back, ButtonKind::Ghost, None).clicked() {
            close = true;
        }
        // B: not while the wallet's password is paused.
        let paused = ask_password && crate::components::spend_pause(ui.ctx()).paused();
        let ready = !signing
            && !paused
            && (form.large.is_none() || form.large_ticked)
            && (!ask_password || !form.password.is_empty())
            // A contact from «Mixed» too — only to the address shown.
            && (!(from_core || (from_mixed && to.starts_with('@'))) || address.is_some())
            && coins_kept
            && mixed_ready;
        let clicked = primary_if(
            ui,
            a,
            if signing {
                tr!("Sending…")
            } else {
                tr!("Sign and send")
            },
            ready,
        )
        .clicked();
        if ready && clicked {
            *send_now = true;
            // With a password its answer decides, when it can only be this
            // payment's: `Event::Sent` says not whose it is, so with another still
            // unanswered the dialog closes and the answers go to the form.
            close = !ask_password || form.waiting > 0;
        }
    });
    close
}

/// The last look's body: where the money comes from, whom it goes to, the chosen coins' notes,
/// the note, and the warnings (public on Platform, a possible repeat).
fn confirm_body(ui: &mut Ui, a: &mut Assets, cx: &Ctx, form: &SendForm, body: ConfirmBody) {
    let p = a.p;
    let ConfirmBody {
        source,
        coin_plan,
        mixed,
        look,
        coins_gone,
        repeat,
    } = body;
    let LastLook {
        to,
        from_core,
        from_mixed,
        ..
    } = look;
    // SPV item 2a: Core coins over an hour with no new block (a line, not a ban).
    if from_core || from_mixed {
        crate::screens::stale_core_line(ui, &p, &cx.snap.sync);
    }
    let from = match coin_plan {
        // «Core · 2 of 3 coins»; all taken: «Core · 3 coins» (P1).
        Some(plan) if plan.taken < form.coins.chosen.len() => format!(
            tr!("Core · {} of {} coins"),
            plan.taken,
            form.coins.chosen.len()
        ),
        Some(plan) => format!(tr!("Core · {} coins"), plan.taken),
        // «Mixed · 2 coins» (P1).
        None if from_mixed => super::mixed::summary_from(mixed),
        None => format!(
            "{} · {}",
            source.title,
            crate::format::balance(source.duffs)
        ),
    };
    kv_row(ui, &p, tr!("From"), &from, sans(13.0, Weight::Medium));
    recipient_lines(ui, &p, form, &look);
    if form.coins.collateral_chosen() && coin_plan.is_some_and(|p| p.takes_collateral) {
        let chosen: Vec<_> = form
            .coins
            .chosen_coins()
            .into_iter()
            .filter(|c| form.coins.allowed.contains(&c.outpoint))
            .collect();
        for warning in super::coins::collateral_warnings(&chosen, cx.wallet()) {
            crate::components::danger_warning(ui, a, &warning);
        }
    }
    if let Some(plan) = coin_plan {
        if plan.dust_to_fee {
            ui.label(muted_txt(
                &p,
                &format!(
                    tr!("The change is under {} and goes to the fee."),
                    crate::format::amount(evolite_api::coin_plan::DUST)
                ),
                12.0,
            ));
        }
        let mut taken = super::coins::planned_chosen(form, plan);
        taken.truncate(plan.taken);
        if let Some(note) = super::coins::linked_note(&taken) {
            crate::components::info_notice(ui, a, &note);
        }
    }
    if let Some(outpoint) = coins_gone {
        super::coins::spent_banner(ui, a, &form.coins.coin_name(outpoint));
    }
    if let Some(note) = form.note_shown() {
        confirm_note(ui, a, &note, form.note_from_link());
    }
    // From the Platform addresses: public, unlike the pool (R-10, frame 7).
    if source.source == Source::PlatformAddress {
        crate::components::notice(
            ui,
            a,
            "eye",
            p.accent,
            tr!("The amount and both addresses will be visible to everyone on Platform."),
        );
    }
    if let Some(when) = repeat {
        crate::components::attention_notice(
            ui,
            a,
            &format!(
                tr!(
                    "Such a payment to {to} is already in the history ({when}). Check that this is not a repeat: the last one may not have arrived yet."
                ),
                to = to,
                when = when
            ),
        );
    }
}

/// What the last look shows about whom the payment goes to.
#[derive(Clone, Copy)]
struct LastLook<'a> {
    to: &'a String,
    resolved: &'a Option<ResolvedName>,
    lookalike: &'a Option<String>,
    from_core: bool,
    /// From «Mixed» — a contact is paid to their Core address for you (DIP-15),
    /// reserved only once it is signed for, so no address is shown before.
    from_mixed: bool,
    address: &'a Option<String>,
}

/// What the last look's footer reads to decide its buttons.
#[derive(Clone, Copy)]
struct FooterState {
    ask_password: bool,
    /// From «Mixed» not refused: with a refusal there is no password and nothing to sign.
    not_refused: bool,
    /// Not from «Mixed», or its plan is there and its excess agreed to.
    mixed_ready: bool,
    /// The way back goes to the amount (an excess or a refusal from «Mixed»).
    change_amount: bool,
    /// The payment is with the core, awaiting its answer.
    signing: bool,
    /// None of the chosen coins is gone since.
    coins_kept: bool,
}

/// What the last look's body shows besides the form.
#[derive(Clone, Copy)]
struct ConfirmBody<'a> {
    source: &'a SourceView,
    /// The core's plan for the chosen coins, if they are chosen.
    coin_plan: &'a Option<evolite_api::coin_plan::CoinPlan>,
    mixed: Option<&'a evolite_api::MixedQuote>,
    look: LastLook<'a>,
    /// The chosen coin gone since, if one is.
    coins_gone: Option<&'a str>,
    /// When such a payment went within the last hour, if one did.
    repeat: Option<&'a str>,
}

/// The recipient in full, and where exactly the money goes.
fn recipient_lines(ui: &mut Ui, p: &crate::theme::Palette, form: &SendForm, look: &LastLook) {
    let LastLook {
        to,
        resolved,
        lookalike,
        from_core,
        from_mixed,
        address,
    } = *look;
    ui.vertical(|ui| {
        ui.spacing_mut().item_spacing.y = 6.0;
        field_label(ui, p, tr!("Recipient"));
        // A name as it is; an address solid, as Dash writes it, in Mono Medium and
        // one colour (the designer: no heavier ends).
        if to.starts_with('@') {
            let who = match resolved.as_ref().and_then(|n| n.display.as_deref()) {
                Some(display) => format!("{to} · {display}"),
                None => to.clone(),
            };
            // A name and a display name are words: Inter SemiBold (the designer); an
            // id in them would still be in mono (`txt`).
            ui.add(crate::components::para(
                &who,
                14.0,
                Weight::SemiBold,
                p.text,
            ));
        } else {
            let marked = lookalike
                .as_deref()
                .map(|similar| crate::text::differing(to, similar))
                .unwrap_or_default();
            ui.add(
                egui::Label::new(address_job(
                    to,
                    15.0,
                    (p.text, Some(p.danger)),
                    Weight::Medium,
                    &marked,
                ))
                .wrap(),
            );
        }
        if let Some(similar) = &lookalike {
            lookalike_warning(ui, p, to, similar);
        }
        // A1: a contact from «Mixed» — where the money goes, said without an address.
        if from_mixed && let Some(label) = to.strip_prefix('@') {
            ui.add(crate::components::muted_para(
                p,
                &format!(tr!("To @{} · their Core address for you"), label),
                12.0,
            ));
        }
        // A contact from «Mixed» is paid to the address shown, as from Core.
        if from_core || (from_mixed && to.starts_with('@')) {
            match (&address, &form.preview) {
                // The recipient's own address is above already (the designer):
                // only a contact's, from its key, is said here.
                (Some(address), _) if *address != *to => {
                    // A contact (by name or id) is paid to an address of its key.
                    let line = format!(
                        tr!("to an address from the contact's key: {address}"),
                        address = address
                    );
                    // Words in Inter, the address in them in mono (`with_ids`).
                    ui.add(crate::components::muted_para(p, &line, 12.0));
                }
                (Some(_), _) => {}
                (None, Some(Err(e))) => {
                    ui.add(crate::components::danger_para(p, &send_error(e), 12.0));
                }
                (None, _) => {
                    ui.label(muted_txt(
                        p,
                        tr!("Finding the address the payment goes to…"),
                        12.0,
                    ));
                }
            }
        } else if let Some(name) = &resolved {
            ui.label(muted_txt(
                p,
                &format!(tr!("identity {} gets the credits"), name.identity_id),
                12.0,
            ));
        }
    });
}

/// Platform meters credits and address payments. Pool fees assume two Orchard actions
/// until note selection determines how many actions the transaction actually needs.
pub(super) fn estimated_fee(source: Source) -> bool {
    matches!(
        source,
        Source::Credits | Source::PlatformAddress | Source::Pool
    )
}

/// Show the same precision on the fee and the total.
pub(super) fn fee_lines(amount: Duffs, fee: Duffs, source: Source) -> FeeLines {
    let dash = crate::format::amount;
    let total = amount.saturating_add(fee);
    if estimated_fee(source) {
        FeeLines {
            label: tr!("Fee, about"),
            fee: amount_as(fee, Precision::About),
            total: amount_as(total, Precision::About),
        }
    } else {
        FeeLines {
            label: tr!("Fee, at most"),
            fee: dash(fee),
            total: dash(total),
        }
    }
}

/// The fee as the last look says it, from [`fee_lines`].
pub(super) struct FeeLines {
    pub(super) label: &'static str,
    pub(super) fee: String,
    /// The amount and the fee together.
    pub(super) total: String,
}

/// The amount, the fee and the two together. See [`fee_lines`].
/// With «Fiat rate» on, each in the currency under it, smaller (R-2, frame 4).
fn amount_lines(
    ui: &mut Ui,
    p: &crate::theme::Palette,
    (amount, fee_duffs): (Duffs, Duffs),
    source: Source,
    rate: Option<&super::currency::Rate>,
) {
    let value = mono(13.0, Weight::Medium);
    let FeeLines { label, fee, total } = fee_lines(amount, fee_duffs, source);
    kv_row(
        ui,
        p,
        tr!("Amount"),
        &crate::format::amount(amount),
        value.clone(),
    );
    if let Some(line) = super::currency::confirm_line(rate, amount) {
        small_right(ui, p, &line);
    }
    kv_row(ui, p, label, &fee, value.clone());
    if let Some(line) = super::currency::fee_line(rate, fee_duffs) {
        small_right(ui, p, &line);
    }
    divider(ui, p);
    kv_row(ui, p, tr!("In total"), &total, value);
}

/// [`amount_lines`] of a payment from «Mixed» (P1): the amount, the network's fee
/// alone, and in total everything the coins give — the excess with it, said in its block.
fn mixed_amount_lines(
    ui: &mut Ui,
    p: &crate::theme::Palette,
    q: &evolite_api::MixedQuote,
    rate: Option<&super::currency::Rate>,
) {
    let value = mono(13.0, Weight::Medium);
    let dash = crate::format::amount;
    kv_row(ui, p, tr!("Amount"), &dash(q.amount), value.clone());
    if let Some(line) = super::currency::confirm_line(rate, q.amount) {
        small_right(ui, p, &line);
    }
    kv_row(ui, p, tr!("Fee, at most"), &dash(q.fee), value.clone());
    if let Some(line) = super::currency::fee_line(rate, q.fee) {
        small_right(ui, p, &line);
    }
    divider(ui, p);
    kv_row(
        ui,
        p,
        tr!("In total"),
        &dash(q.amount + q.fee + q.excess),
        value,
    );
}

/// [`amount_lines`] of a payment from chosen coins (P1): the amount, the inputs it takes, the
/// fee at most, the change, the total.
fn coin_amount_lines(
    ui: &mut Ui,
    a: &mut Assets,
    form: &SendForm,
    (amount, plan): (Duffs, &evolite_api::coin_plan::CoinPlan),
    rate: Option<&super::currency::Rate>,
) {
    let p = a.p;
    let value = mono(13.0, Weight::Medium);
    let FeeLines { label, fee, total } = fee_lines(amount, plan.fee, Source::Core);
    kv_row(
        ui,
        &p,
        tr!("Amount"),
        &crate::format::amount(amount),
        value.clone(),
    );
    if let Some(line) = super::currency::confirm_line(rate, amount) {
        small_right(ui, &p, &line);
    }
    super::coins::confirm_inputs(ui, a, form, plan);
    kv_row(ui, &p, label, &fee, value.clone());
    if plan.change > 0 {
        kv_row(
            ui,
            &p,
            tr!("Change, to your address"),
            &crate::format::amount(plan.change),
            value.clone(),
        );
    }
    divider(ui, &p);
    kv_row(ui, &p, tr!("In total"), &total, value);
}

/// An address solid, in one `weight` and one colour (the designer, 2026-11-11: no
/// heavier ends); the characters at `marked` underlined, and in `colors.1` when given. It stays
/// whole on its line and breaks by characters only when longer than the line (egui wraps a
/// word longer than the row inside it). Left to right in every language: never mirrored.
fn address_job(
    address: &str,
    size: f32,
    (color, marked_color): (egui::Color32, Option<egui::Color32>),
    weight: Weight,
    marked: &[usize],
) -> egui::text::LayoutJob {
    let mut job = egui::text::LayoutJob::default();
    append_address(
        &mut job,
        address,
        size,
        (color, marked_color),
        weight,
        marked,
    );
    job
}

/// [`address_job`] appended to `job`.
fn append_address(
    job: &mut egui::text::LayoutJob,
    address: &str,
    size: f32,
    (color, marked_color): (egui::Color32, Option<egui::Color32>),
    weight: Weight,
    marked: &[usize],
) {
    for (i, c) in address.chars().enumerate() {
        let mark = marked.contains(&i);
        let format = egui::TextFormat {
            font_id: mono(size, weight),
            color: match (mark, marked_color) {
                (true, Some(c)) => c,
                _ => color,
            },
            underline: if mark {
                egui::Stroke::new(1.0, marked_color.unwrap_or(color))
            } else {
                egui::Stroke::NONE
            },
            ..Default::default()
        };
        job.append(&c.to_string(), 0.0, format);
    }
}

/// The look-alike warning with the earlier address in it, in reading order for a screen reader.
pub(super) fn lookalike_spoken(similar: &str) -> String {
    crate::i18n::spoken(&format!(
        tr!(
            "Careful: this address only looks like {} that you paid or saved before — the middle is different. Compare it character by character."
        ),
        similar
    ))
}

/// «Careful: this address only looks like …»: the earlier address solid, the
/// characters where it differs from the recipient's underlined. A screen reader hears the
/// sentence, the recipient's address and where they differ, not the colours.
fn lookalike_warning(ui: &mut Ui, p: &crate::theme::Palette, to: &str, similar: &str) {
    const MARK: &str = "\u{E000}";
    let logical = format!(
        tr!(
            "Careful: this address only looks like {} that you paid or saved before — the middle is different. Compare it character by character."
        ),
        MARK
    );
    let words = || egui::TextFormat {
        font_id: sans(12.0, Weight::Medium),
        color: p.danger,
        ..Default::default()
    };
    let marked = crate::text::differing(similar, to);
    // The words in Inter; where the mark is, the address in mono with its differences marked.
    let job_of = |shown: &str| {
        let mut job = egui::text::LayoutJob::default();
        for (i, line) in shown.split('\n').enumerate() {
            if i > 0 {
                job.append("\n", 0.0, words());
            }
            let (before, after) = line.split_once(MARK).unwrap_or((line, ""));
            job.append(before, 0.0, words());
            if line.contains(MARK) {
                append_address(
                    &mut job,
                    similar,
                    12.0,
                    (p.danger, None),
                    Weight::Regular,
                    &marked,
                );
            }
            job.append(after, 0.0, words());
        }
        job
    };
    // In Arabic broken in reading order first, each line measured as it is drawn,
    // the address in mono; any other text is `t` of it, wrapped by egui as before.
    let sentence = crate::components::lines_measured(
        &logical,
        &sans(12.0, Weight::Medium),
        ui.available_width(),
        |line| ui.painter().layout_job(job_of(line)).size().x,
    );
    let resp = ui.add(egui::Label::new(job_of(&sentence)).wrap());
    // For a screen reader the sentence in reading order (`spoken`), not as drawn: `t` has
    // Arabic in visual order, which would be read backwards (r1).
    let said = format!(
        "{} · {to} · {}",
        lookalike_spoken(similar),
        crate::text::positions(&crate::text::differing(to, similar))
    );
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Label, true, &said));
}

/// The wallet's password, asked in the last look.
pub(super) fn password_field(ui: &mut Ui, a: &mut Assets, form: &mut SendForm) {
    let p = &a.p.clone();
    ui.vertical(|ui| {
        ui.spacing_mut().item_spacing.y = 6.0;
        field_label(ui, p, tr!("Wallet password"));
        let field = crate::components::text_field_secret(
            ui,
            p,
            "send-password",
            &mut form.password,
            "",
            FieldKind::Password,
            |_| {},
        );
        if field.changed() {
            form.password_wrong = false;
        }
        if std::mem::take(&mut form.refocus_password) {
            field.request_focus();
        }
        // B (AC-T3): the wallet's pause, as on the unlock screen.
        let gate = crate::components::spend_pause(ui.ctx());
        if let Some(secs) = gate.left {
            crate::screens::pause::plate_plain(ui, *p, secs, gate.end.unwrap_or_default());
            crate::screens::pause::tick(ui, chrono::Local::now());
        } else {
            if form.password_wrong {
                ui.add(crate::components::danger_para(
                    p,
                    &send_error(&CoreError::WrongPassword),
                    12.0,
                ));
            }
            // The warning before a pause and the line after one, as on the unlock
            // screen.
            crate::components::secret_password::tries_lines(ui, a, gate.wrong_tries);
        }
    });
}

impl SendForm {
    /// What the form gives the payment just signed: the amount and the note leave it (not twice
    /// by a second click), kept to put back if the core refuses.
    pub(super) fn let_go_of_payment(&mut self) {
        self.signed = std::mem::take(&mut self.amount);
        // «Max» goes with it: left on, it would fill the field again from the balance the
        // payment is leaving, and «more than there is» once that balance drops.
        self.signed_max = std::mem::take(&mut self.max);
        // And its note, which is this payment's only.
        self.signed_note = std::mem::take(&mut self.note);
        self.note_cut = false;
    }

    /// [`Self::let_go_of_payment`] of a payment to `to`, as [`sign_and_send`] does it, for tests.
    #[cfg(test)]
    pub(super) fn take_for_signing(&mut self, to: &str) {
        self.sent_to = to.to_owned();
        self.last_payment += 1;
        self.waiting += 1;
        self.let_go_of_payment();
    }
}

/// The payment goes to the core, and the form lets go of it.
fn sign_and_send(
    cx: &mut Ctx,
    form: &mut SendForm,
    (from, to): (Source, String),
    (amount, rate): (Duffs, Option<&super::currency::Rate>),
    ask_password: bool,
) {
    // The rate the last look showed (none: the normal one).
    let fee_rate = super::fee::rate(cx, form, &to);
    // R-7 (AC-T-F4): the fee «at most» the last look showed, at its rate — the coins' plan
    // when coins are chosen, else Core's (the architect: always, from Core).
    let mut takes_collateral = false;
    let fee_shown = (from == Source::Core).then(|| {
        let fees = super::fee::rated(&cx.wallet().fees, fee_rate);
        let chosen = form.coins.chosen_coins();
        if chosen.is_empty() {
            let mut all = sources(cx.wallet(), &to, amount);
            super::fee::rate_core(&mut all, fee_rate, &cx.wallet().fees);
            all.iter()
                .find(|s| s.source == Source::Core)
                .map_or(fees.core_payment, |s| s.fee)
        } else {
            match super::coins::plan(&chosen, amount, form.max, &fees) {
                Ok(plan) => {
                    takes_collateral = plan.takes_collateral;
                    plan.fee
                }
                Err(_) => fees.core_payment,
            }
        }
    });
    form.sent_to = to.clone();
    // The password goes to the core and is wiped here at once.
    form.last_payment += 1;
    form.signed_identity_payment =
        (from == Source::Credits && to.starts_with('@')).then_some(form.last_payment);
    form.settled_credit = None;
    form.credit_message_owner = None;
    if form.signed_identity_payment.is_some() {
        let payer = cx
            .wallet()
            .identity
            .as_ref()
            .map(|identity| identity.id.clone());
        form.track_credit(to.clone(), amount, payer);
    }
    cx.send(Command::Spend {
        op: Spend::Send {
            // The coins chosen, «Max» spending them all; none: the wallet chooses. A collateral
            // the plan does not take is left out, so its warning and password are not asked.
            coins: form.coins.choice(form.max, takes_collateral),
            fee_rate,
            fee_shown,
            id: form.last_payment,
            from,
            to,
            amount,
            note: form.note_to_send().map(evolite_api::NoteText),
            // The rate «Summary» showed (АРХ-2): the core keeps it only if still fresh.
            rate: rate.map(super::currency::Rate::for_core),
        },
        password: ask_password.then(|| form.password.to_password()),
        ask: 0,
        large_confirmed: form.large.is_some() && form.large_ticked,
    });
    form.large_ticked = false;
    form.waiting += 1;
    form.let_go_of_payment();
    // A wrong password is said here, at its field: the dialog waits for the answer.
    form.signing = (ask_password && form.waiting == 1).then(std::time::Instant::now);
    form.password_wrong = false;
}

/// The review's summary, pinned over the password: the amount, the fee and the total as
/// the source counts them (coins, «Mixed» with its excess or its refusal, credits), and that it
/// cannot be undone.
#[allow(clippy::type_complexity)]
fn summary(
    ui: &mut Ui,
    a: &mut Assets,
    form: &mut SendForm,
    (coin_plan, mixed, mixed_refused): (
        &Option<evolite_api::coin_plan::CoinPlan>,
        &Option<evolite_api::MixedQuote>,
        Option<(Duffs, Duffs)>,
    ),
    (amount, rate, from_mixed): (Duffs, Option<&super::currency::Rate>, bool),
    (source, fee_rate): (&super::source::SourceView, Option<u64>),
) {
    let p = a.p;
    match coin_plan {
        Some(plan) => coin_amount_lines(ui, a, form, (amount, plan), rate),
        // The network's fee alone, the excess in its own block, «In total»
        // everything the coins give (P1, P2); the core's refusal instead (P4).
        None if from_mixed => match (mixed, mixed_refused) {
            (_, Some(refused)) => {
                let block = super::mixed::refused_block(ui, a, refused);
                super::mixed::reveal(form, (refused.0, true), &block);
            }
            (Some(q), None) => {
                mixed_amount_lines(ui, &p, q, rate);
                if let Some(block) = super::mixed::excess_block(ui, a, q)
                    && q.rule == evolite_api::MixedExcess::Confirm
                {
                    super::mixed::reveal(form, (q.excess, false), &block);
                }
            }
            (None, None) => {
                ui.label(muted_txt(&p, tr!("Counting the mixed coins…"), 12.0));
            }
        },
        None => amount_lines(ui, &p, (amount, source.fee), source.source, rate),
    }
    // (R-7): the rate it is signed at, in words and digits; R-3a: a fee over the
    // payment is said (one zero too many), not refused.
    if let Some(fee_rate) = fee_rate.filter(|_| source.source == Source::Core) {
        ui.label(muted_txt(&p, &super::fee::shown(fee_rate), 12.0));
        if source.fee > amount {
            ui.label(danger_txt(
                &p,
                tr!("The fee is more than the payment"),
                12.0,
            ));
        }
    }
    ui.label(muted_txt(&p, tr!("A payment cannot be undone."), 12.0));
}

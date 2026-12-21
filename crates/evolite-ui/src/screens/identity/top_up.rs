//! Topping up credits: the dialog, what it says of a top-up under way, its errors.

use super::*;
use crate::components::{
    Dialog, DialogFooter, Part, Pressed, confirmed_notice, info_notice, pending_notice, primary_if,
    warning_notice,
};
use crate::format::{Precision, amount_as};
use crate::screens::mixed_lock::{self, MixedLock, TOP_UP};
use evolite_api::{Duffs, MixedTo};

/// What the Core top-up's window is drawn from, worked out before it is drawn.
struct CoreTopUp<'a> {
    wallet: &'a Wallet,
    /// The sync, for SPV 2a's line.
    sync: &'a evolite_api::SyncInfo,
    now: chrono::DateTime<chrono::Local>,
    /// The identity as the words name it: «@name», or «identity».
    me: String,
    /// Core as sure as it is.
    core_amount: CardAmount,
    core: Option<i64>,
    /// The asset lock's Core fee.
    fee: i64,
    /// A top-up running, with its amount.
    running: Option<i64>,
    /// What «Top up» signed.
    signed: Option<SignedTopUp>,
}

/// What the middle reckoned for the summary: the amount, the Core fee, Platform's fee
/// on top, the identity's credits after and whether they are known.
type Sums = (Option<i64>, i64, i64, i64, bool);

/// What the middle reckoned of the amount, for the footer's button: the amount, too much, too
/// little.
type Checked = (Option<i64>, bool, bool);

/// What the top-up dialog shows besides its own state.
#[derive(Clone, Copy)]
pub(super) struct TopUpView<'a> {
    pub(super) wallet: &'a Wallet,
    /// The identity topped up.
    pub(super) id: &'a Identity,
    /// The sync, for SPV 2a's line.
    pub(super) sync: &'a evolite_api::SyncInfo,
    pub(super) now: chrono::DateTime<chrono::Local>,
}

/// "Top up the identity": DASH from Core into the identity's credits, what it costs and what
/// it gives. Closing the window does not stop a top-up that is running.
pub(super) fn top_up_dialog(
    ui: &mut Ui,
    a: &mut Assets,
    state: &mut IdentityState,
    view: TopUpView,
    asked: &mut Vec<Command>,
) {
    let TopUpView {
        wallet,
        id,
        sync,
        now,
    } = view;
    let running = state.topping_up();
    let Some(form) = &mut state.top_up else {
        return;
    };
    crate::format::fill_suggested(&mut form.amount, &mut form.suggested);
    // UC-7: from the pool or fully mixed coins, a body of its own in the same window.
    let from = top_up_from(form, wallet);
    if from != TopUpFrom::Core && form.signed.is_none() {
        top_up_private_dialog(ui, a, state, wallet, from, asked);
        return;
    }
    let me = id
        .name()
        .map_or_else(|| "identity".to_string(), |n| format!("@{n}"));
    let fees = &wallet.fees;
    // Core as sure as it is: not known yet, no «More than there is on Core».
    let core_amount = CardAmount::core(&wallet.balances);
    let core = core_amount.known();
    // The asset lock is one Core transaction: its fee is about a typical payment's.
    let fee = fees.core_payment;
    // What was signed stays shown while it runs and once it is done; a top-up that did
    // not go through (an error, a wrong password) gives the form back with its amount.
    let done = state
        .top_up_result
        .as_ref()
        .is_some_and(|(duffs, result)| top_up_done_text(*duffs, result).is_some());
    if form.signed.is_some() && running.is_none() && !done {
        form.signed = None;
    }
    let v = CoreTopUp {
        wallet,
        sync,
        now,
        me,
        core_amount,
        core,
        fee,
        running,
        signed: form.signed,
    };
    let mut again = false;
    let mut send = None;
    // What the middle reckoned of the amount, for the footer's button.
    let mut checked: Checked = (None, false, false);
    // What the middle reckoned for the summary.
    let mut sums: Sums = (None, fee, fees.top_up_on_top(), 0, false);
    let close = Dialog::titled("top-up", "top-up", tr!("Top up the identity"), 464.0)
        .summary()
        .show(ui, a, |ui, a, part| {
            if part == Part::Summary {
                core_summary(ui, a, &v, sums, &mut state.top_up_flow);
                return false;
            }
            if part == Part::Footer {
                return core_footer(
                    ui,
                    a,
                    &v,
                    checked,
                    &mut state.top_up_flow,
                    &mut again,
                    &mut send,
                );
            }
            (checked, sums) = core_middle(ui, a, &v, form, &state.top_up_result);
            false
        });
    if again {
        // «Top up again»: a new top-up from an empty field, on the balances of now — and from the
        // source by the order again (: a source kept from before is not this one's).
        form.signed = None;
        form.sent_from = None;
        form.amount.clear();
        form.suggested = None;
        state.top_up_result = None;
        return;
    }
    if let Some(amount) = send {
        form.signed = Some(SignedTopUp {
            amount,
            core_before: core.unwrap_or(0),
            credits_before: wallet.balances.credits,
            credits_checked: wallet.balances.credits_checked,
            fee,
            on_top: fees.top_up_on_top(),
        });
        let ask = wallet.password_each_send;
        if let Some(command) =
            state
                .top_up_flow
                .command(Spend::TopUpIdentity { amount }, ask, amount)
        {
            asked.push(command);
            state.top_up_result = None;
        }
    } else if close {
        state.top_up = None;
        state.top_up_flow.password.forget();
    }
}

/// What is agreed to, pinned over the password: the Core fee, Platform's fee, the total
/// from Core and the identity's credits after.
fn core_summary(ui: &mut Ui, a: &mut Assets, v: &CoreTopUp, sums: Sums, flow: &mut SpendFlow<i64>) {
    let p = a.p;
    let fees = &v.wallet.fees;
    let (amount, fee, on_top, after, known) = sums;
    let value = style(UI.weight(Weight::Medium).mono());
    kv_row(
        ui,
        &p,
        tr!("Core fee"),
        &amount_as(fee, Precision::About),
        value.clone(),
    );
    // The fee of Platform goes on top, the amount reaches the identity whole.
    kv_row(
        ui,
        &p,
        tr!("Platform fee"),
        &amount_as(on_top, Precision::About),
        value.clone(),
    );
    if let Some(d) = amount {
        kv_row(
            ui,
            &p,
            tr!("Total from Core"),
            &amount_as(d + on_top + fee, Precision::About),
            value.clone(),
        );
    }
    kv_row(
        ui,
        &p,
        tr!("On the identity after"),
        // Reckoned from the credits: «—» until they are checked in this run.
        &if known {
            format!(
                tr!("{} · ≈ {} operations"),
                crate::format::balance(after),
                operations(after, fees)
            )
        } else {
            "—".to_string()
        },
        value,
    );
    // FR-7: the large-spend tick with what it agrees to.
    if v.signed.is_none() {
        flow.password.summary_tick(ui, &p);
    }
}

/// The footer: the password and the buttons, always in the window. Whether it closes.
fn core_footer(
    ui: &mut Ui,
    a: &mut Assets,
    v: &CoreTopUp,
    checked: Checked,
    flow: &mut SpendFlow<i64>,
    again: &mut bool,
    send: &mut Option<i64>,
) -> bool {
    let p = a.p;
    let (amount, too_much, too_little) = checked;
    let running = v.running;
    // After «Top up» no button signs the same amount again: «Close», and
    // «Top up again» with an empty field once this one is over.
    if v.signed.is_some() {
        let mut close = false;
        crate::components::button_row(ui, |ui| {
            if button_enabled(
                ui,
                a,
                tr!("Top up again"),
                ButtonKind::Secondary,
                None,
                running.is_none(),
            )
            .clicked()
            {
                *again = true;
            }
            if button(ui, a, tr!("Close"), ButtonKind::Primary, None).clicked() {
                close = true;
            }
        });
        return close;
    }
    let ask = v.wallet.password_each_send && running.is_none();
    let entered = flow.password.field(ui, &p, "top-up-password", ask);
    let mut close = false;
    let label = match amount {
        Some(d) => format!(tr!("Top up by {}"), dash(d)),
        None => tr!("Top up").to_string(),
    };
    let ready = running.is_none()
        && amount.is_some()
        && !too_much
        && !too_little
        && flow.password.ready(ask);
    let pressed = DialogFooter::new(tr!("Cancel"), &label)
        .spend()
        .busy(running.is_some(), tr!("Topping up…"))
        .ready(ready)
        .entered(entered)
        .show(ui, a);
    if pressed == Pressed::Cancel {
        close = true;
    }
    if pressed == Pressed::Action {
        *send = amount;
    }
    close
}

/// The middle: «From», what the credits are for, the amount, what is wrong with it, the Core
/// wallet, InstantSend's words and the top-up's progress or answer. What it reckoned, for the
/// footer and the summary.
fn core_middle(
    ui: &mut Ui,
    a: &mut Assets,
    v: &CoreTopUp,
    form: &mut TopUpForm,
    result: &Option<(i64, Result<(), CoreError>)>,
) -> (Checked, Sums) {
    let p = a.p;
    let wallet = v.wallet;
    let fees = &wallet.fees;
    let signed = v.signed;
    if signed.is_none() {
        from_rows(
            ui,
            a,
            form,
            wallet,
            TopUpFrom::Core,
            v.running.is_some(),
            v.now,
        );
    }
    // SPV item 2a: Core coins over an hour with no new block.
    crate::screens::stale_core_line(ui, &p, v.sync);
    what_credits_are(ui, &p, &v.me);
    if signed.is_none() {
        amount_input(ui, &p, form, v);
    }
    // Signed: its own numbers, not the new snapshot's.
    let amount = match signed {
        Some(s) => Some(s.amount),
        None => crate::format::parse_amount(&form.amount).filter(|d| *d > 0),
    };
    let (fee, on_top) = signed.map_or((v.fee, fees.top_up_on_top()), |s| (s.fee, s.on_top));
    let (too_much, too_little) = amount_warnings(ui, &p, v, amount, (fee, on_top));
    let credits = signed.map_or(wallet.balances.credits, |s| s.credits_before);
    let after = credits.saturating_add(amount.unwrap_or(0));
    core_wallet_row(ui, a, v);
    let sums = (
        amount,
        fee,
        on_top,
        after,
        signed.is_some_and(|s| s.credits_checked)
            || (signed.is_none() && wallet.balances.credits_checked),
    );
    progress_notices(ui, a, v.running, result);
    ((amount, too_much, too_little), sums)
}

/// What the credits are for: «DASH from Core become credits of @name…».
fn what_credits_are(ui: &mut Ui, p: &crate::theme::Palette, me: &str) {
    ui.add(
        crate::components::para(
                &format!(
                    tr!("DASH from Core become credits of {me}: they pay for writes to Platform — names, contacts, profile.")
                , me = me), UI.size, UI.weight, p.muted).line_height(UI.line)
            .line_height(20.0),
    );
}

/// «How much to turn into credits»: the quick amounts and the field with «All».
fn amount_input(ui: &mut Ui, p: &crate::theme::Palette, form: &mut TopUpForm, v: &CoreTopUp) {
    let fees = &v.wallet.fees;
    ui.vertical(|ui| {
        ui.spacing_mut().item_spacing.y = 8.0;
        field_label(ui, p, tr!("How much to turn into credits"));
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            for duffs in [10_000_000, 50_000_000, 100_000_000] {
                let label = crate::format::short_number(duffs);
                let on = crate::format::parse_amount(&form.amount) == Some(duffs);
                if pill(ui, p, &label, on).clicked() {
                    form.amount = crate::format::input_text(duffs);
                }
            }
        });
        let field = amount_field(ui, p, "top-up-amount", &mut form.amount, true);
        if field.all {
            let all = v.core.unwrap_or(0) - v.fee - fees.top_up_on_top();
            form.amount = crate::format::input_text(all.max(0));
        }
    });
}

/// What is wrong with the amount, said under it: more than Core has, less than Platform takes,
/// a lock its coins cannot make. Too much (a refused lock counts), too little.
fn amount_warnings(
    ui: &mut Ui,
    p: &crate::theme::Palette,
    v: &CoreTopUp,
    amount: Option<i64>,
    (fee, on_top): (i64, i64),
) -> (bool, bool) {
    let fees = &v.wallet.fees;
    let signed = v.signed;
    let too_much = signed.is_none()
        && match (amount, v.core) {
            (Some(d), Some(core)) => crate::format::left_after(core, d + on_top, fee) < 0,
            _ => false,
        };
    if too_much {
        ui.label(text(tr!("More than there is on Core"), SMALL, p.danger));
    }
    // Platform refuses a smaller lock and its DASH stay in it.
    let least = fees.top_up_amount_least();
    let too_little = signed.is_none() && amount.is_some_and(|d| d < least);
    if too_little {
        ui.label(text(
            &format!(
                tr!("At least {} — Dash Platform takes no smaller asset lock"),
                dash(least)
            ),
            SMALL,
            p.danger,
        ));
    }
    // SPV Б2 and item 3: a lock its coins cannot make, before «Top up».
    let lock_refused = signed.is_none()
        && !too_much
        && !too_little
        && crate::screens::lock_refused_line(ui, p, fees, amount.map(|d| d + on_top));
    (too_much || lock_refused, too_little)
}

/// «From the Core wallet»: the balance as it was when signed, or as it is now behind the eye.
fn core_wallet_row(ui: &mut Ui, a: &mut Assets, v: &CoreTopUp) {
    let p = a.p;
    let value = style(UI.weight(Weight::Medium).mono());
    match v.signed {
        // The Core balance as it was when it was signed.
        Some(s) => kv_row(
            ui,
            &p,
            tr!("From the Core wallet"),
            &dash(s.core_before),
            value.clone(),
        ),
        None => crate::components::kv_row_eye_in(
            ui,
            a,
            tr!("From the Core wallet"),
            &text::core_amount(&v.wallet.balances, v.core_amount, v.now),
            value.clone(),
            v.core_amount.color(&p),
        ),
    }
}

/// How the asset lock is confirmed, and the top-up running or its answer.
fn progress_notices(
    ui: &mut Ui,
    a: &mut Assets,
    running: Option<i64>,
    result: &Option<(i64, Result<(), CoreError>)>,
) {
    let p = a.p;
    notice(
        ui,
        a,
        "instantsend",
        p.accent,
        tr!(
            "The asset lock is confirmed by InstantSend in seconds; if not, we wait for a ChainLock."
        ),
    );
    match (&running, result) {
        (Some(_), _) => pending_notice(
            ui,
            a,
            tr!(
                "Topping up: locking DASH on Core, waiting for InstantSend, Platform adds the credits — usually under a minute. You can close the window."
            ),
        ),
        (None, Some((duffs, result))) => top_up_answer(ui, a, *duffs, result),
        (None, None) => {}
    }
}

/// Above the cards: a top-up still running with its window closed, its answer, and a top-up
/// cut short with "Continue the top-up".
pub(super) fn top_up_status(
    ui: &mut Ui,
    a: &mut Assets,
    wallet: &Wallet,
    state: &mut IdentityState,
    asked: &mut Vec<Command>,
) {
    let p = a.p;
    if state.top_up.is_none() {
        match (&state.topping_up(), &state.top_up_result) {
            (Some(duffs), _) => pending_notice(
                ui,
                a,
                &format!(
                    tr!(
                        "Topping up the identity by {}: asset lock, InstantSend, Platform — usually under a minute."
                    ),
                    dash(*duffs)
                ),
            ),
            (None, Some((duffs, result))) => top_up_answer(ui, a, *duffs, result),
            (None, None) => {}
        }
    }
    let Some(unfinished) = wallet.unfinished_top_up else {
        return;
    };
    if state.topping_up().is_some() {
        return;
    }
    let (text, action) = unfinished_top_up_text(&unfinished, state.top_up_result.as_ref());
    warning_notice(ui, a, &text);
    // Continuing spends the lock already made: "password for every payment" asks too.
    let ask = wallet.password_each_send;
    let entered = state
        .resume_flow
        .password
        .field(ui, &p, "resume-top-up-password", ask);
    let ready = state.resume_flow.password.ready(ask);
    if (primary_if(ui, a, action, ready).clicked() || (entered && ready))
        && let Some(command) = state
            .resume_flow
            .command(Spend::ResumeTopUp, ask, unfinished.locked)
    {
        asked.push(command);
        state.top_up_result = None;
    }
}

/// The notice of a cut-short top-up and its button: one that can be continued, or one
/// Platform already took and whose ChainLock is awaited ("Check again"). When the last answer
/// already explains the wait, the notice does not repeat it.
pub(super) fn unfinished_top_up_text(
    unfinished: &evolite_api::UnfinishedTopUp,
    last: Option<&(evolite_api::Duffs, Result<(), CoreError>)>,
) -> (String, &'static str) {
    if unfinished.awaiting_chain_lock {
        let explained =
            matches!(last, Some((_, Err(CoreError::NotAvailable(why)))) if why != TOP_UP_SETTLED);
        let text = if explained {
            // The line follows the «Advanced» text setting.
            if crate::text::advanced() {
                format!(
                    tr!("{} of the top-up are awaiting the ChainLock of their block."),
                    dash(unfinished.locked)
                )
            } else {
                format!(
                    tr!(
                        "{} of the top-up are still waiting for final confirmation — usually a couple of minutes."
                    ),
                    dash(unfinished.locked)
                )
            }
        } else {
            format!(
                tr!(
                    "Platform has already taken the {} of the stopped top-up: the credits should be on the identity. evolite confirms it once their block gets a ChainLock, usually within a few minutes. You can top up again meanwhile."
                ),
                dash(unfinished.locked)
            )
        };
        (text, tr!("Check again"))
    } else {
        (
            format!(
                tr!(
                    "The top-up stopped: {} are already locked on Core. Continue — no new money is needed."
                ),
                dash(unfinished.locked)
            ),
            tr!("Continue the top-up"),
        )
    }
}

/// The answer to the last top-up: done, or why not with the network's words under "Details".
fn top_up_answer(
    ui: &mut Ui,
    a: &mut Assets,
    duffs: evolite_api::Duffs,
    result: &Result<(), CoreError>,
) {
    match (top_up_done_text(duffs, result), result) {
        (Some(text), _) => {
            confirmed_notice(ui, a, &text);
        }
        (None, Err(e)) => crate::components::error_notice(
            ui,
            a,
            &top_up_error(e),
            crate::text::error_details(e).as_deref(),
        ),
        (None, Ok(())) => {}
    }
}

/// Why the top-up did not go through, in words.
pub(super) fn top_up_error(e: &CoreError) -> String {
    match e {
        // The core's reason is a catalog key: the catalog adds the language's own full stop.
        CoreError::NotAvailable(why) => format!("{}.", why.trim_end_matches('.')),
        CoreError::NotSynced => {
            tr!("Wait for the sync to finish: all the wallet's coins and the masternode lists are needed.").into()
        }
        CoreError::NotEnough => tr!("Not enough DASH on Core: the amount and the fee are needed.").into(),
        CoreError::BadAmount => tr!("The amount must be more than zero.").into(),
        other => format!(
            tr!("{} If the DASH are already locked, evolite shows “Continue the top-up”."),
            crate::text::failed(tr!("Not topped up"), other)
        ),
    }
}

/// [`top_up_blocked`] on its own facts. A top-up Platform already took (only its ChainLock is
/// awaited) does not hold a new one back.
pub(super) fn top_up_blocked_by(
    has_identity: bool,
    unfinished: Option<evolite_api::UnfinishedTopUp>,
    running: bool,
) -> Option<&'static str> {
    if !has_identity {
        Some(tr!("Make an identity first"))
    } else if running {
        Some(tr!("A top-up is already running"))
    } else if unfinished.is_some_and(|u| !u.awaiting_chain_lock) {
        Some(tr!("First finish the stopped top-up"))
    } else {
        None
    }
}

/// "Top up the identity" as typed, before it is sent. It opens empty, with the «0.0000» hint
/// (the rule of no amount is put into what gets signed).
#[derive(Default)]
pub struct TopUpForm {
    /// UC-7: where it comes from, as chosen; `None`: by the order — the pool when it holds some,
    /// else fully mixed coins when there are some, else Core.
    pub from: Option<TopUpFrom>,
    pub sources_open: bool,
    /// Step 2: the core's plan for the amount from fully mixed coins.
    pub mixed: MixedLock,
    pub amount: String,
    /// An amount put in for the person (`format::fill_suggested`) until they change it: none
    /// when the form opens; a `--screen` frame with an amount sets one.
    pub suggested: Option<i64>,
    /// What «Top up» signed: shown instead of the form until «Top up again».
    pub signed: Option<SignedTopUp>,
    /// The source a top-up was sent from — kept while it runs and after its answer. The
    /// pool's balance drops by the move at once, so «by the order» (the pool only when it holds
    /// more than a top-up's fee) would turn to Core in the middle of it: Core's words over a
    /// pool move, and Core's form after it, ready for a second top-up. Chosen by hand: none.
    pub sent_from: Option<TopUpFrom>,
}

/// UC-7: where a top-up comes from.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum TopUpFrom {
    /// `Spend::TopUpFromPool`.
    Pool,
    /// `Spend::TopUpFromMixed` (step 2).
    Mixed,
    /// `Spend::TopUpIdentity`: an asset lock on Core.
    Core,
}

/// What the pool must hold for a top-up from it: its fee and at least one duff (a top-up from
/// the pool takes no asset lock, so no lock minimum): the one threshold of the choice
/// ([`pool_has`]) and of the words saying why not.
fn pool_needed(w: &Wallet) -> Duffs {
    w.fees.pool_top_up + 1
}

fn pool_has(w: &Wallet) -> bool {
    w.pool.address.is_some() && w.balances.shielded >= pool_needed(w)
}

fn mixed_has(w: &Wallet) -> Duffs {
    w.balances.mixed.map_or(0, |m| m.spendable)
}

/// The source as chosen, or by the order (UC-7): the pool, mixed coins, Core — only one that
/// holds something.
pub(super) fn top_up_from(form: &TopUpForm, w: &Wallet) -> TopUpFrom {
    // A top-up sent stays from where it was sent, whatever its move did to that balance.
    if let Some(sent) = form.sent_from {
        return sent;
    }
    let can = |f: TopUpFrom| match f {
        TopUpFrom::Pool => pool_has(w),
        TopUpFrom::Mixed => mixed_has(w) > 0,
        TopUpFrom::Core => true,
    };
    form.from.filter(|f| can(*f)).unwrap_or_else(|| {
        [TopUpFrom::Pool, TopUpFrom::Mixed]
            .into_iter()
            .find(|f| can(*f))
            .unwrap_or(TopUpFrom::Core)
    })
}

/// «From»: the source chosen and, opened, the others that hold something (UC-7: chosen by hand).
fn from_rows(
    ui: &mut Ui,
    a: &mut Assets,
    form: &mut TopUpForm,
    w: &Wallet,
    from: TopUpFrom,
    busy: bool,
    now: chrono::DateTime<chrono::Local>,
) {
    let p = a.p;
    let row = |f: TopUpFrom| -> (&'static str, &'static str, String) {
        match f {
            TopUpFrom::Pool => (
                "shield",
                tr!("From the pool"),
                crate::format::balance(w.balances.shielded),
            ),
            TopUpFrom::Mixed => (
                "shield",
                tr!("From mixed coins"),
                crate::format::balance(mixed_has(w)),
            ),
            TopUpFrom::Core => (
                "core",
                tr!("From the Core wallet"),
                text::core_amount(&w.balances, CardAmount::core(&w.balances), now),
            ),
        }
    };
    let others = [TopUpFrom::Pool, TopUpFrom::Mixed, TopUpFrom::Core]
        .into_iter()
        .filter(|f| {
            *f != from
                && match f {
                    TopUpFrom::Pool => pool_has(w),
                    TopUpFrom::Mixed => mixed_has(w) > 0,
                    TopUpFrom::Core => true,
                }
        });
    ui.vertical(|ui| {
        ui.spacing_mut().item_spacing.y = 8.0;
        field_label(ui, &p, tr!("From"));
        let (icon, title, value) = row(from);
        let clicked = crate::components::select_row(ui, a, icon, title, Some(&value)).clicked();
        if busy {
            form.sources_open = false;
        } else if clicked {
            form.sources_open = !form.sources_open;
        }
        if form.sources_open {
            for f in others {
                let (icon, title, value) = row(f);
                if crate::components::select_row(ui, a, icon, title, Some(&value)).clicked() {
                    form.from = Some(f);
                    form.sent_from = None;
                    form.sources_open = false;
                }
            }
            // Even before the first pool read starts, the list opens and explains why
            // the pool cannot pay. An unknown balance is not a shortfall.
            if from != TopUpFrom::Pool && !pool_has(w) {
                let (icon, title, value) = row(TopUpFrom::Pool);
                let waiting = w.pool.address.is_none() && !w.pool.connecting;
                let reading =
                    w.pool.connecting || (w.pool.address.is_some() && w.pool.checked_at.is_none());
                ui.add_enabled_ui(false, |ui| {
                    let balance = if waiting || reading { "—" } else { &value };
                    crate::components::select_row(ui, a, icon, title, Some(balance));
                });
                let why = if waiting {
                    tr!("The pool connects after syncing with Platform — usually a minute")
                        .to_owned()
                } else if reading {
                    tr!("Reading the pool on Platform — the first time takes a few minutes")
                        .to_owned()
                } else {
                    format!(
                        tr!("Not enough in the pool: {} are needed, there are {}."),
                        crate::format::amount(pool_needed(w)),
                        crate::format::amount(w.balances.shielded)
                    )
                };
                info_notice(ui, a, &why);
            }
        }
    });
}

/// UC-7: a top-up from the pool (`TopUpFromPool`) or from fully mixed coins (`TopUpFromMixed`,
/// R-M1): «From», the amount, «Exactly from denominations» with «Take» for mixed coins, the plan;
/// once done, its answer and «Done».
#[allow(
    clippy::too_many_lines,
    reason = "kept as one piece when the rule came in; split it when it next changes"
)]
fn top_up_private_dialog(
    ui: &mut Ui,
    a: &mut Assets,
    state: &mut IdentityState,
    wallet: &Wallet,
    from: TopUpFrom,
    asked: &mut Vec<Command>,
) {
    let running = state.topping_up();
    let busy = running.is_some();
    let fees = &wallet.fees;
    let least = fees.top_up_amount_least();
    let done = state
        .top_up_result
        .as_ref()
        .is_some_and(|(duffs, result)| top_up_done_text(*duffs, result).is_some());
    let answer = state.top_up_result.clone();
    let flow = &mut state.top_up_flow;
    let Some(form) = state.top_up.as_mut() else {
        return;
    };
    let amount = crate::format::parse_amount(&form.amount).filter(|d| *d > 0);
    if from == TopUpFrom::Mixed
        && !done
        && let Some(d) = amount
        && let Some(command) = form.mixed.ask_in(ui.ctx(), TOP_UP, MixedTo::TopUp, d)
    {
        asked.push(command);
    }
    let credits = wallet.balances.credits;
    let checked = wallet.balances.credits_checked;
    let now = chrono::Local::now();
    let mut send = None;
    let shell = Dialog::titled("top-up", "top-up", tr!("Top up the identity"), 464.0).summary();
    let close = shell.show(ui, a, |ui, a, part| {
        let p = a.p;
        let value = style(UI.weight(Weight::Medium).mono());
        match part {
            Part::Summary => {
                if done {
                    return false;
                }
                match from {
                    TopUpFrom::Mixed => {
                        if let Some(d) = amount {
                            mixed_lock::plan_lines(ui, a, &mut form.mixed, MixedTo::TopUp, d);
                        }
                    }
                    // The fee as the pool's are promised — at most, never a bare
                    // «≈» the network may beat (it took 0.00111 of a declared 0.0011436); it
                    // comes from the pool on top, so the identity gets the amount itself.
                    _ => kv_row(
                        ui,
                        &p,
                        tr!("Platform fee"),
                        &amount_as(fees.pool_top_up, Precision::UpTo),
                        value.clone(),
                    ),
                }
                kv_row(
                    ui,
                    &p,
                    tr!("On the identity after"),
                    &if checked {
                        crate::format::balance(credits.saturating_add(amount.unwrap_or(0)))
                    } else {
                        "—".to_string()
                    },
                    value,
                );
                flow.password.summary_tick(ui, &p);
                false
            }
            Part::Footer => {
                if done {
                    let mut close = false;
                    crate::components::button_row(ui, |ui| {
                        close = button(ui, a, tr!("Done"), ButtonKind::Primary, None).clicked();
                    });
                    return close;
                }
                let ask = wallet.password_each_send && !busy;
                let entered = flow.password.field(ui, &p, "top-up-password", ask);
                let mut close = false;
                let fits = amount.is_some_and(|d| match from {
                    TopUpFrom::Mixed => d >= least && form.mixed.ready(MixedTo::TopUp, d),
                    _ => d + fees.pool_top_up <= wallet.balances.shielded,
                });
                let label = match amount {
                    Some(d) => format!(tr!("Top up by {}"), dash(d)),
                    None => tr!("Top up").to_string(),
                };
                let ready = !busy && fits && flow.password.ready(ask);
                let pressed = DialogFooter::new(tr!("Cancel"), &label)
                    .spend()
                    .busy(busy, tr!("Topping up…"))
                    .ready(ready)
                    .entered(entered)
                    .show(ui, a);
                if pressed == Pressed::Cancel {
                    close = true;
                }
                if pressed == Pressed::Action {
                    send = amount;
                }
                close
            }
            Part::Middle => {
                if done {
                    if let Some((duffs, result)) = &answer {
                        top_up_answer(ui, a, *duffs, result);
                    }
                    return false;
                }
                from_rows(ui, a, form, wallet, from, busy, now);
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 8.0;
                    field_label(ui, &p, tr!("How much to turn into credits"));
                    amount_field(ui, &p, "top-up-amount", &mut form.amount, false);
                });
                match from {
                    TopUpFrom::Mixed => {
                        if amount.is_some_and(|d| d < least) {
                            ui.label(text(
                                &format!(
                                    tr!("At least {} — Dash Platform takes no smaller asset lock"),
                                    dash(least)
                                ),
                                SMALL,
                                p.danger,
                            ));
                        }
                        match amount.and_then(|d| form.mixed.quote_for(MixedTo::TopUp, d)) {
                            Some(Ok(q)) => {
                                let q = q.clone();
                                if let Some(take) = mixed_lock::exactly_hint(ui, a, &q) {
                                    form.amount = crate::format::input_text(take);
                                }
                            }
                            Some(Err(e)) => {
                                ui.label(text(&mixed_lock::error_text(e), SMALL, p.danger));
                            }
                            None => {}
                        }
                    }
                    _ => {
                        if amount.is_some_and(|d| d + fees.pool_top_up > wallet.balances.shielded) {
                            ui.label(text(tr!("More than there is in the pool"), SMALL, p.danger));
                        }
                    }
                }
                if let Some((duffs, result @ Err(_))) = &answer {
                    top_up_answer(ui, a, *duffs, result);
                }
                false
            }
        }
    });
    if let Some(amount) = send {
        let op = match from {
            TopUpFrom::Mixed => Spend::TopUpFromMixed {
                amount,
                accept_excess: form.mixed.accept_excess(MixedTo::TopUp, amount),
            },
            _ => Spend::TopUpFromPool { amount },
        };
        let ask = wallet.password_each_send;
        if let Some(command) = flow.command(op, ask, amount) {
            asked.push(command);
            state.top_up_result = None;
            // From here on, from where it was sent.
            form.sent_from = Some(from);
        }
    } else if close && !busy {
        state.top_up = None;
        state.top_up_result = None;
        state.top_up_flow.password.forget();
    }
}

/// A top-up as it was signed: its amount and the balances and fees it was reckoned on.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SignedTopUp {
    pub amount: i64,
    pub core_before: i64,
    pub credits_before: i64,
    pub credits_checked: bool,
    pub fee: i64,
    pub on_top: i64,
}

/// The core's answer to a top-up whose lock Platform took on an earlier attempt: the same
/// catalog key as `top_up_settled_text` in evolite-core `real/chain.rs`.
pub(super) const TOP_UP_SETTLED: &str = tr!(
    "Platform says it took these DASH on an earlier attempt, so the credits are already on the identity. No new money is needed"
);

/// The top-up is done: what to say. `None`: it did not go through ([`top_up_error`]). A lock
/// taken on an earlier attempt is done too, but no credits were added by this one (review).
pub(super) fn top_up_done_text(
    duffs: evolite_api::Duffs,
    result: &Result<(), CoreError>,
) -> Option<String> {
    match result {
        // At least the amount: what Platform does not take of its fee on top
        // comes too; the exact sum is on the line in History.
        Ok(()) => Some(format!(
            tr!(
                "Credits added: at least +{}. What Platform did not take of its fee is added too: the exact sum is on the line in History."
            ),
            dash(duffs)
        )),
        Err(CoreError::NotAvailable(why)) if why == TOP_UP_SETTLED => Some(format!("{why}.")),
        Err(_) => None,
    }
}

/// Why "Top up" cannot start now, if it cannot.
pub(super) fn top_up_blocked(wallet: &Wallet, state: &IdentityState) -> Option<&'static str> {
    top_up_blocked_by(
        wallet.identity.is_some(),
        wallet.unfinished_top_up,
        state.topping_up().is_some(),
    )
}

pub(super) fn open_top_up(state: &mut IdentityState) {
    state.open_top_up();
}

#[cfg(all(test, feature = "dev-tools"))]
mod tests {
    use super::*;
    use egui::accesskit::Role;
    use egui_kittest::Harness;
    use egui_kittest::kittest::{NodeT, Queryable};

    struct Sources {
        wallet: Wallet,
        form: TopUpForm,
        busy: bool,
    }

    fn click(kit: &mut Harness<'_, Sources>, source: &str) {
        kit.query_all_by(|n| {
            n.role() == Role::ComboBox && n.label().is_some_and(|l| l.starts_with(source))
        })
        .next()
        .expect("source row")
        .click();
        kit.run_steps(3);
    }

    #[test]
    fn sources_open_before_the_pool_connects_and_stay_locked_during_a_top_up() {
        let now = chrono::Local::now();
        let mut wallet = evolite_core::scenario::Scenario::default()
            .snapshot(now.timestamp())
            .wallet
            .expect("demo wallet");
        wallet.balances.mixed = None;
        wallet.balances.shielded = 0;
        wallet.pool.address = None;
        wallet.pool.checked_at = None;
        wallet.pool.connecting = false;
        let mut assets = Assets {
            p: crate::theme::DARK,
            icons: crate::icons::Icons::load(),
            avatars: Default::default(),
        };
        let mut kit = Harness::new_ui_state(
            |ui, s: &mut Sources| {
                if ui.ctx().cumulative_frame_nr() == 0 {
                    crate::theme::install_fonts(ui.ctx(), crate::i18n::Lang::En, false);
                    return;
                }
                let from = top_up_from(&s.form, &s.wallet);
                from_rows(ui, &mut assets, &mut s.form, &s.wallet, from, s.busy, now);
            },
            Sources {
                wallet,
                form: TopUpForm::default(),
                busy: false,
            },
        );
        kit.run_steps(3);
        let says = |kit: &Harness<'_, Sources>, words: &str| {
            kit.query_all_by(|n| n.value().is_some_and(|v| v.contains(words)))
                .next()
                .is_some()
        };
        click(&mut kit, "From the Core wallet");
        assert!(kit.state().form.sources_open);
        assert!(says(&kit, "The pool connects after syncing with Platform"));
        click(&mut kit, "From the pool");
        assert_eq!(kit.state().form.from, None);

        kit.state_mut().wallet.pool.connecting = true;
        kit.run_steps(2);
        assert!(says(&kit, "Reading the pool on Platform"));
        let w = &mut kit.state_mut().wallet;
        w.pool.connecting = false;
        w.pool.address = Some("tdash1zexample".into());
        kit.run_steps(2);
        assert!(says(&kit, "Reading the pool on Platform"));
        click(&mut kit, "From the pool");
        assert_eq!(kit.state().form.from, None);

        let s = kit.state_mut();
        s.form.from = Some(TopUpFrom::Core);
        s.wallet.pool.checked_at = Some(now.timestamp());
        s.wallet.balances.shielded = pool_needed(&s.wallet);
        kit.run_steps(2);
        click(&mut kit, "From the pool");
        assert_eq!(kit.state().form.from, Some(TopUpFrom::Pool));
        assert!(!kit.state().form.sources_open);

        click(&mut kit, "From the pool");
        assert!(kit.state().form.sources_open);
        kit.state_mut().form.sent_from = Some(TopUpFrom::Pool);
        kit.state_mut().busy = true;
        kit.run_steps(2);
        assert!(!kit.state().form.sources_open);
        click(&mut kit, "From the pool");
        assert!(!kit.state().form.sources_open);
        assert_eq!(kit.state().form.sent_from, Some(TopUpFrom::Pool));
    }
}

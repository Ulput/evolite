//! «Top up the Platform address» (frame 22) and «Check the top-up» (22b): one dialog, the form
//! counting what the address gets and what leaves Core, then the review with the password and
//! «Sign and top up» (BUG-42: the password on the review, not in the form). Long dialogs keep
//! their header and footer in the window (BUG-122).

use super::{FundAddressState, FundForm};
use crate::components::{
    Assets, CardAmount, DialogFooter, Part, Pressed, SpendPassword, amount_field, divider,
    field_label, kv_mono, kv_row, muted_txt, notice,
};
use crate::format::{Precision, amount as dash, amount_as};
use crate::screens::txt;
use crate::theme::{Palette, Weight, mono};
use egui::Ui;
use evolite_api::address_fund::{FundPlan, FundRefusal, fund_plan};
use evolite_api::{Command, Duffs, Spend, Wallet};

/// The plan for what is typed, or why it cannot be (none while nothing is typed).
type Plan = Option<Result<FundPlan, FundRefusal>>;

/// What Core can pay with: its balance less what no payment can sign for yet (BUG-142).
fn spendable(wallet: &Wallet) -> Duffs {
    wallet
        .balances
        .core
        .saturating_sub(wallet.fees.core_unsignable)
        .max(0)
}

/// The plan for what is typed, as the core will make it (AC-T2).
pub(super) fn plan_of(form: &FundForm, wallet: &Wallet) -> Option<Result<FundPlan, FundRefusal>> {
    let amount = crate::format::parse_amount(&form.amount).filter(|d| *d > 0)?;
    Some(fund_plan(amount, false, spendable(wallet), &wallet.fees))
}

/// What the dialog's buttons asked for this frame, done once it is drawn.
#[derive(Default)]
struct Asked {
    /// «Sign and top up»: the amount that arrives at least.
    send: Option<Duffs>,
    /// «Back» from the review to the form.
    back: bool,
    /// «Review» from the form.
    to_review: bool,
}

/// The dialog while `state.form` is open. Sends `FundAddress` from the review.
pub fn fund_dialog(
    ui: &mut Ui,
    a: &mut Assets,
    state: &mut FundAddressState,
    wallet: &Wallet,
    sync: &evolite_api::SyncInfo,
    now: chrono::DateTime<chrono::Local>,
    asked: &mut Vec<Command>,
) {
    let Some(form) = &mut state.form else {
        return;
    };
    crate::format::fill_suggested(&mut form.amount, &mut form.suggested);
    let review = form.review;
    let plan = plan_of(form, wallet);
    // SPV Б2 and item 3: a lock its coins cannot make, before «Review».
    let lock_refusal = match plan {
        Some(Ok(plan)) => evolite_core::lock_words::lock_refusal(wallet.fees.lock_coins(plan.lock)),
        _ => None,
    };
    let core_amount = CardAmount::core(&wallet.balances);
    let mut buttons = Asked::default();
    let title = if review {
        tr!("Check the top-up")
    } else {
        tr!("Top up the Platform address")
    };
    let password = &mut state.flow.password;
    let close = crate::components::Dialog::titled("fund-address", "top-up", title, 464.0)
        .summary()
        .show(ui, a, |ui, a, part| {
            let p = a.p;
            if part == Part::Summary {
                if review {
                    review_summary(ui, &p, plan, wallet, password);
                }
                return false;
            }
            if part == Part::Footer {
                if review {
                    review_footer(ui, a, wallet, password, plan, &lock_refusal, &mut buttons);
                    return false;
                }
                return form_footer(ui, a, plan, &lock_refusal, &mut buttons);
            }
            // SPV item 2a: Core coins over an hour with no new block, in the review.
            if review {
                crate::screens::stale_core_line(ui, &p, sync);
            }
            if review {
                review_from_to(ui, &p, wallet);
            } else {
                let view = AmountView {
                    wallet,
                    plan,
                    lock_refusal: &lock_refusal,
                    core_amount,
                    now,
                };
                form_amount(ui, a, form, view);
            }
            if !review {
                costs(ui, &p, review, plan, wallet);
            }
            visible_notice(ui, a, review);
            false
        });
    after_buttons(state, wallet, &buttons, close, asked);
}

/// BUG-249: what it costs and what arrives — the review's summary, pinned over the
/// password; the form's middle.
fn costs(ui: &mut Ui, p: &Palette, review: bool, plan: Plan, wallet: &Wallet) {
    let value = mono(13.0, Weight::Medium);
    let plan_now = plan.and_then(Result::ok);
    if review && let Some(plan) = plan_now {
        kv_row(
            ui,
            p,
            tr!("Arrives at the address, at least"),
            &dash(plan.arrives_at_least),
            value.clone(),
        );
    }
    kv_row(
        ui,
        p,
        tr!("Processing on Platform"),
        &amount_as(wallet.fees.address_fund_on_top(), Precision::About),
        value.clone(),
    );
    ui.label(muted_txt(
        p,
        tr!("Whatever is not needed stays on the address."),
        12.0,
    ));
    let core_fee = plan_now.map_or(wallet.fees.core_payment, |plan| plan.core_fee);
    kv_row(
        ui,
        p,
        tr!("Core fee"),
        &amount_as(core_fee, Precision::About),
        value.clone(),
    );
    divider(ui, p);
    kv_row(
        ui,
        p,
        tr!("Total from Core"),
        &plan_now.map_or_else(
            || "—".to_owned(),
            |plan| amount_as(plan.total, Precision::About),
        ),
        value,
    );
}

/// The review's pinned summary (22b): the costs, what signing does, the large-spend tick.
fn review_summary(
    ui: &mut Ui,
    p: &Palette,
    plan: Plan,
    wallet: &Wallet,
    password: &mut SpendPassword,
) {
    costs(ui, p, true, plan, wallet);
    ui.label(muted_txt(
        p,
        tr!("The DASH are locked in Core for Platform. Once signed, this cannot be undone; if the connection drops, evolite continues from the same place."),
        12.0,
    ));
    // FEAT-0004 FR-7: the large-spend tick with what it agrees to.
    password.summary_tick(ui, p);
}

/// The review's footer: its password and «Back» / «Sign and top up».
fn review_footer(
    ui: &mut Ui,
    a: &mut Assets,
    wallet: &Wallet,
    password: &mut SpendPassword,
    plan: Plan,
    lock_refusal: &Option<String>,
    buttons: &mut Asked,
) {
    let p = a.p;
    // The password of the review (22b), always asked when the setting asks.
    let ask = wallet.password_each_send;
    let entered = password.field(ui, &p, "fund-address-password", ask);
    let ready = matches!(plan, Some(Ok(_))) && lock_refusal.is_none() && password.ready(ask);
    let pressed = DialogFooter::new(tr!("Back"), tr!("Sign and top up"))
        .spend()
        .ready(ready)
        .entered(entered)
        .show(ui, a);
    if pressed == Pressed::Cancel {
        buttons.back = true;
    }
    if pressed == Pressed::Action
        && let Some(Ok(plan)) = plan
    {
        buttons.send = Some(plan.arrives_at_least);
    }
}

/// The form's footer: «Cancel» / «Review». Returns whether «Cancel» was pressed.
fn form_footer(
    ui: &mut Ui,
    a: &mut Assets,
    plan: Plan,
    lock_refusal: &Option<String>,
    buttons: &mut Asked,
) -> bool {
    let mut close = false;
    let ready = matches!(plan, Some(Ok(_))) && lock_refusal.is_none();
    let pressed = crate::components::DialogFooter::new(tr!("Cancel"), tr!("Review"))
        .spend()
        .ready(ready)
        .show(ui, a);
    if pressed == Pressed::Cancel {
        close = true;
    }
    if pressed == Pressed::Action {
        buttons.to_review = true;
    }
    close
}

/// The review's «From» Core and «To» this wallet's Platform address.
fn review_from_to(ui: &mut Ui, p: &Palette, wallet: &Wallet) {
    kv_mono(
        ui,
        p,
        tr!("From"),
        &format!("Core · {}", dash(wallet.balances.core)),
    );
    field_label(ui, p, tr!("To · this wallet's Platform address"));
    // Whole and solid, as every address on a review (FEAT-0035), in the monospace
    // font: Inter draws «x» between digits as «×» (the designer).
    ui.label(
        egui::RichText::new(&wallet.platform_address)
            .font(mono(13.0, Weight::Medium))
            .color(p.text),
    );
}

/// The form's middle: what the top-up does, the amount with «Max», its limit line, a lock
/// refusal and what Core has.
fn form_amount(ui: &mut Ui, a: &mut Assets, form: &mut FundForm, view: AmountView) {
    let AmountView {
        wallet,
        plan,
        lock_refusal,
        core_amount,
        now,
    } = view;
    let p = a.p;
    ui.add(
        crate::components::muted_para(
            &p,
            &format!(
                tr!("DASH from Core go to this wallet's Platform address: {}. From it you can pay to Platform addresses, top up identities and withdraw to Core."),
                crate::i18n::own(&crate::text::whole(&wallet.platform_address))
            ),
            13.0,
        )
        .line_height(20.0),
    );
    ui.vertical(|ui| {
        ui.spacing_mut().item_spacing.y = 8.0;
        field_label(ui, &p, tr!("How much to credit"));
        let field = amount_field(ui, &p, "fund-address-amount", &mut form.amount, true);
        if field.all {
            let most = match fund_plan(0, true, spendable(wallet), &wallet.fees) {
                Ok(plan) => plan.arrives_at_least,
                Err(_) => 0,
            };
            form.amount = crate::format::input_text(most.max(0));
        }
    });
    let (line, color) = match plan {
        Some(Err(FundRefusal::NotEnough { .. })) => {
            (tr!("More than there is on Core").to_owned(), p.danger)
        }
        Some(Err(FundRefusal::BelowLeast { least })) => (
            format!(tr!("At least {} to the address"), dash(least)),
            p.danger,
        ),
        _ => (
            format!(
                tr!("At least {} to the address"),
                dash(wallet.fees.address_fund_least())
            ),
            p.muted,
        ),
    };
    ui.label(txt(&line, 12.0, Weight::Regular, color));
    if let Some(words) = lock_refusal {
        ui.add(crate::components::danger_para(&p, words, 12.0).line_height(18.0));
    }
    crate::components::kv_row_eye_in(
        ui,
        a,
        tr!("From the Core wallet"),
        &crate::text::core_amount(&wallet.balances, core_amount, now),
        mono(13.0, Weight::Medium),
        core_amount.color(&p),
    );
}

/// What the form's middle shows besides the form.
#[derive(Clone, Copy)]
struct AmountView<'a> {
    wallet: &'a Wallet,
    plan: Plan,
    /// Why the coins cannot make the lock, if they cannot.
    lock_refusal: &'a Option<String>,
    core_amount: CardAmount,
    now: chrono::DateTime<chrono::Local>,
}

/// «The amount on the Platform address will be visible to everyone», with the confirmation
/// times on the form.
fn visible_notice(ui: &mut Ui, a: &mut Assets, review: bool) {
    let p = a.p;
    if review {
        notice(
            ui,
            a,
            "eye",
            p.muted,
            tr!("The amount on the Platform address will be visible to everyone."),
        );
    } else {
        notice(
            ui,
            a,
            "eye",
            p.muted,
            tr!(
                "The amount on the Platform address will be visible to everyone. Confirmation: InstantSend in seconds, otherwise ChainLock up to ~2.5 min."
            ),
        );
    }
}

/// What the buttons asked for, done once the dialog is drawn: send, back, review or close.
fn after_buttons(
    state: &mut FundAddressState,
    wallet: &Wallet,
    buttons: &Asked,
    close: bool,
    asked: &mut Vec<Command>,
) {
    if let Some(amount) = buttons.send {
        let ask = wallet.password_each_send;
        state.close_result();
        if let Some(command) = state
            .flow
            .command(Spend::FundAddress { amount }, ask, amount)
        {
            asked.push(command);
            state.steps_open = true;
            state.form = None;
        }
    } else if buttons.back {
        if let Some(form) = &mut state.form {
            form.review = false;
        }
        state.flow.password.forget();
    } else if buttons.to_review {
        if let Some(form) = &mut state.form {
            form.review = true;
        }
    } else if close {
        state.form = None;
        state.flow.password.forget();
    }
}

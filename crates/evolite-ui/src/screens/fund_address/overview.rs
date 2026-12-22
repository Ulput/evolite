//! The funding on the Overview: the steps while it runs (frame 23), the stopped one with
//! «Continue the top-up» and its dialog (24, 24b), and what it credited (25).

use super::{FundAddressState, FundForm};
use crate::components::{
    Assets, ButtonKind, Dialog, DialogFooter, Part, Pressed, StepState, button, divider,
    field_label, kv_row, muted_txt, notice_closable, numbered_step_at, numbered_step_then,
    warning_notice,
};
use crate::context::Ctx;
use crate::format::{Precision, amount as dash, amount_as};
use crate::screens::Screen;
use crate::theme::{Weight, mono};
use egui::Ui;
use evolite_api::{Spend, Wallet};

impl FundAddressState {
    /// «Top up from Core ›» on the Platform address tile: opens the form.
    pub fn open(&mut self) {
        self.form = Some(FundForm::default());
        self.close_result();
    }

    /// Whether a new funding may be started: none running, none stopped that holds it back (24:
    /// the tile's action is dim and inactive then). A stopped one whose «Continue» failed holds
    /// nothing back.
    pub fn may_start(&self, wallet: &Wallet) -> bool {
        self.running().is_none()
            && !wallet
                .unfinished_address_top_up
                .as_ref()
                .is_some_and(|u| u.holds_back)
    }
}

/// What the Overview shows of a funding, above «Total»: the stopped one with its button (24),
/// the answer (25, or why not), and the dialogs (22/22b, 23, 24b).
pub fn on_overview(ui: &mut Ui, a: &mut Assets, cx: &mut Ctx, state: &mut FundAddressState) {
    let wallet = cx.wallet().clone();
    let mut asked = Vec::new();
    match state.result() {
        Some((duffs, Ok(()))) => {
            let answer = notice_closable(
                ui,
                a,
                "confirmed",
                &format!(
                    tr!("Credited to the Platform address: {}"),
                    format!("+{}", dash(duffs))
                ),
                tr!(
                    "In History — “Transfer from Core to the Platform address”. The amount on the address is visible to everyone."
                ),
                Some(("chevron-right", tr!("Open in History"))),
            );
            if answer.action {
                cx.go(Screen::Activity);
            }
            if answer.closed || answer.action {
                state.close_result();
            }
        }
        Some((_, Err(e))) => {
            let text = crate::text::failed(tr!("The Platform address was not topped up"), e);
            let answer = notice_closable(ui, a, "warning", &text, "", None);
            if answer.closed {
                state.close_result();
            }
        }
        None => {}
    }
    if let Some(unfinished) = &wallet.unfinished_address_top_up
        && state.running().is_none()
    {
        warning_notice(
            ui,
            a,
            &format!(
                tr!(
                    "The top-up of the Platform address stopped: {} are already locked in Core. Continue — no new money is needed."
                ),
                dash(unfinished.locked)
            ),
        );
        if button(ui, a, tr!("Continue the top-up"), ButtonKind::Primary, None).clicked() {
            state.resume_open = true;
        }
    }
    super::fund_dialog(ui, a, state, &wallet, &cx.snap.sync, cx.now, &mut asked);
    if state.running().is_some() && state.steps_open {
        steps_dialog(ui, a, state, &wallet);
    }
    if state.resume_open {
        resume_dialog(ui, a, state, &wallet, &mut asked);
    }
    for command in asked {
        cx.send(command);
    }
}

/// «Topping up the Platform address» (23): the three steps, the one under way, and «Hide».
fn steps_dialog(ui: &mut Ui, a: &mut Assets, state: &mut FundAddressState, wallet: &Wallet) {
    let Some(amount) = state.running() else {
        return;
    };
    // Step 1 is done once the lock is made: the snapshot holds it, not taken yet.
    let locked = state
        .resume_review
        .as_ref()
        .or(wallet.unfinished_address_top_up.as_ref())
        .map(|u| u.locked);
    let current = Some(if locked.is_some() { 2 } else { 1 });
    let shell = Dialog::titled(
        "fund-address-steps",
        "top-up",
        tr!("Topping up the Platform address"),
        464.0,
    )
    .hide_top(tr!("Hide"));
    let close = shell.show_middle(ui, a, |ui, a| {
            let p = a.p;
            numbered_step_at(
                ui,
                a,
                1,
                tr!("Asset lock in Core"),
                &format!(
                    tr!("{} locked for Platform"),
                    // The lock itself, not with the Core fee (the designer, 2026-11-14).
                    dash(locked.unwrap_or(amount + wallet.fees.address_fund_on_top()))
                ),
                StepState::of(1, current),
            );
            numbered_step_at(
                ui,
                a,
                2,
                tr!("Confirmation"),
                tr!(
                    "InstantLock or ChainLock: waiting for InstantSend, if it does not come, ChainLock up to ~2.5 min"
                ),
                StepState::of(2, current),
            );
            // The address under the words, in the monospace font: Inter draws «x» between digits
            // as «×» (the designer, -design).
            numbered_step_then(
                ui,
                a,
                3,
                tr!("Credit to the address"),
                &format!(
                    tr!("Platform checks the lock and credits at least {} to the address"),
                    dash(amount)
                ),
                StepState::of(3, current),
                |ui| {
                    let address = state.resume_review.as_ref()
                        .map_or(wallet.platform_address.as_str(), |u| u.address.as_str());
                    ui.label(
                        egui::RichText::new(address)
                            .font(mono(12.0, Weight::Regular))
                            .color(p.muted),
                    );
                },
            );
            divider(ui, &p);
            ui.label(muted_txt(&p, tr!("You can hide the window: the top-up goes on. If the connection drops after step 1, the money is not lost: evolite shows “Continue” on the Overview and finishes from the same place."), 12.0));
            false
        });
    if close {
        state.steps_open = false;
    }
}

/// «Continue the top-up» (24b): what is already locked, what will arrive, the password and
/// «Sign and continue».
fn resume_dialog(
    ui: &mut Ui,
    a: &mut Assets,
    state: &mut FundAddressState,
    wallet: &Wallet,
    asked: &mut Vec<evolite_api::Command>,
) {
    let Some(unfinished) = wallet.unfinished_address_top_up.as_ref().filter(|current| {
        state
            .resume_review
            .as_ref()
            .is_none_or(|review| review == *current)
    }) else {
        state.resume_open = false;
        state.resume_review = None;
        state.resume.password.forget();
        return;
    };
    if state.resume_review.is_none() {
        state.resume_review = Some(unfinished.clone());
    }
    let ask = wallet.password_each_send;
    let mut go = false;
    let shell = crate::components::Dialog::titled(
        "fund-address-resume",
        "top-up",
        tr!("Continue the top-up"),
        464.0,
    )
    .summary();
    let close = shell.show(ui, a, |ui, a, part| {
            let p = a.p;
            // What is agreed to, pinned over the password: what arrives at the address
            // and what Platform keeps of the lock.
            if part == Part::Summary {
                // What the lock brings, as the review says it (the designer): the lock less what
                // Platform keeps of it — more without an InstantLock.
                let on_top = unfinished.on_top;
                let value = mono(13.0, Weight::Medium);
                kv_row(
                    ui,
                    &p,
                    tr!("Arrives at the address, at least"),
                    &dash((unfinished.locked - on_top).max(0)),
                    value.clone(),
                );
                kv_row(
                    ui,
                    &p,
                    tr!("Processing on Platform"),
                    &amount_as(on_top, Precision::About),
                    value,
                );
                // FR-7: the large-spend tick with what it agrees to.
                state.resume.password.summary_tick(ui, &p);
                return false;
            }
            if part == Part::Footer {
                let entered =
                    state
                        .resume
                        .password
                        .field(ui, &p, "fund-address-resume-password", ask);
                let ready = state.resume.password.ready(ask);
                let mut close = false;
                let pressed = DialogFooter::new(tr!("Cancel"), tr!("Sign and continue"))
                    .spend()
                    .ready(ready)
                    .entered(entered)
                    .show(ui, a);
                if pressed == Pressed::Cancel {
                    close = true;
                }
                if pressed == Pressed::Action {
                    go = true;
                }
                return close;
            }
            ui.add(
                crate::components::muted_para(
                    &p,
                    &format!(
                        tr!("{} are already locked in Core for this wallet's Platform address. evolite sends this lock to Platform — no new money is needed."),
                        dash(unfinished.locked)
                    ),
                    13.0,
                )
                .line_height(20.0),
            );
            // Where it goes (AC-T2): the address it was signed for, or — after a restore,
            // with no record of it — the one it will go to now; as the review shows it.
            field_label(ui, &p, tr!("To · this wallet's Platform address"));
            ui.label(
                egui::RichText::new(&unfinished.address)
                    .font(mono(13.0, Weight::Medium))
                    .color(p.text),
            );
            ui.label(muted_txt(&p, tr!("Whatever is not needed stays on the address."), 12.0));
            // As far from the password as 22b's groups are (the designer).
            ui.add_space(8.0);
            false
        });
    if go {
        let expected = unfinished.locked.saturating_sub(unfinished.on_top);
        state.close_result();
        if let Some(command) = state.resume.command(
            Spend::ResumeFundAddress {
                lock: unfinished.lock.clone(),
                address: unfinished.address.clone(),
                locked: unfinished.locked,
            },
            ask,
            expected,
        ) {
            asked.push(command);
            state.resume_open = false;
            state.steps_open = true;
        }
    } else if close {
        state.resume_open = false;
        state.resume_review = None;
        state.resume.password.forget();
    }
}

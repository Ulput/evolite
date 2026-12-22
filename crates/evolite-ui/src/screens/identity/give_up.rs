//! «Give up the name…» on one of the identity's own names, as the designer drew it:
//! one window — the network's choices read, free or close
//! chosen by the person (nothing chosen beforehand); freeing is agreed to with «I understand…» and
//! signed there; closing for good goes on to a step of its own with the name, signed there. The
//! password is asked once either way ([`SpendFlow`]). Its steps are one enum, [`Step`].

use super::*;
use crate::components::spend_flow::SpendFlow;
use crate::components::{
    Dialog, DialogFooter, Part, Pressed, attention_color, error_notice, error_notice_titled,
};
use crate::format::{Precision, amount_as};
use crate::screens::txt;
use crate::theme::mono;
use egui::Color32;
use evolite_api::{Duffs, GiveUpChoices, Snapshot, Spend, Wallet};

/// Whether a name may be given up here: a network proved at Platform protocol 15.
pub fn shown(snap: &Snapshot) -> bool {
    evolite_api::features::active(
        evolite_api::features::Feature::NameGiveUp,
        snap.network,
        snap.platform_protocol,
    )
}

/// How the name is given up.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Way {
    /// Anybody may register it again.
    Free,
    /// Nobody may, the identity included.
    Close,
}

/// Where the window is (its answer is the flow's).
#[derive(Clone, Debug, PartialEq)]
pub enum Step {
    /// The network's choices asked.
    Reading,
    /// They could not be read: nothing was sent or spent.
    ReadFailed(CoreError),
    /// The two ways, `way` the one chosen; freeing signs here, once «I understand…» is ticked.
    Choose {
        choices: GiveUpChoices,
        way: Option<Way>,
        understood: bool,
    },
    /// Closing for good: its own step with the name, signed here.
    ConfirmClose(GiveUpChoices),
}

/// A reply belongs to one read, even across a lock, an identity switch or a retry.
fn next_read() -> u64 {
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

/// The window, opened on one of the identity's names.
pub struct GiveUpWindow {
    read: u64,
    pub label: String,
    pub step: Step,
    pub flow: SpendFlow<()>,
    /// The second step's «Back» takes the focus once, when the step opens.
    focus_back: bool,
}

/// What the window asks of its screen.
#[derive(Debug, PartialEq, Eq)]
pub enum Asked {
    /// «Top up ›»: credits short of the fee.
    TopUp,
}

impl GiveUpWindow {
    /// Opened on `label`: its choices are asked of the core at once.
    pub fn new(label: String) -> (Self, Command) {
        let read = next_read();
        let ask = Command::GiveUpChoices {
            ask: read,
            label: label.clone(),
        };
        let window = Self {
            read,
            label,
            step: Step::Reading,
            flow: SpendFlow::default(),
            focus_back: false,
        };
        (window, ask)
    }

    /// A preset's window: `label` at `step`, nothing asked of the core.
    #[cfg(feature = "dev-tools")]
    pub fn at(label: &str, step: Step) -> Self {
        Self {
            read: next_read(),
            label: label.to_owned(),
            focus_back: matches!(step, Step::ConfirmClose(_)),
            step,
            flow: SpendFlow::default(),
        }
    }

    /// The core's choices for `label`; another name's answer is not this window's.
    pub fn on_choices(&mut self, ask: u64, label: &str, result: &Result<GiveUpChoices, CoreError>) {
        if ask != self.read || label != self.label || self.step != Step::Reading {
            return;
        }
        self.step = match result {
            Ok(choices) => Step::Choose {
                choices: choices.clone(),
                way: None,
                understood: false,
            },
            Err(e) => Step::ReadFailed(e.clone()),
        };
    }

    /// «Retry» after a failed read: the choices asked again.
    pub fn retry(&mut self) -> Option<Command> {
        if !matches!(self.step, Step::ReadFailed(_)) {
            return None;
        }
        self.step = Step::Reading;
        self.read = next_read();
        Some(Command::GiveUpChoices {
            ask: self.read,
            label: self.label.clone(),
        })
    }

    /// A way chosen by the person: only one the network accepts; the tick starts again.
    pub fn pick(&mut self, picked: Way) {
        if !self.flow.can_act() {
            return;
        }
        if let Step::Choose {
            choices,
            way,
            understood,
        } = &mut self.step
        {
            let allowed = match picked {
                Way::Free => choices.can_free,
                Way::Close => choices.can_close,
            };
            if allowed {
                *way = Some(picked);
                *understood = false;
            }
        }
    }

    /// «Next» with closing chosen: its own step.
    pub fn next(&mut self) {
        if !self.flow.can_act() {
            return;
        }
        if let Step::Choose {
            choices,
            way: Some(Way::Close),
            ..
        } = &self.step
        {
            self.step = Step::ConfirmClose(choices.clone());
            self.focus_back = true;
        }
    }

    /// «Back» from the second step, while nothing is sent: closing stays chosen.
    pub fn back(&mut self) {
        if !self.flow.can_act() {
            return;
        }
        if let Step::ConfirmClose(choices) = &self.step {
            self.step = Step::Choose {
                choices: choices.clone(),
                way: Some(Way::Close),
                understood: false,
            };
        }
    }

    /// The spend this step signs: freeing once «I understand…» is ticked, closing only from its
    /// own step (with the second confirmation the core checks).
    pub fn spend(&self) -> Option<Spend> {
        let (document_id, close) = match &self.step {
            Step::Choose {
                choices,
                way: Some(Way::Free),
                understood: true,
            } => (choices.document_id.clone(), false),
            Step::ConfirmClose(choices) => (choices.document_id.clone(), true),
            _ => return None,
        };
        Some(Spend::GiveUpName {
            label: self.label.clone(),
            document_id,
            close,
            close_confirmed: close,
        })
    }

    /// The way chosen, in whichever step.
    fn way(&self) -> Option<Way> {
        match &self.step {
            Step::Choose { way, .. } => *way,
            Step::ConfirmClose(_) => Some(Way::Close),
            _ => None,
        }
    }
}

/// What the window shows of the wallet: the payer, the fee and whether the credits cover it.
struct Payment {
    payer: String,
    fee: Option<Duffs>,
    short: bool,
}

impl Payment {
    fn of(w: &Wallet) -> Self {
        let payer = w
            .identity
            .as_ref()
            .and_then(|i| i.names.iter().find(|n| n.primary).or(i.names.first()))
            .map(|n| format!("@{}", n.label))
            .unwrap_or_default();
        let fee = Some(w.fees.document_write).filter(|f| *f > 0);
        let short = fee.is_some_and(|f| w.balances.credits_checked && w.balances.credits < f);
        Self { payer, fee, short }
    }
}

/// The window in `slot`. Closed on «Cancel», «Done», the cross or Esc.
pub(crate) fn window(
    ui: &mut Ui,
    a: &mut Assets,
    cx: &mut Ctx,
    slot: &mut Option<GiveUpWindow>,
) -> Option<Asked> {
    let win = slot.as_mut()?;
    let pay = Payment::of(cx.wallet());
    let title = if matches!(win.step, Step::ConfirmClose(_)) && win.flow.result().is_none() {
        tr!("Close the name for good?")
    } else {
        tr!("Give up the name")
    };
    let under = format!("@{}", win.label);
    let mut asked = None;
    let mut sent = Vec::new();
    let closed = Dialog::titled("give-up", "username", title, 480.0)
        .under(&under)
        .summary()
        .keep_summary()
        .show(ui, a, |ui, a, part| match part {
            Part::Middle => {
                middle(ui, a, win);
                false
            }
            Part::Summary => {
                if summary(ui, a, win, &pay) {
                    asked = Some(Asked::TopUp);
                }
                false
            }
            Part::Footer => footer(ui, a, win, &pay, &mut sent),
        });
    for command in sent {
        cx.send(command);
    }
    if closed || asked.is_some() {
        *slot = None;
    }
    asked
}

/// The step's body, or the answer once there.
fn middle(ui: &mut Ui, a: &mut Assets, win: &mut GiveUpWindow) {
    let low = ui.ctx().content_rect().height() < 640.0;
    ui.spacing_mut().item_spacing.y = if low { 8.0 } else { 10.0 };
    if let Some(result) = win.flow.result() {
        answer(ui, a, &win.label, win.way(), result);
        return;
    }
    match win.step.clone() {
        Step::Reading => state_card(
            ui,
            a,
            ("sync", None),
            tr!("Asking the network what can be done with the name…"),
            tr!("It takes a few seconds."),
        ),
        Step::ReadFailed(e) => error_notice_titled(
            ui,
            a,
            tr!("The name could not be read from the network"),
            tr!("Nothing was sent or spent."),
            text::error_details(&e).as_deref(),
        ),
        Step::Choose { choices, way, .. } => choose(ui, a, win, &choices, way),
        Step::ConfirmClose(_) => crate::components::danger_warning(
            ui,
            a,
            &format!(
                tr!("Nobody will be able to take @{} again — you neither. It cannot be undone."),
                win.label
            ),
        ),
    }
    // N6: at 800 × 440 the compact cards fit above the pinned summary; a long translation
    // that still needs the scroll keeps a little air above the summary.
    ui.add_space(if low { 2.0 } else { 6.0 });
}

/// The answer: done, not known yet (it may have gone through), or refused.
fn answer(
    ui: &mut Ui,
    a: &mut Assets,
    label: &str,
    way: Option<Way>,
    result: &Result<(), CoreError>,
) {
    let p = a.p;
    match result {
        Ok(()) if way == Some(Way::Close) => state_card(
            ui,
            a,
            ("check", Some(p.accent)),
            &format!(tr!("Name @{} was closed for good"), label),
            tr!("Nobody will take the name again — you neither"),
        ),
        Ok(()) => state_card(
            ui,
            a,
            ("check", Some(p.accent)),
            &format!(tr!("Name @{} was freed"), label),
            tr!("Anyone can register it again."),
        ),
        Err(CoreError::Unclear) => state_card(
            ui,
            a,
            ("sync", None),
            tr!("Checking whether the write went through…"),
            tr!(
                "The network did not answer in time. There is no need to repeat it: evolite will check by itself. The window can be closed — the outcome will appear in History."
            ),
        ),
        Err(e) => error_notice(
            ui,
            a,
            &text::error_text(e),
            text::error_details(e).as_deref(),
        ),
    }
}

/// A state of the window on a raised card: its icon (`None`: the muted one), what it is, and a
/// line under it.
fn state_card(ui: &mut Ui, a: &mut Assets, icon: (&str, Option<Color32>), title: &str, line: &str) {
    let p = a.p;
    let (icon, color) = (icon.0, icon.1.unwrap_or(p.muted));
    crate::components::notice_parts(ui, a, icon, color, &[(title, line)]);
    let _ = p;
}

/// The two ways: nothing chosen beforehand; a contested name's «Free» dimmed, with why.
fn choose(
    ui: &mut Ui,
    a: &mut Assets,
    win: &mut GiveUpWindow,
    choices: &GiveUpChoices,
    way: Option<Way>,
) {
    let p = a.p;
    let low = ui.ctx().content_rect().height() < 640.0;
    let card = |ui: &mut Ui, a: &mut Assets, card, chosen| {
        if low {
            crate::components::radio_card_compact(ui, a, card, chosen)
        } else {
            crate::components::radio_card(ui, a, card, chosen)
        }
    };
    let close_card = crate::components::RadioCard {
        title: tr!("Close the name for good"),
        about: tr!("Nobody will take the name again — you neither"),
        note: None,
        off: !choices.can_close,
    };
    let (free, close);
    if choices.can_free {
        let free_card = crate::components::RadioCard {
            title: tr!("Free the name"),
            about: tr!("The name is free again: anyone can register it"),
            note: None,
            off: false,
        };
        free = card(ui, a, &free_card, way == Some(Way::Free)).clicked();
        close = card(ui, a, &close_card, way == Some(Way::Close)).clicked();
    } else {
        // A contested name's «Free» is off: the only usable choice stands first, and the
        // unavailable one is a quiet single row with its reason, not a second full card.
        free = false;
        close = card(ui, a, &close_card, way == Some(Way::Close)).clicked();
        crate::components::unavailable_choice(
            ui,
            a,
            tr!("Free the name"),
            tr!("unavailable for contested names"),
        );
    }
    if free {
        win.pick(Way::Free);
    } else if close {
        win.pick(Way::Close);
    }
    if !choices.can_free {
        ui.add(
            crate::components::para(
                tr!(
                    "The network treats short names without digits 2–9 (up to 19 characters) as contested: masternodes vote on them."
                ),
                13.0,
                Weight::Regular,
                p.muted,
            )
            .line_height(18.0),
        );
    }
    if win.way().is_some() {
        if let Some(next) = &choices.next_primary {
            crate::components::kv_row(
                ui,
                &p,
                tr!("The main name will be"),
                &format!("@{next}"),
                mono(13.0, Weight::Medium),
            );
        } else if choices.last_name {
            ui.label(txt(
                tr!("The identity will have no name left"),
                13.0,
                Weight::Regular,
                p.text,
            ));
        }
    }
}

/// The fee word of the summary: an em dash when the fee is not known, else the amount.
fn fee_words(fee: Option<Duffs>) -> String {
    fee.map_or("—".to_owned(), |f| amount_as(f, Precision::About))
}

/// What is agreed to, over the footer: the payments that no longer reach the person, who pays
/// and the fee, credits short of it, and freeing's «I understand…». Whether «Top up ›» was pressed.
fn summary(ui: &mut Ui, a: &mut Assets, win: &mut GiveUpWindow, pay: &Payment) -> bool {
    let p = a.p;
    if win.flow.result().is_some() || matches!(win.step, Step::ConfirmClose(_)) {
        return false;
    }
    let Step::Choose {
        way: Some(way),
        understood,
        ..
    } = &mut win.step
    else {
        return false;
    };
    // A low window (800 × 440, N13): the warning is one line without its frame and the lines
    // are tighter, so the summary keeps its place over the password and the middle scrolls.
    let low = ui.ctx().content_rect().height() < 640.0;
    ui.spacing_mut().item_spacing.y = if low { 4.0 } else { 10.0 };
    let warning = format!(tr!("Payments to @{} will no longer reach you"), win.label);
    if low {
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            ui.add(a.icons.icon("warning", attention_color(&p), &p, 16.0));
            ui.add(crate::components::text_para(&p, &warning, 13.0).line_height(19.5));
        });
    } else {
        crate::components::warning(ui, a, &warning);
    }
    let fee = fee_words(pay.fee);
    if low {
        // N13: payer and fee share one line, leaving the cards more room above.
        crate::components::kv_row(
            ui,
            &p,
            &format!(tr!("Payer {} · credits"), pay.payer),
            &fee,
            mono(13.0, Weight::Medium),
        );
    } else {
        crate::components::kv_row(
            ui,
            &p,
            tr!("Payer"),
            &format!("{} · {}", pay.payer, crate::i18n::t(tr!("credits"))),
            mono(13.0, Weight::Medium),
        );
        crate::components::kv_row(ui, &p, tr!("Fee"), &fee, mono(13.0, Weight::Medium));
    }
    let mut top_up = false;
    if pay.short {
        top_up = crate::components::notice_with_action(
            ui,
            a,
            "warning",
            p.accent,
            tr!("Not enough credits for the fee."),
            tr!("Top up ›"),
        );
    }
    if *way == Way::Free {
        crate::components::checkbox(ui, a, understood, tr!("I understand this cannot be undone"));
    }
    win.flow.password.summary_tick(ui, &p);
    top_up
}

/// The password where the step signs, its error, and the step's buttons. Whether it closes.
fn footer(
    ui: &mut Ui,
    a: &mut Assets,
    win: &mut GiveUpWindow,
    pay: &Payment,
    sent: &mut Vec<Command>,
) -> bool {
    if win.flow.result().is_some() {
        return answered_buttons(ui, a, win);
    }
    let p = a.p;
    let signs_here = matches!(win.step, Step::ConfirmClose(_))
        || matches!(
            win.step,
            Step::Choose {
                way: Some(Way::Free),
                ..
            }
        );
    if signs_here {
        win.flow.password.field(ui, &p, "give-up-password", true);
    }
    match win.step {
        Step::ReadFailed(_) => read_failed_buttons(ui, a, win, sent),
        Step::ConfirmClose(_) => confirm_buttons(ui, a, win, pay, sent),
        _ => choose_buttons(ui, a, win, pay, sent),
    }
}

/// «Done» once done, «Close» otherwise.
fn answered_buttons(ui: &mut Ui, a: &mut Assets, win: &GiveUpWindow) -> bool {
    let words = if matches!(win.flow.result(), Some(Ok(()))) {
        tr!("Done")
    } else {
        tr!("Close")
    };
    button_row(ui, |ui| {
        button(ui, a, words, ButtonKind::Primary, None).clicked()
    })
}

/// «Cancel» and «Retry».
fn read_failed_buttons(
    ui: &mut Ui,
    a: &mut Assets,
    win: &mut GiveUpWindow,
    sent: &mut Vec<Command>,
) -> bool {
    let pressed = DialogFooter::new(tr!("Cancel"), tr!("Retry")).show(ui, a);
    if pressed == Pressed::Action
        && let Some(ask) = win.retry()
    {
        sent.push(ask);
    }
    pressed == Pressed::Cancel
}

/// «Cancel» and the primary of the first step: «Continue» with nothing chosen, «Free the name»,
/// or «Next» towards closing.
fn choose_buttons(
    ui: &mut Ui,
    a: &mut Assets,
    win: &mut GiveUpWindow,
    pay: &Payment,
    sent: &mut Vec<Command>,
) -> bool {
    // Reading the choices (N9): «Cancel» alone, no inactive primary to make one wonder.
    if matches!(win.step, Step::Reading) {
        let mut close = false;
        button_row(ui, |ui| {
            close = crate::components::button_enabled(
                ui,
                a,
                tr!("Cancel"),
                ButtonKind::Ghost,
                None,
                true,
            )
            .clicked();
        });
        return close;
    }
    let way = win.way();
    let waiting = win.flow.waiting();
    let ready = match way {
        Some(Way::Free) => win.spend().is_some() && win.flow.password.ready(true),
        Some(Way::Close) => true,
        None => false,
    } && !pay.short
        && win.flow.can_act();
    let words = match way {
        _ if waiting => tr!("Sending…"),
        None => tr!("Continue"),
        Some(Way::Free) => tr!("Free the name"),
        Some(Way::Close) => tr!("Next"),
    };
    let (mut close, mut go) = (false, false);
    button_row(ui, |ui| {
        close = crate::components::button_enabled(
            ui,
            a,
            tr!("Cancel"),
            ButtonKind::Ghost,
            None,
            !waiting,
        )
        .clicked();
        go = crate::components::button_enabled(ui, a, words, ButtonKind::Primary, None, ready)
            .clicked();
    });
    if go {
        match way {
            Some(Way::Close) => win.next(),
            _ => sign(win, sent),
        }
    }
    close
}

/// The second step: «Back» (the focus, once) and «Close the name for good».
fn confirm_buttons(
    ui: &mut Ui,
    a: &mut Assets,
    win: &mut GiveUpWindow,
    pay: &Payment,
    sent: &mut Vec<Command>,
) -> bool {
    let waiting = win.flow.waiting();
    let ready = win.flow.password.ready(true) && win.flow.can_act() && !pay.short;
    let words = if waiting {
        tr!("Sending…")
    } else {
        tr!("Close the name for good")
    };
    let (mut back, mut go) = (false, false);
    button_row(ui, |ui| {
        let back_button = crate::components::button_enabled(
            ui,
            a,
            tr!("Back"),
            ButtonKind::Ghost,
            None,
            !waiting,
        );
        if std::mem::take(&mut win.focus_back) {
            back_button.request_focus();
            // N5: the ring on «Back» is seen at once, whichever way the step was reached.
            crate::focus::show_ring(ui.ctx());
        }
        back = back_button.clicked();
        go = crate::components::button_enabled(ui, a, words, ButtonKind::Danger, None, ready)
            .clicked();
    });
    if back {
        win.back();
    } else if go {
        sign(win, sent);
    }
    false
}

/// The step's spend, sent once: a second press while it waits sends nothing.
fn sign(win: &mut GiveUpWindow, sent: &mut Vec<Command>) {
    if let Some(op) = win.spend()
        && let Some(command) = win.flow.command(op, true, ())
    {
        sent.push(command);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn choices(can_free: bool) -> GiveUpChoices {
        GiveUpChoices {
            document_id: "doc".into(),
            can_free,
            can_close: true,
            next_primary: None,
            last_name: false,
            fee: None,
        }
    }

    fn opened(can_free: bool) -> GiveUpWindow {
        let (mut win, _) = GiveUpWindow::new("alice".into());
        win.on_choices(win.read, "alice", &Ok(choices(can_free)));
        win
    }

    /// Nothing is chosen beforehand; another name's answer is not taken; freeing signs only
    /// once «I understand…» is ticked; a contested name cannot be freed.
    #[test]
    fn freeing_is_chosen_by_the_person_and_signed_once_understood() {
        let (mut win, ask) = GiveUpWindow::new("alice".into());
        assert!(
            matches!(ask, Command::GiveUpChoices { ask, label } if ask == win.read && label == "alice")
        );
        win.on_choices(win.read, "bob", &Ok(choices(true)));
        assert_eq!(win.step, Step::Reading, "another name's answer");
        win.on_choices(win.read, "alice", &Ok(choices(true)));
        assert!(
            matches!(win.step, Step::Choose { way: None, .. }),
            "nothing chosen"
        );
        win.pick(Way::Free);
        assert!(win.spend().is_none(), "not without «I understand…»");
        if let Step::Choose { understood, .. } = &mut win.step {
            *understood = true;
        }
        assert!(matches!(
            win.spend(),
            Some(Spend::GiveUpName { close: false, .. })
        ));
        let mut contested = opened(false);
        contested.pick(Way::Free);
        assert!(
            matches!(contested.step, Step::Choose { way: None, .. }),
            "cannot be freed"
        );
    }

    /// The customer's second confirmation: closing is never signed from the first step — only
    /// from its own, with `close_confirmed`; «Back» keeps closing chosen. Mutant: the first step
    /// signs closing → red.
    #[test]
    fn closing_for_good_is_signed_only_from_its_own_step() {
        let mut win = opened(false);
        win.pick(Way::Close);
        if let Step::Choose { understood, .. } = &mut win.step {
            *understood = true;
        }
        assert!(
            win.spend().is_none(),
            "the first step does not sign closing"
        );
        win.next();
        assert!(matches!(
            win.spend(),
            Some(Spend::GiveUpName {
                close: true,
                close_confirmed: true,
                ..
            })
        ));
        win.back();
        assert!(matches!(
            win.step,
            Step::Choose {
                way: Some(Way::Close),
                ..
            }
        ));
    }

    #[test]
    fn switching_or_locking_discards_the_menu_read_and_close_confirmation() {
        use crate::screen_state::{ScreenState, Why};
        for why in [Why::IdentitySwitch, Why::Lock, Why::WalletSwitch] {
            let (old, _) = GiveUpWindow::new("alice".into());
            let stale = old.read;
            let mut state = IdentityState {
                name_menu: Some(("alice".into(), Rect::NOTHING)),
                give_up: Some(old),
                ..Default::default()
            };
            state.forget(why);
            assert!(state.name_menu.is_none() && state.give_up.is_none());
            let (fresh, _) = GiveUpWindow::new("alice".into());
            let read = fresh.read;
            state.give_up = Some(fresh);
            state.on_give_up_choices(stale, "alice", &Ok(choices(true)));
            let win = state.give_up.as_mut().unwrap();
            assert_eq!(win.step, Step::Reading);
            assert!(win.spend().is_none());
            win.on_choices(read, "alice", &Ok(choices(false)));
            win.pick(Way::Close);
            win.next();
            assert!(matches!(win.step, Step::ConfirmClose(_)));
            state.forget(why);
            assert!(state.give_up.is_none());
            state.on_give_up_choices(read, "alice", &Ok(choices(false)));
            assert!(state.give_up.is_none());
        }
    }

    /// An unknown fee is an em dash in the summary, never a hyphen or a zero.
    #[test]
    fn an_unknown_fee_is_a_dash() {
        assert_eq!(fee_words(None), "—");
        assert_eq!(fee_words(Some(20_000)), amount_as(20_000, Precision::About));
    }

    /// A failed read says why and asks again on «Retry»; the network not on protocol 15 is its
    /// own answer, by its type.
    #[test]
    fn a_failed_read_is_asked_again() {
        let (mut win, _) = GiveUpWindow::new("alice".into());
        win.on_choices(
            win.read,
            "alice",
            &Err(CoreError::NetworkNotReady { needs: 15 }),
        );
        assert_eq!(
            win.step,
            Step::ReadFailed(CoreError::NetworkNotReady { needs: 15 })
        );
        let stale = win.read;
        assert!(matches!(win.retry(), Some(Command::GiveUpChoices { ask, .. }) if ask != stale));
        win.on_choices(stale, "alice", &Ok(choices(true)));
        assert_eq!(win.step, Step::Reading);
    }
}

//! Backup: the phrase on paper, and 17 · Show the phrase behind the password.

use super::parts::{Control, group, heading};
use super::{PhraseCheckForm, SettingsState};
use crate::components::text;
use crate::components::{
    Assets, ButtonKind, FieldKind, Part, button, button_enabled, button_row, dialog,
    dialog_with_footer, field_label, notice, secret_password, text_action, text_field,
};
use crate::context::Ctx;
use crate::text;
use crate::theme::Weight;
use crate::theme::type_scale::{SMALL, UI};
use egui::{Align, Layout, Ui};
use evolite_api::{Command, CoreError, Password, Timestamp, Wallet, WalletOrigin};
use std::time::Duration;
use zeroize::Zeroize;

/// How long a revealed phrase stays on screen.
const SHOWN_FOR: Duration = Duration::from_secs(60);

/// The note under "Recovery phrase" (BUG-58): what the phrase brings back, and what stays on
/// this computer only (also in "Delete the wallet from the computer"). The designer's text of
/// 2026-11-06 (BUG-58.md, «1a»), as it stands until FEAT-0012 (tax categories) and FEAT-0015
/// (Platform address operations) are in: without them, each its own key when they come.
const WHAT_COMES_BACK: &str = tr!("What the phrase brings back");
const COMES_BACK: &str = tr!(
    "Core money, credits and the private pool; identities and names; DashPay contacts and profile. evolite reads again from the network the history of Core payments, names, contact requests, the profile, withdrawals and the pool."
);
/// FEAT-0015 R-9 (frame 9): Platform keeps only the balance of an address, so a restore brings back
/// the money on the Platform addresses but not their earlier operations.
const ADDRESS_BACK: &str = tr!(
    "Its balance comes back, but not its earlier operations: the network keeps only the balance of an address."
);
/// BUG-130 (FEAT-0019 R-1, AC-A6): the token list is this computer's; a restore finds again only
/// the tokens with a balance.
const TOKENS_HERE: &str = tr!(
    "The token list is kept on this computer. After a restore from the phrase, the search finds the tokens with a balance again, hidden ones included: hide them again if needed. Tokens added by hand with a zero balance do not come back — add them again by id."
);
pub const KEPT_HERE: &str = tr!("Kept only on this computer");
pub const KEPT_HERE_TEXT: &str = tr!(
    "Payment notes, the address book and settings, as well as records of credit transfers, app sign-ins and exact Platform fees. The phrase does not bring them back."
);
/// Before [`KEPT_HERE`] in "Delete the wallet from the computer": what does come back.
pub const STAYS_ON_NETWORK: &str =
    tr!("Money, identities, names and contacts stay on the network: the phrase brings them back.");

/// The line under "Show the phrase" (BUG-59): its words and the one date the vault has — when
/// the wallet came to this computer. A phrase keeps no date of its own, so for a wallet restored
/// (or imported from DashPay) from a phrase made elsewhere that date is when it was restored,
/// never a "made" one. `origin`: from the wallet list; not found there, as before.
fn phrase_line(words: usize, at: Timestamp, origin: Option<WalletOrigin>) -> String {
    let date = text::date_long(at);
    // «24 слова», not «24 слов»: the number of words takes its own plural form (CLDR).
    let words = text::plural(words as u32, tr!("word"), tr!("words"));
    match origin {
        Some(WalletOrigin::Restored) => {
            format!(tr!("{} · restored on this computer {}"), words, date)
        }
        Some(WalletOrigin::DashPay) => {
            format!(tr!("{} · imported from DashPay {}"), words, date)
        }
        Some(WalletOrigin::Created) | None => format!(tr!("{} · made {}"), words, date),
    }
}

pub(super) fn backup(
    ui: &mut Ui,
    a: &mut Assets,
    state: &mut SettingsState,
    wallet: &Wallet,
    origin: Option<WalletOrigin>,
) {
    let phrase_line = phrase_line(wallet.phrase_words, wallet.created_at, origin);
    let p = a.p;
    heading(
        ui,
        &p,
        tr!("Backup"),
        Some(tr!(
            "The phrase is the only way to get the wallet back if the computer breaks or is lost."
        )),
    );
    let mut remind = *state.toggle("remind-check");
    let checked_line = match state.phrase_checked {
        Some(at) => format!(tr!("Checked {}"), text::date_long(at)),
        None => tr!("Pick the words by number — this shows the record is right").to_string(),
    };
    let clicked = group(
        ui,
        a,
        tr!("Recovery phrase"),
        vec![
            (
                tr!("Show the phrase"),
                &phrase_line,
                Control::Button(tr!("Show"), ButtonKind::Secondary),
            ),
            (
                tr!("Check the phrase"),
                &checked_line,
                // The same kind as "Show" beside it: two actions of one card look alike
                // (designer review №18).
                Control::Button(tr!("Check"), ButtonKind::Secondary),
            ),
            (
                tr!("Remind me to check"),
                tr!("Three months after the check — on the Overview"),
                Control::Toggle(&mut remind),
            ),
        ],
    );
    *state.toggle("remind-check") = remind;
    // What a restore brings back and what it does not (BUG-58, the designer's text; the one
    // without tax categories until FEAT-0012).
    ui.add_space(12.0);
    crate::components::notice_parts(
        ui,
        a,
        "info",
        p.muted,
        &[
            (WHAT_COMES_BACK, COMES_BACK),
            (tr!("Platform address"), ADDRESS_BACK),
            (tr!("Tokens"), TOKENS_HERE),
            (KEPT_HERE, KEPT_HERE_TEXT),
        ],
    );
    match clicked {
        Some(0) => state.phrase_dialog = true,
        Some(1) => state.check = Some(PhraseCheckForm::default()),
        _ => {}
    }
    // FEAT-0042 (B1): «PUBLIC KEY» under the phrase, behind the advanced switch.
    if state.is_on("advanced") {
        ui.add_space(8.0);
        let shown = group(
            ui,
            a,
            tr!("Public key"),
            vec![(
                tr!("Account public key (xpub)"),
                super::xpub::ONLY_CORE,
                Control::Button(tr!("Show"), ButtonKind::Secondary),
            )],
        );
        if shown == Some(0) {
            state.xpub_dialog = true;
            state.xpub = None;
        }
    }
    // FEAT-0045: for every user, Simple too (the customer, plain-language Q7).
    ui.add_space(8.0);
    backup_file(ui, a, state, wallet);
}

/// FEAT-0045 (B1): «BACKUP FILE» — save, restore, and the last answer under the group.
fn backup_file(ui: &mut Ui, a: &mut Assets, state: &mut SettingsState, wallet: &Wallet) {
    use crate::backup_file::Pick;
    let busy = state.backup_file.waiting.is_some() || state.backup_file.asked.is_some();
    // FEAT-0045 step 2 (UC-4, B1): the weekly copy — its folder whole, «the last 5 are kept»,
    // the last one's date.
    let auto = wallet.auto_backup.as_ref();
    let was_on = auto.is_some();
    let mut on = was_on;
    let auto_line = match auto {
        Some(auto) => {
            let mut line = format!(
                "{} · {}",
                crate::i18n::own(&auto.folder),
                crate::i18n::t(tr!("The last 5 are kept"))
            );
            if let Some(at) = auto.last_at {
                line.push_str(" · ");
                line.push_str(&crate::i18n::t(tr!("Last copy: {}")).replacen(
                    "{}",
                    &text::date_long(at),
                    1,
                ));
            }
            line
        }
        None => crate::i18n::t(tr!("Into a folder you choose; the last 5 are kept")).into_owned(),
    };
    let mut rows = vec![
        (
            tr!("Backup file"),
            FILE_TEXT,
            Control::Button(tr!("Save a backup file…"), ButtonKind::Secondary),
        ),
        (
            tr!("Restore from a file"),
            tr!("Notes and the address book are merged; matches are not duplicated."),
            Control::Button(tr!("Restore from a file…"), ButtonKind::Secondary),
        ),
        (
            tr!("Save a copy once a week"),
            auto_line.as_str(),
            Control::Toggle(&mut on),
        ),
    ];
    if was_on {
        rows.push((
            tr!("Folder for the copies"),
            "",
            Control::Button(tr!("Change folder"), ButtonKind::Ghost),
        ));
    }
    let clicked = group(ui, a, tr!("Backup file"), rows);
    match clicked {
        Some(0) if !busy => state.backup_file.want = Some(Pick::Save),
        Some(1) if !busy => state.backup_file.want = Some(Pick::Open),
        Some(3) if !busy => state.backup_file.want = Some(Pick::Folder),
        _ => {}
    }
    // On: the folder first (UC-4); off: at once — the copies stay where they are.
    if on && !was_on && !busy {
        state.backup_file.want = Some(Pick::Folder);
    } else if !on && was_on {
        state.backup_file.off = true;
    }
    if let Some(failed) = auto.and_then(|a| a.failed) {
        ui.add_space(8.0);
        notice(ui, a, "warning", a.p.danger, &auto_failed_text(failed));
    }
    if state.backup_file.waiting == Some(Pick::Open) {
        ui.add_space(8.0);
        notice(ui, a, "info", a.p.muted, tr!("Restoring…"));
    } else if let Some((ok, said)) = &state.backup_file.said {
        ui.add_space(8.0);
        let (icon, color) = if *ok {
            ("confirmed", a.p.accent)
        } else {
            ("warning", a.p.danger)
        };
        notice(ui, a, icon, color, said);
    }
}

/// UC-5: why the automatic copy was not written, on Backup and on the Overview.
pub fn auto_failed_text(failed: evolite_api::backup::AutoFailed) -> String {
    use evolite_api::backup::AutoFailed as F;
    let why = match failed {
        F::FolderNotFound => tr!("the folder is not found"),
        F::NoSpace => tr!("not enough space"),
        F::NoAccess => tr!("no access to the folder"),
        F::Other => tr!("the file could not be written"),
    };
    crate::i18n::t(tr!(
        "The automatic copy was not saved: {}. The next try is at the next sign-in"
    ))
    .replacen("{}", &crate::i18n::t(why), 1)
}

/// What Overview says of the weekly copy: its last try was not saved (FEAT-0045 UC-5), or its
/// setting did not read and no copy is written (TECH-bug-prevention (а2), review r1: the banner
/// in Settings alone could go unseen for months). The second leads to the setting (`true`).
pub fn auto_backup_notice(wallet: &evolite_api::Wallet) -> Option<(String, bool)> {
    if wallet
        .set_aside
        .iter()
        .any(|s| s.file == evolite_api::LocalFile::AutoBackup)
    {
        let line = tr!("The weekly copy is not being made: its setting could not be read");
        return Some((crate::i18n::t(line).into_owned(), true));
    }
    let failed = wallet.auto_backup.as_ref().and_then(|auto| auto.failed)?;
    Some((auto_failed_text(failed), false))
}

/// FEAT-0045 R-1: what the file holds, under «Backup file».
pub const FILE_TEXT: &str = tr!(
    "The file keeps what the phrase does not bring back: notes, the address book, settings, app sign-ins and more. It has no phrase or keys, and only this wallet can open it."
);

/// · "Remind me to check": on Overview, three months after the last right check (or the
/// wallet's creation), a line with "Check" and "Remind me later" (a week). `show`: the
/// `--screen remind` preset, whatever the dates.
pub fn check_reminder(
    ui: &mut Ui,
    a: &mut Assets,
    cx: &mut Ctx,
    state: &mut SettingsState,
    show: bool,
) {
    let now = cx.now.timestamp();
    let wallet = cx.wallet();
    if !show && (crate::is_demo(cx.snap) || !state.remind_check(wallet.created_at, now)) {
        return;
    }
    let p = a.p;
    let line = match state.phrase_checked {
        Some(at) => format!(
            tr!("The phrase was last checked {}. Check it again: without it the wallet cannot be recovered."),
            text::date_long(at)
        ),
        None => tr!("The phrase has not been checked yet. Check your record: without it the wallet cannot be recovered.").into(),
    };
    ui.vertical(|ui| {
        ui.spacing_mut().item_spacing.y = 10.0;
        notice(ui, a, "seed", p.accent, &line);
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 10.0;
            if button(ui, a, tr!("Check the phrase"), ButtonKind::Secondary, None).clicked() {
                state.section = super::Section::Backup;
                state.check = Some(PhraseCheckForm::default());
                cx.go(crate::screens::Screen::Settings);
            }
            if button(ui, a, tr!("Remind me in a week"), ButtonKind::Ghost, None).clicked() {
                state.remind_snoozed = Some(now + super::SNOOZE);
            }
        });
        ui.add_space(6.0);
    });
}

/// · Check the phrase: the password, then four words of the phrase by number, each picked
/// from three. The core asks and checks; the phrase never comes here, and a wrong word is
/// named by its number only.
#[allow(
    clippy::too_many_lines,
    reason = "kept as one piece when the rule came in (TECH-quality-stage1); split it when it next changes"
)]
pub(super) fn check_dialog(ui: &mut Ui, a: &mut Assets, cx: &mut Ctx, state: &mut SettingsState) {
    let p = a.p;
    let Some(form) = &mut state.check else {
        return;
    };
    // Words of the phrase are typed here.
    crate::capture::keep_out();
    let mut ask = std::mem::take(&mut form.ask_on_open) && !form.password.is_empty();
    let mut check = None;
    let closed = dialog(
        ui,
        a,
        "check-phrase",
        "seed",
        tr!("Check the phrase"),
        462.0,
        |ui, a| {
            let mut close = false;
            match (&form.verdict, &form.questions) {
                // FEAT-0041 R-6, UC-5: the words right, the passphrase not.
                (Some(None), _) if form.passphrase_wrong => {
                    notice(
                        ui,
                        a,
                        "warning",
                        p.danger,
                        tr!("The BIP-39 passphrase does not match the saved one"),
                    );
                    button_row(ui, |ui| {
                        close = button(ui, a, tr!("Cancel"), ButtonKind::Ghost, None).clicked();
                        if button(ui, a, tr!("Try again"), ButtonKind::Primary, None).clicked() {
                            form.verdict = None;
                            form.passphrase_wrong = false;
                        }
                    });
                }
                (Some(None), _) => {
                    notice(
                        ui,
                        a,
                        "confirmed",
                        p.accent,
                        tr!(
                            "All correct: the phrase is written down right. Keep the record where it is."
                        ),
                    );
                    button_row(ui, |ui| {
                        close = button(ui, a, tr!("Done"), ButtonKind::Primary, None).clicked();
                    });
                }
                (Some(Some(number)), _) => {
                    notice(
                        ui,
                        a,
                        "warning",
                        p.danger,
                        &format!(
                            tr!("Word no. {number} did not match. Find your record and try again."),
                            number = number
                        ),
                    );
                    button_row(ui, |ui| {
                        close = button(ui, a, tr!("Cancel"), ButtonKind::Ghost, None).clicked();
                        if button(ui, a, tr!("Try again"), ButtonKind::Primary, None).clicked() {
                            form.verdict = None;
                        }
                    });
                }
                (None, Some(questions)) => {
                    ui.add(crate::components::para(
                        tr!("Pick the words at these numbers. evolite does not show the phrase itself."), UI.size, UI.weight, p.muted).line_height(UI.line));
                    // BUG-228: the choices are named by their place unless reading is on.
                    let read = state.check_reading.showing(ui.ctx());
                    let reader = crate::secret_words::screen_reader_running();
                    if reader {
                        crate::secret_words::toggle(ui, a, &mut state.check_reading);
                    }
                    for (q, question) in questions.iter().enumerate() {
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 8.0;
                            ui.allocate_ui_with_layout(
                                egui::vec2(92.0, 30.0),
                                Layout::left_to_right(Align::Center),
                                |ui| {
                                    ui.set_min_width(92.0);
                                    ui.label(text(
                                        &format!(tr!("Word no. {}"), question.number),
                                        UI.weight(Weight::SemiBold),
                                        p.text,
                                    ));
                                },
                            );
                            for (i, word) in question.choices.iter().enumerate() {
                                let on = form.picks.get(q).copied().flatten() == Some(i);
                                let name = if read {
                                    crate::i18n::phrase_word(word)
                                } else {
                                    format!(tr!("Choice {}"), i + 1)
                                };
                                if crate::components::pill_named(
                                    ui,
                                    &p,
                                    &crate::i18n::phrase_word(word),
                                    &name,
                                    on,
                                )
                                .clicked()
                                    && let Some(pick) = form.picks.get_mut(q)
                                {
                                    *pick = Some(i);
                                }
                            }
                        });
                    }
                    if !reader {
                        crate::secret_words::toggle(ui, a, &mut state.check_reading);
                    }
                    // FEAT-0041 R-6: only a wallet with a passphrase asks it.
                    if form.passphrase_asked {
                        ui.vertical(|ui| {
                            ui.spacing_mut().item_spacing.y = 6.0;
                            field_label(ui, &p, tr!("BIP-39 passphrase"));
                            text_field(
                                ui,
                                &p,
                                "check-bip39",
                                &mut form.passphrase,
                                "",
                                FieldKind::Password,
                                |_| {},
                            );
                        });
                    }
                    button_row(ui, |ui| {
                        close = button(ui, a, tr!("Cancel"), ButtonKind::Ghost, None).clicked();
                        let all = form.picks.iter().all(Option::is_some);
                        let label = if form.waiting {
                            tr!("Checking…")
                        } else {
                            tr!("Check")
                        };
                        if button_enabled(
                            ui,
                            a,
                            label,
                            ButtonKind::Primary,
                            None,
                            all && !form.waiting,
                        )
                        .clicked()
                        {
                            check = Some(
                                questions
                                    .iter()
                                    .zip(&form.picks)
                                    .map(|(q, pick)| {
                                        pick.map(|i| q.choices[i].clone()).unwrap_or_default()
                                    })
                                    .collect::<Vec<_>>(),
                            );
                        }
                    });
                }
                (None, None) => {
                    notice(
                        ui,
                        a,
                        "info",
                        p.muted,
                        tr!(
                            "evolite asks for four words of your phrase by number — pick each from three choices. The phrase itself is never shown."
                        ),
                    );
                    // SEC-11: the open wallet's password, counted with the unlock's.
                    let gate = secret_password::Gate::of(
                        cx.snap.wallets.iter().find(|w| w.open),
                        secret_password::refused(form.error.as_ref()),
                        &mut form.cut,
                        cx.now.timestamp(),
                    );
                    ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing.y = 6.0;
                        field_label(ui, &p, tr!("Wallet password"));
                        if text_field(
                            ui,
                            &p,
                            "check-password",
                            &mut form.password,
                            "",
                            FieldKind::Password,
                            |_| {},
                        )
                        .changed()
                        {
                            form.error = None;
                        }
                        // BUG-203 r3: the pause as the unlock says it, not «the vault did not
                        // open»; over, nothing is said and the password can go again. SEC-11:
                        // with the warning before it and the button held while it lasts.
                        let line = match &form.error {
                            Some(CoreError::WrongPassword) => {
                                Some(tr!("Wrong password").to_string())
                            }
                            Some(CoreError::NotAvailable(why)) => Some(format!("{why}.")),
                            Some(CoreError::TooManyTries { .. }) => None,
                            Some(_) => Some(tr!("The vault did not open").to_string()),
                            None => None,
                        };
                        secret_password::lines(ui, a, &gate, line.as_deref(), cx.now);
                    });
                    button_row(ui, |ui| {
                        close = button(ui, a, tr!("Cancel"), ButtonKind::Ghost, None).clicked();
                        let label = if form.waiting {
                            tr!("Opening…")
                        } else {
                            tr!("Start")
                        };
                        ask |= secret_password::send_button(
                            ui,
                            a,
                            label,
                            ButtonKind::Primary,
                            None,
                            !form.password.is_empty() && !form.waiting,
                            &gate,
                        )
                        .clicked();
                    });
                }
            }
            close
        },
    );
    if ask {
        cx.send(Command::AskPhraseCheck {
            password: Password::new(form.password.to_string()),
        });
        form.password.zeroize();
        form.waiting = true;
        form.error = None;
    }
    if let Some(picks) = check {
        let passphrase = form
            .passphrase_asked
            .then(|| evolite_api::passphrase::Passphrase::new(form.passphrase.to_string()));
        cx.send(Command::CheckPhraseWords { picks, passphrase });
        form.passphrase.zeroize();
        form.waiting = true;
    }
    if closed && !form.waiting {
        form.password.zeroize();
        form.passphrase.zeroize();
        state.check = None;
    }
}

/// 17 · Show the phrase: a warning, the wallet password, "Show for 60 seconds".
#[allow(
    clippy::too_many_lines,
    reason = "kept as one piece when the rule came in (TECH-quality-stage1); split it when it next changes"
)]
pub(super) fn phrase_dialog(ui: &mut Ui, a: &mut Assets, cx: &mut Ctx, state: &mut SettingsState) {
    let p = a.p;
    // SEC-7: on Linux the phrase the password opened waits behind the warning, which takes
    // this dialog's place; its 60 seconds start at «Show the phrase».
    if matches!(state.revealed, Some(Ok(_)))
        && !state.phrase_warned
        && let Some(session) = crate::capture::phrase_warning()
    {
        use crate::phrase_warning::{Choice, dialog};
        match dialog(ui, a, session, &mut state.phrase_warning_told) {
            Some(Choice::Show) => {
                state.phrase_warned = true;
                state.revealed_at = Some(std::time::Instant::now());
            }
            Some(Choice::Cancel) => {
                close_phrase(state);
                return;
            }
            None => return,
        }
    }
    if words_shown(state) {
        crate::capture::keep_out();
    }
    // "For 60 seconds": then the phrase is gone from the screen and from memory here.
    let left = state
        .revealed_at
        .map(|at| SHOWN_FOR.saturating_sub(at.elapsed()));
    if left.is_some_and(|l| l.is_zero()) {
        state.revealed = None;
        state.revealed_at = None;
    } else if left.is_some() {
        ui.ctx().request_repaint_after(Duration::from_secs(1));
    }
    let closed = dialog_with_footer(
        ui,
        a,
        "phrase-dialog",
        "seed",
        tr!("Show the phrase"),
        442.0,
        |ui, a, part| {
            if part == Part::Footer {
                // The footer (BUG-122): always in the window.
                let mut close = false;
                // another wallet's phrase asks that wallet's password.
                let other = state
                    .phrase_wallet
                    .as_ref()
                    .and_then(|id| cx.snap.wallets.iter().find(|w| &w.id == id && !w.open));
                // SEC-11: that wallet's pause, or the open one's, as its unlock counts it.
                let refused = match &state.revealed {
                    Some(Err(e)) => secret_password::refused(Some(e)),
                    _ => None,
                };
                let gate = secret_password::Gate::of(
                    other.or_else(|| cx.snap.wallets.iter().find(|w| w.open)),
                    refused,
                    &mut state.phrase_cut,
                    cx.now.timestamp(),
                );
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 6.0;
                    match other {
                        Some(w) => field_label(
                            ui,
                            &p,
                            &format!(tr!("Password of “{}”"), crate::i18n::own(&w.name)),
                        ),
                        None => field_label(ui, &p, tr!("Wallet password")),
                    }
                    if text_field(
                        ui,
                        &p,
                        "phrase-password",
                        &mut state.password,
                        "",
                        FieldKind::Password,
                        |_| {},
                    )
                    .changed()
                    {
                        state.revealed = None;
                        state.revealed_at = None;
                    }
                    let answer = match &state.revealed {
                        Some(Err(CoreError::TooManyTries { .. })) => None,
                        Some(Err(CoreError::NotAvailable(why))) => {
                            Some((format!(tr!("{why}. No phrase."), why = why), p.muted))
                        }
                        Some(Err(CoreError::WrongPassword)) => {
                            Some((tr!("Wrong password").to_string(), p.danger))
                        }
                        Some(Err(e)) => {
                            Some((crate::text::failed(tr!("It did not work"), e), p.danger))
                        }
                        Some(Ok(phrase)) => {
                            Some((crate::i18n::phrase_word(&phrase.words().join(" ")), p.text))
                        }
                        None => None,
                    };
                    // BUG-228: the phrase is painted; its words reach the tree only with
                    // reading on, one per node, for this showing.
                    match &state.revealed {
                        // Э4 (SEC-7b): the window left, the words hide; «Show» brings them back
                        // within the 60 seconds.
                        Some(Ok(phrase))
                            if state.phrase_hidden
                                || crate::secret_words::window_left(ui.ctx()) =>
                        {
                            state.phrase_hidden = true;
                            state.phrase_reading.off();
                            let dots = vec!["••••"; phrase.words().len()].join(" ");
                            ui.label(text(&dots, SMALL, p.muted));
                            if text_action(ui, a, "eye", tr!("Show")).clicked() {
                                state.phrase_hidden = false;
                            }
                        }
                        Some(Ok(phrase)) => {
                            let words = phrase.words().join(" ");
                            let read = state.phrase_reading.showing(ui.ctx());
                            let reader = crate::secret_words::screen_reader_running();
                            if reader {
                                crate::secret_words::toggle(ui, a, &mut state.phrase_reading);
                            }
                            let font = crate::theme::sans(SMALL.size, SMALL.weight);
                            if read {
                                crate::secret_words::word_by_word(ui, &words, font, p.text);
                            } else {
                                crate::secret_words::painted(
                                    ui,
                                    &words,
                                    font,
                                    p.text,
                                    &format!(
                                        tr!("Recovery phrase, {} words, shown on the screen"),
                                        phrase.words().len()
                                    ),
                                );
                            }
                            if !reader {
                                crate::secret_words::toggle(ui, a, &mut state.phrase_reading);
                            }
                            // FEAT-0041 R-3, P5: its BIP-39 passphrase under the words, kept as
                            // they are (60 s, out of captures, read only with reading on); none,
                            // no line (R-11).
                            let passphrase = phrase.passphrase().expose();
                            if !passphrase.is_empty() {
                                ui.add_space(4.0);
                                ui.label(text(tr!("BIP-39 PASSPHRASE"), SMALL, p.muted));
                                let font = crate::theme::mono(SMALL.size, SMALL.weight);
                                if read {
                                    crate::secret_words::word_by_word(ui, passphrase, font, p.text);
                                } else {
                                    crate::secret_words::painted(
                                        ui,
                                        passphrase,
                                        font,
                                        p.text,
                                        tr!("BIP-39 passphrase, shown on the screen"),
                                    );
                                }
                                ui.add(crate::components::para(
                                    tr!(
                                        "Without the BIP-39 passphrase this phrase opens another, empty wallet. Write it down apart from the phrase."
                                    ),
                                    SMALL.size,
                                    SMALL.weight,
                                    p.muted,
                                ));
                            }
                        }
                        // BUG-203 r3, SEC-11: the pause as the unlock says it, with the warning
                        // before it; a grey answer (no phrase here) is no fault of the password.
                        _ => {
                            let error = match answer {
                                Some((line, color)) if color == p.danger => Some(line),
                                Some((line, color)) => {
                                    ui.label(text(&line, SMALL, color));
                                    None
                                }
                                None => None,
                            };
                            secret_password::lines(ui, a, &gate, error.as_deref(), cx.now);
                        }
                    }
                    if let Some(left) = left.filter(|l| !l.is_zero()) {
                        ui.label(text(
                            &format!(tr!("Hides in {} s"), left.as_secs() + 1),
                            SMALL,
                            p.muted,
                        ));
                    }
                });
                button_row(ui, |ui| {
                    if button(ui, a, tr!("Cancel"), ButtonKind::Ghost, None).clicked() {
                        close = true;
                    }
                    let ready = !state.password.is_empty();
                    if secret_password::send_button(
                        ui,
                        a,
                        tr!("Show for 60 seconds"),
                        ButtonKind::Primary,
                        None,
                        ready,
                        &gate,
                    )
                    .clicked()
                    {
                        cx.send(Command::RevealPhrase {
                            password: Password::new(state.password.to_string()),
                            wallet: state.phrase_wallet.clone(),
                        });
                        state.revealed = None;
                        state.revealed_at = None;
                    }
                });
                return close;
            }
            notice(
                ui,
                a,
                "warning",
                p.muted,
                tr!(
                    "Make sure nobody sees or records the screen. evolite never asks for the phrase — not in a chat, by mail or in apps."
                ),
            );
            false
        },
    );
    if closed {
        close_phrase(state);
    }
}

/// «Show the phrase» closed: neither the phrase nor the password outlives the dialog.
fn close_phrase(state: &mut SettingsState) {
    state.phrase_dialog = false;
    state.phrase_wallet = None;
    state.revealed = None;
    state.revealed_at = None;
    state.password.zeroize();
}

/// The words of the phrase are on screen: only then is the window kept out of captures. A
/// wrong password leaves an answer, not the phrase — the window stays in a screen share, so the
/// other side sees the error too (BUG-38).
fn words_shown(state: &SettingsState) -> bool {
    matches!(state.revealed, Some(Ok(_)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use evolite_api::Phrase;

    #[test]
    fn only_the_words_keep_the_window_out_of_captures() {
        let mut state = SettingsState::new(true, super::super::Section::Backup, false);
        assert!(!words_shown(&state));
        state.on_revealed(Err(CoreError::WrongPassword));
        assert!(!words_shown(&state), "a wrong password shows no words");
        state.on_revealed(Ok(Phrase::new(vec!["abandon".into(); 12])));
        assert!(words_shown(&state));
    }

    /// BUG-59: a restored wallet's date is when it was restored here; only a wallet made here
    /// says "made".
    #[test]
    fn a_restored_phrase_is_not_said_to_be_made_on_its_restore_day() {
        let at = 1_793_000_000;
        let day = text::date_long(at);
        let made = phrase_line(12, at, Some(WalletOrigin::Created));
        assert_eq!(made, format!("12 words · made {day}"));
        let restored = phrase_line(12, at, Some(WalletOrigin::Restored));
        assert_eq!(
            restored,
            format!("12 words · restored on this computer {day}")
        );
        let imported = phrase_line(24, at, Some(WalletOrigin::DashPay));
        assert_eq!(imported, format!("24 words · imported from DashPay {day}"));
        assert!(!restored.contains("made") && !imported.contains("made"));
        assert_eq!(
            phrase_line(12, at, None),
            made,
            "not in the list: as before"
        );
    }

    /// The number of words takes its plural form: «12 слов», «24 слова» in Russian, «12 слів»,
    /// «24 слова» in Ukrainian (it was «24 слов»), with the rest of the line translated.
    #[test]
    fn the_number_of_words_takes_its_plural_form() {
        use crate::i18n::{Lang, t_in};
        let at = 1_793_000_000;
        for (lang, made, twelve, twenty_four) in [
            (Lang::Ru, "создана", "12 слов", "24 слова"),
            (Lang::Uk, "створено", "12 слів", "24 слова"),
        ] {
            for (n, words) in [(12, twelve), (24, twenty_four)] {
                let english = phrase_line(n, at, Some(WalletOrigin::Created));
                let line = t_in(lang, &english);
                assert!(
                    line.starts_with(&format!("{words} · {made} ")),
                    "{lang:?} {n}: «{line}»"
                );
            }
        }
        assert!(
            t_in(Lang::Ru, &phrase_line(24, at, Some(WalletOrigin::Restored)))
                .starts_with("24 слова · восстановлена на этом компьютере ")
        );
    }
}

//! 14–17 · Settings: a section list on the left (network, security, backup, appearance,
//! notifications, about) and rows on the right; the phrase dialog asks for the password.
//! Only the theme really changes something in the prototype.

mod about;
mod advanced;
mod appearance;
mod backup;
mod collections;
mod network;
mod parts;
pub mod report;
pub mod resync;
mod security;
mod wallets;

use about::{about, notifications};
use appearance::appearance;
pub(crate) use appearance::language_and_theme;
pub use backup::{KEPT_HERE, KEPT_HERE_TEXT, STAYS_ON_NETWORK, auto_backup_notice, check_reminder};
use backup::{backup, check_dialog, phrase_dialog};
use network::network;
pub use network::nodes_dialog;
use security::password_dialog;
use security::security;
pub use wallets::RenameForm;

use super::txt;
use crate::components::Assets;
use crate::context::Ctx;
use crate::prefs::Prefs;
use crate::theme::{Weight, sans};
use egui::{CornerRadius, CursorIcon, Rect, Response, Sense, Ui, pos2, vec2};
use evolite_api::{Command, CoreError, FiatRate, Phrase, PhraseQuestion, PhraseQuiz, Timestamp};
use std::time::Instant;
use zeroize::Zeroize;

#[derive(Clone, Copy, PartialEq)]
pub enum ThemeChoice {
    Dark,
    Light,
    System,
}

#[derive(Clone, Copy, PartialEq)]
pub enum Section {
    ///, Figma 27: the wallets of this computer.
    Wallets,
    Network,
    Security,
    Backup,
    Appearance,
    Notifications,
    /// «Advanced» (FEAT-0038 W0, FEAT-0040): what most people do not need.
    Advanced,
    About,
}

const SECTIONS: [(Section, &str, &str); 8] = [
    (Section::Wallets, "wallets", tr!("Wallets")),
    (Section::Network, "peers", tr!("Network and nodes")),
    (Section::Security, "lock", tr!("Security")),
    (Section::Backup, "seed", tr!("Backup")),
    (
        Section::Appearance,
        "theme-dark",
        tr!("Appearance and language"),
    ),
    (Section::Notifications, "bell", tr!("Notifications")),
    (Section::Advanced, "settings", tr!("Advanced")),
    (Section::About, "info", tr!("About")),
];

/// FEAT-0045: «Save a backup file…» and «Restore from a file…» — asked on the Backup screen,
/// the dialog opened and the command sent by the app (it has the settings to carry), the answer
/// shown under the group.
#[derive(Default)]
pub struct BackupFileState {
    /// A button was pressed this frame.
    pub want: Option<crate::backup_file::Pick>,
    /// The dialog open, answering once.
    pub asked: Option<(
        crate::backup_file::Pick,
        std::sync::mpsc::Receiver<Option<std::path::PathBuf>>,
    )>,
    /// Sent to the core, not answered yet.
    pub waiting: Option<crate::backup_file::Pick>,
    /// The last answer, as shown: `true` when it went well.
    pub said: Option<(bool, String)>,
    /// FEAT-0045 step 2: «Save a copy once a week» turned off this frame.
    pub off: bool,
}

mod xpub;

pub struct SettingsState {
    pub section: Section,
    pub theme: ThemeChoice,
    pub lock_after: usize,
    pub unit: usize,
    /// NFT animations: 0 as the system says, 1 on, 2 off.
    pub nft_motion: usize,
    /// Switches by key.
    toggles: std::collections::HashMap<&'static str, bool>,
    /// "Number format": 0 as the language writes them, 1 "1 234,56", 2 "1,234.56".
    pub number_style: usize,
    /// "Fiat rate": which currency, by [`CURRENCIES`].
    pub fiat_currency: usize,
    /// "Own node": the form under the switch, while it is open.
    pub node: Option<NodeForm>,
    /// the nodes window, on its Core or Platform tab, while open.
    pub nodes: Option<NodesTab>,
    /// Settings → Network asked for the other network: the app asks first (FEAT-0037, N2d).
    pub switch_to: Option<evolite_api::Network>,
    /// "Remind me later" on the phrase-check reminder: not before this.
    pub remind_snoozed: Option<Timestamp>,
    /// FEAT-0040: the wallet's fee choice for a Core payment (R-12).
    pub fee: evolite_api::fee_choice::FeeChoice,
    /// FEAT-0044: «Sign / check a message» pressed on Advanced this frame.
    pub open_message: bool,
    /// FEAT-0042: the account public key's dialog, its password, the key once shown, the
    /// pause's cut and whether «Copy» went (`Some(false)`: it could not go past the history).
    pub xpub_dialog: bool,
    /// FEAT-0054: «Add a collection by id» (Advanced).
    pub collections: collections::CollectionsForm,
    pub xpub_password: crate::secret::Secret<String>,
    pub xpub: Option<Result<evolite_api::Xpub, CoreError>>,
    xpub_cut: crate::screens::pause::Cut,
    xpub_copied: Option<bool>,
    /// FEAT-0045: the backup file's dialog and its answer.
    pub backup_file: BackupFileState,
    /// FEAT-0041 R-13: the empty restored wallet's banner is not shown again (this wallet's).
    pub empty_hint_closed: bool,
    /// BUG-286, BUG-298: «Not now» on the missing keys' warning, by identity (this wallet's).
    pub keys_not_now: crate::prefs::NotNow,
    /// "Restart evolite" was pressed: the app starts again (a new Core node).
    pub restart: bool,
    pub phrase_dialog: bool,
    pub password: crate::secret::Secret<String>,
    /// The core's answer to "Show for 60 seconds", and when it came: the phrase hides after
    /// a minute.
    pub revealed: Option<Result<Phrase, CoreError>>,
    pub revealed_at: Option<Instant>,
    /// "Change password": the form, and the core's answer.
    pub change: Option<PasswordChange>,
    /// "Delete the wallet from this computer": the form, while open.
    pub delete: Option<crate::screens::delete_wallet::DeleteForm>,
    /// "Check the phrase" is open.
    pub check: Option<PhraseCheckForm>,
    /// BUG-228: «read the words to a screen reader» of «Show the phrase» and of «Check the
    /// phrase», each for one showing.
    pub phrase_reading: crate::secret_words::Reading,
    pub check_reading: crate::secret_words::Reading,
    /// Э4 (SEC-7b): the phrase shown was hidden when the window left; «Show» brings it back.
    pub phrase_hidden: bool,
    /// SEC-7: «Show the phrase» pressed in the Linux warning for the phrase now revealed, and
    /// the journal told; both again for each one revealed.
    pub phrase_warned: bool,
    pub phrase_warning_told: bool,
    /// SEC-11: «Show the phrase»'s pause after wrong passwords, as the unlock's.
    pub phrase_cut: crate::screens::pause::Cut,
    /// "Sync again" is open.
    pub resync: Option<resync::ResyncForm>,
    /// "Password for every payment" being turned off: the password it needs (BUG-42).
    pub each_off: Option<crate::components::SpendPassword>,
    /// FEAT-0004 FR-7: the threshold of a large spend being raised or turned off — the new one,
    /// and the password it needs.
    pub large_weaker: Option<(Option<evolite_api::Duffs>, crate::components::SpendPassword)>,
    /// The interface language the person chose; `None`: the system's.
    pub lang: Option<crate::i18n::Lang>,
    /// The list of languages is open.
    pub lang_picker: bool,
    /// `--screen about-end`: the section kept scrolled to its end (this far), for screenshots.
    pub scroll_to_end: Option<f32>,
    /// Which visit of a section this is: the right column scrolls under it, so a section opens
    /// at the top, not where the last one was scrolled to (BUG-48).
    visits: crate::app::Visits<Section>,
    /// When the phrase check last went right; kept between runs.
    pub phrase_checked: Option<Timestamp>,
    /// "Report a problem" is open.
    pub report: Option<report::ReportForm>,
    /// What "Clear journal" did, shown under it.
    pub journal_note: Option<String>,
    /// Wallets: the wallet whose "…" is open.
    pub wallet_more: Option<String>,
    /// "Rename the wallet", while open.
    pub rename: Option<RenameForm>,
    /// The phrase dialog shows another wallet's phrase (its "…" → "Show the phrase"), by that
    /// wallet's password; none: the open one's.
    pub phrase_wallet: Option<String>,
}

/// which list the nodes window shows.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum NodesTab {
    Core,
    Platform,
}

/// "Own node": the address typed, and the core's answer to saving it.
#[derive(Default)]
pub struct NodeForm {
    pub address: String,
    pub waiting: bool,
    pub result: Option<Result<(), CoreError>>,
}

/// "Fiat rate": the currencies offered, as the rate service names them.
pub const CURRENCIES: [&str; 3] = ["USD", "EUR", "RUB"];

/// How long after the last check (or the wallet's creation) "Remind me to check" asks
/// again: three months, as the switch says.
pub const REMIND_AFTER: Timestamp = 90 * 24 * 60 * 60;
/// "Remind me later": a week.
pub const SNOOZE: Timestamp = 7 * 24 * 60 * 60;

/// "Check the phrase": the password, then the words the core asks. The password is wiped when
/// it goes to the core; the choices go with the dialog.
#[derive(Default)]
pub struct PhraseCheckForm {
    pub password: crate::secret::Secret<String>,
    /// Sent to the core, no answer yet.
    pub waiting: bool,
    /// Press "Start" on the first frame (the screenshot of the asked words).
    pub ask_on_open: bool,
    pub questions: Option<Vec<PhraseQuestion>>,
    /// The choice picked per question.
    pub picks: Vec<Option<usize>>,
    /// The core's verdict: all right, or the number of the first word that did not match.
    pub verdict: Option<Option<usize>>,
    /// FEAT-0041 R-6: the wallet has a BIP-39 passphrase, asked with the words; what is typed
    /// (wiped when it goes to the core), and whether the core said it is not the saved one.
    pub passphrase_asked: bool,
    pub passphrase: crate::secret::Secret<String>,
    pub passphrase_wrong: bool,
    /// Why the words could not be asked (a wrong password).
    pub error: Option<CoreError>,
    /// SEC-11: the wallet's pause after wrong passwords, counted down as the unlock does.
    pub cut: crate::screens::pause::Cut,
}

/// The change-password dialog. What is typed is wiped when it goes to the core or the dialog
/// closes.
#[derive(Default)]
pub struct PasswordChange {
    pub old: crate::secret::Secret<String>,
    pub new: crate::secret::Secret<String>,
    pub repeat: crate::secret::Secret<String>,
    pub waiting: bool,
    pub result: Option<Result<(), CoreError>>,
    /// FEAT-0004 B: the wallet's pause, cut as the core cuts it when the clock is set back.
    pub cut: crate::screens::pause::Cut,
}

/// How long the auto-lock waits, by the segmented control's position; the last one is
/// "on close".
const LOCK_AFTER_SECS: [Option<u64>; 4] = [Some(5 * 60), Some(15 * 60), Some(60 * 60), None];

/// FEAT-0050 R-5: a screen asks for Settings › Advanced, where «Mode» is; `App` opens it.
pub fn open_mode(ctx: &egui::Context) {
    ctx.data_mut(|d| d.insert_temp(open_mode_id(), true));
}

pub(crate) fn open_mode_id() -> egui::Id {
    egui::Id::new("settings-open-mode")
}

/// Every switch in Settings, by key: the saved file is read against this list only.
const TOGGLES: [&str; 16] = [
    "clipboard",
    "fiat-rate",
    "hide-amounts",
    "new-address",
    "nft-ask-unknown",
    "notify-apps",
    "notify-incoming",
    "notify-locks",
    "own-node",
    "proxy",
    "remind-check",
    "stranger-pictures",
    "update-check",
    "advanced",
    "workshop",
    // FEAT-0050 UC-1: «What suits you better?» was answered (asked once per app).
    "mode-asked",
];

impl SettingsState {
    /// `section`: which section opens (the phrase dialog opens over Backup).
    pub fn new(dark: bool, section: Section, phrase: bool) -> Self {
        let on = [
            "new-address",
            "clipboard",
            "notify-incoming",
            "notify-locks",
            "remind-check",
            "nft-ask-unknown",
        ];
        Self {
            section,
            theme: if dark {
                ThemeChoice::Dark
            } else {
                ThemeChoice::Light
            },
            lock_after: 1,
            unit: 0,
            nft_motion: 0,
            // Р1: «Check for a new version» on or off by the one constant (review r1, answer 3).
            toggles: on
                .into_iter()
                .chain(evolite_api::UPDATE_CHECK_ON_BY_DEFAULT.then_some("update-check"))
                .map(|k| (k, true))
                .collect(),
            number_style: 0,
            fiat_currency: 0,
            node: None,
            nodes: None,
            switch_to: None,
            remind_snoozed: None,
            fee: Default::default(),
            open_message: false,
            xpub_dialog: false,
            xpub_password: Default::default(),
            xpub: None,
            xpub_cut: Default::default(),
            xpub_copied: None,
            collections: Default::default(),
            backup_file: Default::default(),
            empty_hint_closed: false,
            keys_not_now: Default::default(),
            restart: false,
            phrase_dialog: phrase,
            password: crate::secret::Secret::empty(),
            revealed: None,
            revealed_at: None,
            change: None,
            delete: None,
            scroll_to_end: None,
            visits: Default::default(),
            check: None,
            phrase_reading: Default::default(),
            phrase_hidden: false,
            phrase_warned: false,
            phrase_warning_told: false,
            phrase_cut: Default::default(),
            check_reading: Default::default(),
            resync: None,
            each_off: None,
            large_weaker: None,
            lang: None,
            lang_picker: false,
            phrase_checked: None,
            report: None,
            journal_note: None,
            wallet_more: None,
            rename: None,
            phrase_wallet: None,
        }
    }

    /// The core's answer to `AskPhraseCheck`.
    pub fn on_phrase_questions(&mut self, result: &Result<PhraseQuiz, CoreError>) {
        if let Some(form) = &mut self.check {
            form.waiting = false;
            match result {
                Ok(quiz) => {
                    form.picks = vec![None; quiz.questions.len()];
                    form.questions = Some(quiz.questions.clone());
                    form.passphrase_asked = quiz.passphrase;
                    form.error = None;
                }
                Err(e) => form.error = Some(e.clone()),
            }
        }
    }

    /// The core's answer to `CheckPhraseWords`; `now` becomes "Checked …" when all is right —
    /// the words and, asked, the BIP-39 passphrase (FEAT-0041 R-6).
    pub fn on_phrase_checked(
        &mut self,
        wrong: Option<usize>,
        passphrase_wrong: bool,
        now: Timestamp,
    ) {
        if let Some(form) = &mut self.check {
            form.waiting = false;
            form.questions = None;
            form.picks.clear();
            form.verdict = Some(wrong);
            form.passphrase_wrong = passphrase_wrong;
            zeroize::Zeroize::zeroize(&mut form.passphrase);
        }
        if wrong.is_none() && !passphrase_wrong {
            self.phrase_checked = Some(now);
        }
    }

    /// The wallet was deleted: what was about it (the phrase checked, its dialogs) goes; the
    /// person's own choices stay for the next wallet.
    pub fn forget_wallet(&mut self) {
        self.forget_secrets();
        self.phrase_checked = None;
    }

    /// Another wallet is open: its own settings start from the defaults (then its file
    /// is applied over them); the app's — theme, language, how amounts look — stay.
    pub fn reset_wallet(&mut self) {
        self.forget_wallet();
        let fresh = Self::new(true, self.section, false);
        self.lock_after = fresh.lock_after;
        self.remind_snoozed = None;
        self.fee = Default::default();
        self.empty_hint_closed = false;
        self.keys_not_now.clear();
        self.toggles
            .retain(|k, _| crate::prefs::APP_TOGGLES.contains(k));
        for (k, v) in fresh.toggles {
            if !crate::prefs::APP_TOGGLES.contains(&k) {
                self.toggles.insert(k, v);
            }
        }
        self.wallet_more = None;
        self.rename = None;
    }

    /// The check's dialog lives only while Settings is on screen.
    pub fn close_check_unless_shown(&mut self, shown: bool) {
        if !shown && let Some(mut form) = self.check.take() {
            form.password.zeroize();
        }
    }

    fn toggle(&mut self, key: &'static str) -> &mut bool {
        self.toggles.entry(key).or_insert(false)
    }

    /// The eye beside an amount (FEAT-0007): «Hide amounts» of Security, switched over.
    pub fn flip_hide_amounts(&mut self) {
        let hide = self.toggle("hide-amounts");
        *hide = !*hide;
    }

    /// Whether NFT pictures move, with what the system says (`system_on`).
    pub fn nft_animations(&self, system_on: bool) -> bool {
        match self.nft_motion {
            1 => true,
            2 => false,
            _ => system_on,
        }
    }

    /// A picture from an issuer the person has not trusted waits for "Show".
    pub fn ask_unknown_issuers(&self) -> bool {
        self.toggles.get("nft-ask-unknown").copied().unwrap_or(true)
    }

    /// What the core is told for `Command::AutoLock`.
    pub fn auto_lock_secs(&self) -> Option<u64> {
        LOCK_AFTER_SECS[self.lock_after]
    }

    #[cfg(any(feature = "dev-tools", test))]
    pub fn set(&mut self, key: &'static str, on: bool) {
        *self.toggle(key) = on;
    }

    /// FEAT-0050 UC-1, UC-3: «What suits you better?» is still to be asked — never answered, and
    /// no mode from an earlier version (its «advanced» switch set: an update is not asked).
    pub fn mode_to_ask(&self) -> bool {
        !self.toggles.contains_key("mode-asked") && !self.toggles.contains_key("advanced")
    }

    /// FEAT-0050 A10: a wallet seen — an update or a later run — the mode is the switch as it
    /// is; never asked, not even after the last wallet is deleted.
    pub fn mode_known(&mut self) {
        self.toggles.entry("mode-asked").or_insert(true);
    }

    /// The first run's answer: the mode (Advanced: «advanced» on), and that it was asked.
    pub fn choose_mode(&mut self, advanced: bool) {
        self.toggles.insert("advanced", advanced);
        self.toggles.insert("mode-asked", true);
    }

    /// A switch by key, with its default when the file had none.
    pub fn is_on(&self, key: &str) -> bool {
        self.toggles.get(key).copied().unwrap_or(false)
    }

    /// The app's settings as on its very first run: no mode, never asked (FEAT-0050 tests and
    /// `--screen first-run-mode`).
    #[cfg(feature = "dev-tools")]
    pub fn as_first_run(&mut self) {
        self.toggles.remove("mode-asked");
        self.toggles.remove("advanced");
    }

    /// Turns a switch on, for a test of what it shows.
    #[cfg(all(test, demo_core, feature = "dev-tools"))]
    pub fn turn_on(&mut self, key: &'static str) {
        self.toggles.insert(key, true);
    }

    /// How amounts look; `fiat`: the price the core has, if any.
    pub fn display(&self, fiat: Option<&FiatRate>) -> crate::format::Display {
        let rate = self.fiat_currency().and(fiat).and_then(|f| {
            Some(crate::format::Rate {
                price: f.price,
                currency: f.currency.as_bytes().try_into().ok()?,
                at: f.at,
            })
        });
        crate::format::Display {
            unit: crate::format::Unit::from_index(self.unit),
            style: crate::format::NumberStyle::from_index(self.number_style),
            hide: self.is_on("hide-amounts"),
            rate,
        }
    }

    /// What the core is told for `Command::FiatRate`: the currency while "Fiat rate" is on.
    pub fn fiat_currency(&self) -> Option<&'static str> {
        self.is_on("fiat-rate")
            .then(|| CURRENCIES[self.fiat_currency])
    }

    /// The commands that carry these settings to the core: at the start, and again when a new
    /// core takes over the folder (after a deletion). Not «Mode»: that
    /// one is said only to an open wallet's core (BUG-252, `App`'s `advanced_to_tell`).
    pub fn core_commands(&self) -> [Command; 5] {
        [
            Command::AutoLock {
                after_secs: self.auto_lock_secs(),
            },
            Command::ReceiveAddress {
                fresh: self.is_on("new-address"),
            },
            Command::FiatRate {
                currency: self.fiat_currency().map(str::to_owned),
            },
            // FEAT-0039 AC-A10: the wallet's own switch, off unless turned on.
            Command::StrangerPictures {
                on: self.is_on("stranger-pictures"),
            },
            // Р1: the app's own switch, the same for every wallet.
            Command::CheckUpdate {
                on: self.is_on("update-check"),
            },
        ]
    }

    /// "Remind me to check": three months after the last right check — or after the wallet
    /// was made, when it never was — unless put off with "Remind me later".
    pub fn remind_check(&self, created_at: Timestamp, now: Timestamp) -> bool {
        self.is_on("remind-check")
            && now - self.phrase_checked.unwrap_or(created_at).max(created_at) >= REMIND_AFTER
            && self.remind_snoozed.is_none_or(|until| now >= until)
    }

    /// The core's answer to `CoreNode`.
    pub fn on_node_saved(&mut self, result: &Result<(), CoreError>) {
        if let Some(form) = &mut self.node {
            form.waiting = false;
            form.result = Some(result.clone());
        }
    }

    /// FEAT-0042: the core's answer to `ExportXpub`; the password goes once the key is shown.
    pub fn on_xpub(&mut self, result: Result<evolite_api::Xpub, CoreError>) {
        if !self.xpub_dialog {
            return;
        }
        if result.is_ok() {
            self.xpub_password.zeroize();
            self.xpub_password = Default::default();
        }
        self.xpub_copied = None;
        self.xpub = Some(result);
    }

    /// FEAT-0042 R-7, R-8: «Done», leaving the screen or the lock — the key and the password go.
    pub fn close_xpub(&mut self) {
        self.xpub_dialog = false;
        self.xpub = None;
        self.xpub_copied = None;
        self.xpub_password.zeroize();
        self.xpub_password = Default::default();
    }

    pub fn on_revealed(&mut self, result: Result<Phrase, CoreError>) {
        self.phrase_hidden = false;
        self.phrase_warned = false;
        self.phrase_warning_told = false;
        self.revealed_at = result.is_ok().then(Instant::now);
        self.revealed = Some(result);
    }

    /// The core's answer to `SetPasswordEachSend`: done closes the password step, a wrong
    /// password stays in it to be corrected.
    /// FEAT-0004 FR-7: the core's answer to the threshold; a wrong password keeps the dialog.
    pub fn on_large_spend(&mut self, result: &Result<(), CoreError>) {
        if let Some((_, form)) = &mut self.large_weaker {
            form.on_answer(result);
            if !form.is_wrong() {
                self.large_weaker = None;
            }
        }
    }

    pub fn on_password_each_send(&mut self, result: &Result<(), CoreError>) {
        if let Some(form) = &mut self.each_off {
            form.on_answer(result);
            if !form.is_wrong() {
                self.each_off = None;
            }
        }
    }

    pub fn on_password_changed(&mut self, result: &Result<(), CoreError>) {
        if let Some(change) = &mut self.change {
            change.waiting = false;
            change.result = Some(result.clone());
        }
    }

    /// The shown phrase lives only while its dialog is on screen: another screen, another
    /// section or a lock drops it (and `Phrase` wipes itself), not the next time the dialog
    /// happens to be drawn.
    pub fn hide_phrase_unless_shown(&mut self, shown: bool) {
        if !shown && (self.revealed.is_some() || !self.password.is_empty()) {
            self.revealed = None;
            self.revealed_at = None;
            self.password.zeroize();
        }
    }

    /// What is kept between runs; `trusted` are Collection's trusted issuers.
    pub fn prefs(&self, trusted: &std::collections::HashSet<String>) -> Prefs {
        Prefs {
            theme: Some(
                match self.theme {
                    ThemeChoice::Dark => "dark",
                    ThemeChoice::Light => "light",
                    ThemeChoice::System => "system",
                }
                .into(),
            ),
            lock_after: Some(self.lock_after),
            unit: Some(self.unit),
            nft_motion: Some(self.nft_motion),
            toggles: self
                .toggles
                .iter()
                .map(|(k, v)| ((*k).to_owned(), *v))
                .collect(),
            trusted_issuers: trusted.iter().cloned().collect(),
            // The app fills it in (`App::save_prefs`): the core knows which one is shown.
            identity: None,
            phrase_checked: self.phrase_checked,
            number_style: Some(self.number_style),
            fiat_currency: Some(self.fiat_currency),
            remind_snoozed: self.remind_snoozed,
            empty_hint_closed: self.empty_hint_closed.then_some(true),
            lang: self.lang.map(|l| l.code().to_owned()),
            fee_rate: self.fee.carried(),
            keys_not_now: self.keys_not_now.clone(),
        }
    }

    /// Takes back what was saved; anything unknown or out of range keeps its default.
    pub fn apply(&mut self, prefs: &Prefs, trusted: &mut std::collections::HashSet<String>) {
        match prefs.theme.as_deref() {
            Some("dark") => self.theme = ThemeChoice::Dark,
            Some("light") => self.theme = ThemeChoice::Light,
            Some("system") => self.theme = ThemeChoice::System,
            _ => {}
        }
        if let Some(i) = prefs.lock_after.filter(|i| *i < LOCK_AFTER_SECS.len()) {
            self.lock_after = i;
        }
        if let Some(i) = prefs.unit.filter(|i| *i < 3) {
            self.unit = i;
        }
        if let Some(i) = prefs.nft_motion.filter(|i| *i < 3) {
            self.nft_motion = i;
        }
        if let Some(i) = prefs.number_style.filter(|i| *i < 3) {
            self.number_style = i;
        }
        if let Some(i) = prefs.fiat_currency.filter(|i| *i < CURRENCIES.len()) {
            self.fiat_currency = i;
        }
        if prefs.remind_snoozed.is_some() {
            self.remind_snoozed = prefs.remind_snoozed;
        }
        // FEAT-0040: a rate out of the bounds kept by hand is no choice: «Normal».
        if let Some(rate) = prefs
            .fee_rate
            .filter(|r| !evolite_api::fee_choice::refused(*r))
        {
            self.fee = match rate {
                evolite_api::fee_choice::NORMAL => evolite_api::fee_choice::FeeChoice::Normal,
                evolite_api::fee_choice::HIGHER => evolite_api::fee_choice::FeeChoice::Higher,
                rate => evolite_api::fee_choice::FeeChoice::Custom(rate),
            };
        }
        if prefs.empty_hint_closed == Some(true) {
            self.empty_hint_closed = true;
        }
        for (key, on) in &prefs.toggles {
            if let Some(known) = TOGGLES.iter().find(|k| **k == key.as_str()) {
                self.toggles.insert(known, *on);
            }
        }
        trusted.extend(prefs.trusted_issuers.iter().cloned());
        crate::prefs::join_not_now(&mut self.keys_not_now, &prefs.keys_not_now);
        if let Some(lang) = prefs.lang.as_deref().and_then(crate::i18n::Lang::from_code) {
            self.lang = Some(lang);
        }
        if prefs.phrase_checked.is_some() {
            self.phrase_checked = prefs.phrase_checked;
        }
    }

    /// The wallet locked: nothing typed or shown that opens it stays on screen or in memory.
    pub fn forget_secrets(&mut self) {
        // FEAT-0042 R-8 (AC-A6): the lock closes the key's window.
        self.close_xpub();
        // BUG-228: reading the words ends with them.
        self.phrase_reading.off();
        self.check_reading.off();
        self.phrase_dialog = false;
        self.phrase_wallet = None;
        self.hide_phrase_unless_shown(false);
        // The deletion form may hold the password.
        self.delete = None;
        self.each_off = None;
        self.close_check_unless_shown(false);
        if let Some(mut change) = self.change.take() {
            change.old.zeroize();
            change.new.zeroize();
            change.repeat.zeroize();
        }
        // «Make the large-payment check weaker» asks the password too.
        self.large_weaker = None;
    }
}

/// Settings forgets through the one list of `App` (`screen_states!`)
/// like every screen, not a call of its own in the lock's code.
impl crate::screen_state::ScreenState for SettingsState {
    #[cfg(all(test, demo_core, feature = "dev-tools"))]
    fn flows(&mut self) -> Vec<&mut dyn crate::components::spend_flow::AnyFlow> {
        Vec::new()
    }

    fn forget(&mut self, why: crate::screen_state::Why) {
        match why {
            crate::screen_state::Why::Lock | crate::screen_state::Why::WalletSwitch => {
                self.forget_secrets()
            }
            // The password dialogs of Settings are the wallet's, not an identity's: the same
            // wallet stays open and what was typed for it still opens it, as before the switch.
            crate::screen_state::Why::IdentitySwitch => {}
        }
    }
}

/// `trusted`: the issuers the settings keep as «Always show from …» (BUG-359: «Remove» in
/// Appearance takes one from them and from the wallet).
pub fn settings(
    ui: &mut Ui,
    a: &mut Assets,
    cx: &mut Ctx,
    state: &mut SettingsState,
    trusted: &mut std::collections::HashSet<String>,
) {
    let wallet = cx.wallet();
    let p = a.p;
    ui.horizontal_top(|ui| {
        ui.spacing_mut().item_spacing.x = 32.0;
        // Section list, 208 px.
        ui.vertical(|ui| {
            ui.set_width(208.0);
            ui.spacing_mut().item_spacing.y = 2.0;
            ui.add_space(-4.0);
            // BUG-270: whole in its 208, never broken inside the word («Налаштуванн / я» in uk at
            // 1024): a smaller size when it does not fit.
            let size = crate::components::fitted_size(ui, tr!("Settings"), 28.0, 18.0, 208.0);
            ui.label(txt(tr!("Settings"), size, Weight::Bold, p.text));
            ui.add_space(14.0);
            for (section, icon, label) in SECTIONS {
                if section_item(ui, a, icon, label, state.section == section).clicked() {
                    state.section = section;
                }
            }
        });
        ui.vertical(|ui| {
            let visit = state.visits.of(state.section);
            let mut scroll = egui::ScrollArea::vertical()
                .id_salt(("settings-section", visit))
                .auto_shrink(false);
            if let Some(end) = state.scroll_to_end {
                scroll = scroll.vertical_scroll_offset(end);
            }
            let out = scroll.show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 20.0;
                ui.add_space(4.0);
                match state.section {
                    Section::Wallets => wallets::wallets(ui, a, cx, state),
                    Section::Network => network(ui, a, cx, state),
                    Section::Security => security(ui, a, cx, state),
                    Section::Backup => {
                        // How the open wallet came here: the phrase line says so (BUG-59).
                        let origin = cx.snap.wallets.iter().find(|w| w.open).map(|w| w.origin);
                        // TECH-bug-prevention (а2): the weekly copy's setting did not read — no
                        // copy is written until «Try again» or «Start over».
                        crate::screens::set_aside::banners(
                            ui,
                            a,
                            cx,
                            &[evolite_api::LocalFile::AutoBackup],
                        );
                        backup(ui, a, state, wallet, origin)
                    }
                    Section::Appearance => {
                        appearance(ui, a, state, cx.snap.fiat.as_ref());
                        appearance::trusted_issuers(ui, a, cx, trusted);
                    }
                    Section::Notifications => notifications(ui, a, state),
                    Section::Advanced => advanced::advanced(ui, a, state),
                    Section::About => about(ui, a, state, cx.snap.update.as_ref()),
                }
                // The last row stays clear of the window's edge when scrolled to the end.
                ui.add_space(24.0);
            });
            // Kept at the end next frame: what is there to scroll, from this frame's sizes.
            if state.scroll_to_end.is_some() {
                state.scroll_to_end = Some((out.content_size.y - out.inner_rect.height()).max(0.0));
            }
        });
    });
    // FEAT-0044: «Tools › Sign / check a message» opens the message window here.
    if std::mem::take(&mut state.open_message) {
        crate::screens::message::open(
            ui.ctx(),
            crate::screens::message::Tab::Sign,
            &cx.wallet().core_address,
        );
    }
    crate::screens::message::window(ui, a, cx);
    if state.xpub_dialog {
        xpub::xpub_dialog(ui, a, cx, state);
    }
    if state.collections.open {
        collections::collections_dialog(ui, a, cx, state);
    }
    if state.phrase_dialog {
        phrase_dialog(ui, a, cx, state);
    }
    if state.change.is_some() {
        password_dialog(ui, a, cx, state);
    }
    if let Some(form) = &mut state.delete {
        // Another wallet's balance and unfinished work are not known here: its store stays shut.
        let own = form.other.is_none();
        // BUG-248: as the core says, also while the sync holds the plates back.
        let unfinished = own && cx.unfinished_lock;
        let balance = own.then_some(&wallet.balances);
        let notes = own && wallet.activity.iter().any(|a| a.note.is_some());
        if crate::screens::delete_wallet::delete_dialog(ui, a, cx, form, balance, unfinished, notes)
        {
            state.delete = None;
        }
    }
    if state.lang_picker {
        appearance::lang_dialog(ui, a, state);
    }
    if let Some(form) = &mut state.resync
        && resync::resync_dialog(ui, a, cx, form)
    {
        state.resync = None;
    }
    if let Some(tab) = &mut state.nodes
        && nodes_dialog(ui, a, cx, tab)
    {
        state.nodes = None;
    }
    if state.check.is_some() {
        check_dialog(ui, a, cx, state);
    }
    if let Some(form) = &mut state.report
        && report::report_dialog(ui, a, cx, form)
    {
        state.report = None;
    }
    if let Some(form) = &mut state.rename
        && wallets::rename_dialog(ui, a, cx, form)
    {
        state.rename = None;
    }
}

fn section_item(ui: &mut Ui, a: &mut Assets, icon: &str, label: &str, on: bool) -> Response {
    let p = a.p;
    // The name ends 12 px inside the item, as it starts 12 px in before the icon, and a long
    // one takes two lines (designer, FEAT-0034). Measured in the bolder weight too, so the item
    // does not change height when it is chosen.
    let width = ui.available_width();
    let text_w = width - 12.0 - 18.0 - 10.0 - 12.0;
    let ctx = ui.ctx().clone();
    let layout = |weight: Weight, color: egui::Color32| {
        let font = sans(14.0, weight);
        // Measured outside `fonts_mut`: `lines` takes the fonts itself.
        let shown = crate::components::lines(&ctx, label, &font, text_w);
        ctx.fonts_mut(|f| f.layout(shown, font, color, text_w))
    };
    let height = [Weight::SemiBold, Weight::Medium]
        .map(|w| layout(w, p.text).size().y + 20.0)
        .into_iter()
        .fold(38.0, f32::max);
    let (rect, resp) = ui.allocate_exact_size(vec2(width, height), Sense::click());
    crate::components::named_choice(&resp, egui::WidgetType::SelectableLabel, on, label);
    if on || resp.hovered() {
        ui.painter()
            .rect_filled(rect, CornerRadius::same(10), p.raised);
    }
    let color = if on || resp.hovered() {
        p.text
    } else {
        p.muted
    };
    let icon_rect = Rect::from_min_size(
        pos2(rect.left() + 12.0, rect.center().y - 9.0),
        vec2(18.0, 18.0),
    );
    a.icons.icon(icon, color, &p, 18.0).paint_at(ui, icon_rect);
    let name = layout(if on { Weight::SemiBold } else { Weight::Medium }, color);
    let top = rect.center().y - name.size().y / 2.0;
    ui.painter()
        .galley(pos2(icon_rect.right() + 10.0, top), name, color);
    resp.on_hover_cursor(CursorIcon::PointingHand)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// FEAT-0040…0046 (AC-A-X1, X7): «Mode» is Simple for a new user, told to
    /// the core with the other settings, and the app's own — kept in the app's settings, not a
    /// wallet's.
    #[test]
    fn the_advanced_switch_is_off_and_the_apps() {
        let mut state = SettingsState::new(true, Section::Advanced, false);
        assert!(!state.is_on("advanced"));
        // BUG-252: not with the settings told at the start — a locked wallet's core keeps it off.
        let told = |state: &SettingsState| {
            state
                .core_commands()
                .into_iter()
                .any(|c| matches!(c, Command::AdvancedFeatures { .. }))
        };
        assert!(!told(&state));
        state.set("advanced", true);
        assert!(!told(&state));
        let (app, wallet) = crate::prefs::split(&state.prefs(&Default::default()));
        assert_eq!(app.toggles.get("advanced"), Some(&true), "the app's");
        assert!(!wallet.toggles.contains_key("advanced"), "not a wallet's");
    }

    fn shown(state: &mut SettingsState) {
        state.phrase_dialog = true;
        state.password = crate::secret::Secret::new("password".into());
        state.on_revealed(Ok(Phrase::new(vec!["abandon".into(); 12])));
    }

    /// BUG-48: About scrolled down, then Network → Network's column is a new scroll area.
    /// Design review 2026-11-05 No. 19: the list says what the section's title says.
    #[test]
    fn every_section_opens_at_its_top_under_its_own_name() {
        let mut state = SettingsState::new(true, Section::About, false);
        let about = state.visits.of(state.section);
        assert_eq!(state.visits.of(Section::About), about);
        state.section = Section::Network;
        assert_ne!(state.visits.of(state.section), about);
        let (_, _, label) = SECTIONS[4];
        assert_eq!(label, "Appearance and language");
    }

    #[test]
    fn the_phrase_goes_when_its_dialog_is_not_on_screen() {
        let mut state = SettingsState::new(true, Section::Backup, false);
        shown(&mut state);
        state.hide_phrase_unless_shown(true);
        assert!(state.revealed.is_some(), "on screen: still shown");
        state.hide_phrase_unless_shown(false);
        assert!(state.revealed.is_none() && state.revealed_at.is_none());
        assert!(state.password.is_empty());
    }

    #[test]
    fn settings_come_back_as_they_were_chosen() {
        let mut chosen = SettingsState::new(true, Section::Security, false);
        chosen.theme = ThemeChoice::Light;
        chosen.lock_after = 0;
        chosen.nft_motion = 2;
        *chosen.toggle("clipboard") = false;
        *chosen.toggle("nft-ask-unknown") = false;
        let trusted: std::collections::HashSet<String> = ["neon-forge".to_owned()].into();
        let saved = chosen.prefs(&trusted);

        let mut next = SettingsState::new(true, Section::Network, false);
        let mut next_trusted = Default::default();
        next.apply(&saved, &mut next_trusted);
        assert!(next.theme == ThemeChoice::Light);
        assert_eq!(next.auto_lock_secs(), Some(5 * 60));
        assert!(!next.is_on("clipboard") && !next.ask_unknown_issuers());
        assert!(!next.nft_animations(true));
        assert!(next_trusted.contains("neon-forge"));
    }

    #[test]
    fn unknown_or_odd_values_keep_the_defaults() {
        let mut state = SettingsState::new(true, Section::Network, false);
        let odd = Prefs {
            theme: Some("purple".into()),
            lock_after: Some(9),
            toggles: [("format-disk".to_owned(), true)].into(),
            ..Prefs::default()
        };
        state.apply(&odd, &mut Default::default());
        assert!(state.theme == ThemeChoice::Dark);
        assert_eq!(state.auto_lock_secs(), Some(15 * 60));
        assert!(!state.toggles.contains_key("format-disk"));
    }

    #[test]
    fn amounts_follow_the_appearance_and_privacy_switches() {
        let mut state = SettingsState::new(true, Section::Appearance, false);
        let usd = FiatRate {
            currency: "USD".into(),
            price: 4_796_150_000,
            at: 0,
        };
        let shown = state.display(Some(&usd));
        assert_eq!(
            shown,
            crate::format::Display::default(),
            "rate off by default"
        );
        state.unit = 2;
        state.number_style = 2;
        state.set("hide-amounts", true);
        state.set("fiat-rate", true);
        let shown = state.display(Some(&usd));
        assert_eq!(shown.unit, crate::format::Unit::Duffs);
        assert_eq!(shown.style, crate::format::NumberStyle::CommaDot);
        assert!(shown.hide && shown.rate.is_some());
        // A price in another currency than chosen is not shown as this one's.
        state.fiat_currency = 1;
        assert_eq!(state.fiat_currency(), Some("EUR"));
        let saved = state.prefs(&Default::default());
        let mut next = SettingsState::new(true, Section::Network, false);
        next.apply(&saved, &mut Default::default());
        assert_eq!(
            (next.unit, next.number_style, next.fiat_currency),
            (2, 2, 1)
        );
    }

    #[test]
    fn the_core_hears_the_receive_address_and_the_rate() {
        let mut state = SettingsState::new(true, Section::Security, false);
        let [_, fresh, rate, _, _] = state.core_commands();
        assert!(matches!(fresh, Command::ReceiveAddress { fresh: true }));
        assert!(matches!(rate, Command::FiatRate { currency: None }));
        state.set("new-address", false);
        state.set("fiat-rate", true);
        state.fiat_currency = 2;
        let [_, fresh, rate, _, _] = state.core_commands();
        assert!(matches!(fresh, Command::ReceiveAddress { fresh: false }));
        assert!(matches!(rate, Command::FiatRate { currency: Some(c) } if c == "RUB"));
    }

    /// FEAT-0039 AC-A10: «Strangers' pictures in name suggestions» is off for a new wallet,
    /// kept in the wallet's part of the settings (not the app's), back to off for another
    /// wallet, and told to the core.
    #[test]
    fn strangers_pictures_are_off_by_default_and_the_wallets_own() {
        let mut state = SettingsState::new(true, Section::Security, false);
        assert!(!state.is_on("stranger-pictures"));
        assert!(matches!(
            state.core_commands()[3],
            Command::StrangerPictures { on: false }
        ));
        state.set("stranger-pictures", true);
        assert!(matches!(
            state.core_commands()[3],
            Command::StrangerPictures { on: true }
        ));
        let saved = state.prefs(&Default::default());
        let (app, wallet) = crate::prefs::split(&saved);
        assert!(!app.toggles.contains_key("stranger-pictures"));
        assert_eq!(wallet.toggles.get("stranger-pictures"), Some(&true));
        let mut next = SettingsState::new(true, Section::Security, false);
        next.apply(&saved, &mut Default::default());
        assert!(next.is_on("stranger-pictures"), "kept across a restart");
        next.reset_wallet();
        assert!(
            !next.is_on("stranger-pictures"),
            "another wallet starts off"
        );
    }

    #[test]
    fn the_phrase_check_is_asked_again_after_three_months() {
        let mut state = SettingsState::new(true, Section::Backup, false);
        let made = 1_780_000_000;
        assert!(!state.remind_check(made, made + REMIND_AFTER - 1));
        assert!(state.remind_check(made, made + REMIND_AFTER));
        // A check restarts the three months.
        state.phrase_checked = Some(made + REMIND_AFTER);
        assert!(!state.remind_check(made, made + REMIND_AFTER + 10));
        assert!(state.remind_check(made, made + 2 * REMIND_AFTER));
        // "Remind me in a week", and the switch.
        let now = made + 2 * REMIND_AFTER;
        state.remind_snoozed = Some(now + SNOOZE);
        assert!(!state.remind_check(made, now + SNOOZE - 1));
        assert!(state.remind_check(made, now + SNOOZE));
        state.set("remind-check", false);
        assert!(!state.remind_check(made, now + SNOOZE));
    }

    #[test]
    fn a_lock_takes_the_phrase_and_the_passwords() {
        let mut state = SettingsState::new(true, Section::Backup, false);
        shown(&mut state);
        state.change = Some(PasswordChange {
            old: crate::secret::Secret::new("old".into()),
            new: crate::secret::Secret::new("new".into()),
            repeat: crate::secret::Secret::new("new".into()),
            ..Default::default()
        });
        state.forget_secrets();
        assert!(!state.phrase_dialog);
        assert!(state.revealed.is_none() && state.password.is_empty());
        assert!(state.change.is_none());
    }
}

#[cfg(test)]
mod phrase_check_tests {
    use super::*;

    fn asked() -> Vec<PhraseQuestion> {
        vec![PhraseQuestion {
            number: 7,
            choices: vec!["museum".into(), "ribbon".into(), "sugar".into()],
        }]
    }

    #[test]
    fn a_right_check_is_dated_and_kept_between_runs() {
        let mut state = SettingsState::new(true, Section::Backup, false);
        state.check = Some(PhraseCheckForm {
            waiting: true,
            ..Default::default()
        });
        state.on_phrase_questions(&Ok(evolite_api::PhraseQuiz {
            questions: asked(),
            passphrase: false,
        }));
        let form = state.check.as_ref().unwrap();
        assert_eq!(form.picks, vec![None]);
        assert!(!form.waiting);
        state.on_phrase_checked(None, false, 1_793_404_800);
        assert_eq!(state.check.as_ref().unwrap().verdict, Some(None));
        assert!(state.check.as_ref().unwrap().questions.is_none());
        let saved = state.prefs(&Default::default());
        let mut next = SettingsState::new(true, Section::Network, false);
        next.apply(&saved, &mut Default::default());
        assert_eq!(next.phrase_checked, Some(1_793_404_800));
    }

    #[test]
    fn a_wrong_word_is_named_and_not_dated() {
        let mut state = SettingsState::new(true, Section::Backup, false);
        state.check = Some(PhraseCheckForm::default());
        state.on_phrase_questions(&Ok(evolite_api::PhraseQuiz {
            questions: asked(),
            passphrase: false,
        }));
        state.on_phrase_checked(Some(7), false, 1_793_404_800);
        assert_eq!(state.check.as_ref().unwrap().verdict, Some(Some(7)));
        assert_eq!(state.phrase_checked, None);
        // A lock or another screen closes the dialog and wipes what was typed.
        state.close_check_unless_shown(false);
        assert!(state.check.is_none());
    }
}

#[cfg(test)]
mod forget_wallet_tests {
    use super::*;

    /// a new wallet in the same folder does not show the deleted one's check.
    #[test]
    fn a_deleted_wallet_takes_its_check_but_not_the_persons_choices() {
        let mut state = SettingsState::new(true, Section::Backup, false);
        state.phrase_checked = Some(1_793_404_800);
        state.theme = ThemeChoice::Light;
        state.lock_after = 0;
        state.forget_wallet();
        assert_eq!(state.phrase_checked, None);
        assert!(state.theme == ThemeChoice::Light);
        assert_eq!(state.lock_after, 0);
        assert_eq!(state.prefs(&Default::default()).phrase_checked, None);
    }

    /// another wallet starts from the defaults for its own settings; the app's stay.
    #[test]
    fn another_wallet_has_its_own_settings_and_the_apps_stay() {
        let mut state = SettingsState::new(true, Section::Wallets, false);
        state.theme = ThemeChoice::Light;
        state.unit = 2;
        state.set("hide-amounts", true);
        state.lock_after = 0;
        state.set("new-address", false);
        state.phrase_checked = Some(1_793_404_800);
        state.reset_wallet();
        assert!(state.theme == ThemeChoice::Light);
        assert_eq!(state.unit, 2);
        assert!(state.is_on("hide-amounts"));
        assert_eq!(state.lock_after, 1);
        assert!(state.is_on("new-address"));
        assert_eq!(state.phrase_checked, None);
    }
}

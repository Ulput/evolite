//! The app: the core's handle, its last snapshot, what each screen keeps between frames, and
//! the frame itself — which screen is open, the sidebar, and the theme.

#[cfg(feature = "dev-tools")]
mod dev;
// The whole app on the demo core, driven by simulated clicks and keys (egui_kittest). It
// opens screens by their `--screen` presets, which exist only with `dev-tools`.
#[cfg(all(test, demo_core, feature = "dev-tools"))]
mod ui_tests;
// FEAT-0037: testnet and mainnet, a switch by starting again.
mod network;
// BUG-169: a screen entered from several places goes back to where it was entered from.
mod back;

use crate::cli::{CoreChoice, Launch};
use crate::components::{Assets, txt};
use crate::context::Ctx;
use crate::screens::Screen;
use crate::screens::onboarding::{Onboarding, Outcome};
use crate::screens::settings::{Section, ThemeChoice};
use crate::{icons, screens, theme};
use egui::{Frame, Margin, Panel, Stroke};
use evolite_api::{Command, DoneWhat, Event, Snapshot, VaultState};
use evolite_core::Core;

/// What "Switching…" waits for (BUG-39 №15).
#[derive(Clone, Copy, Debug, PartialEq)]
enum WalletBusy {
    /// "Add wallet": the core making room for the new one.
    Adding,
    /// "‹ Back to "…"": the core going back to the wallet the adding started from.
    Back,
}

/// "Switching…" goes after this long even with no answer: never a spinner for good.
const WALLET_BUSY_FOR: std::time::Duration = std::time::Duration::from_secs(60);

/// TECH-spend-flow: every screen state that forgets, in one list (AC-T2): the lock, a wallet
/// switch and an identity switch go through it. A macro over the fields, so it borrows only
/// them (the lock's frame holds the snapshot meanwhile).
macro_rules! screen_states {
    ($app:expr) => {
        [
            &mut $app.fund_address as &mut dyn crate::screen_state::ScreenState,
            &mut $app.identity,
            &mut $app.pool,
            &mut $app.collection,
            &mut $app.contacts,
            &mut $app.create_identity,
            &mut $app.requests,
            &mut $app.tokens,
            &mut $app.workshop,
            &mut $app.identity_keys,
            &mut $app.send,
        ]
    };
}

/// Each screen state of [`screen_states`] forgets, for `$why`.
macro_rules! forget_screens {
    ($app:expr, $why:expr) => {
        for state in screen_states!($app) {
            state.forget($why);
        }
    };
}
#[cfg(all(test, demo_core, feature = "dev-tools"))]
pub(crate) use {forget_screens, screen_states};

pub struct App {
    a: Assets,
    pub core: Core,
    /// The last snapshot from the core; `None` until the first one arrives.
    snapshot: Option<Snapshot>,
    /// FEAT-0004 B: the open wallet's pause as the spends' password fields count it down, cut
    /// as the core cuts it when the clock is set back.
    spend_pause: crate::screens::pause::Cut,
    screen: Screen,
    /// The screen of the wallet drawn last: when it differs from `screen`, the person left it.
    drawn: Screen,
    /// BUG-169: where Send goes back to (one step); none off a returning screen.
    back: Option<back::Back>,
    /// History's filters and search (FEAT-0009): kept for this wallet and this unlock only.
    history: screens::activity_filters::History,
    send: screens::send::SendForm,
    receive: screens::receive::ReceiveForm,
    identity: screens::identity::IdentityState,
    /// FEAT-0015 stage 2: the Platform address funded from Core.
    fund_address: screens::fund_address::FundAddressState,
    contacts: screens::contacts::ContactsState,
    pool: screens::shielded::PoolState,
    requests: screens::app_requests::AppRequests,
    collection: screens::collection::CollectionState,
    /// FEAT-0019: the tokens screen, its dialogs and their answers.
    tokens: screens::tokens::TokensState,
    /// FEAT-0038: the Workshop's pages (W1–W4) and the new collection's form.
    workshop: screens::workshop::WorkshopState,
    settings: screens::settings::SettingsState,
    create_identity: screens::create_identity::CreateIdentityForm,
    /// BUG-351: whether the last frame's snapshot had the sync done — a payment refused «wait for
    /// the sync to finish» while it ran is let go of once it ends ([`App::forget_not_synced`]).
    sync_was_done: bool,
    /// FEAT-0020 K1.
    identity_keys: screens::identity::KeysState,
    unlock: screens::unlock::UnlockForm,
    onboarding: Option<Onboarding>,
    /// The screenshot tools' state (`dev-tools`).
    #[cfg(feature = "dev-tools")]
    dev: dev::DevState,
    /// The last spend's answer and whether it went through: the test of every paying dialog
    /// (BUG-274) tells a success from a refusal by it.
    #[cfg(test)]
    pub last_done: Option<(String, bool)>,
    /// The demo has no wallet behind most spends and refuses them («NotAvailable»): on, such a
    /// refusal reaches the screens as the spend gone through — the test of every paying dialog
    /// (BUG-274) sees what each does after a success.
    #[cfg(test)]
    pub pretend_paid: bool,
    /// When the core was last told the person is here (for its auto-lock).
    touched: Option<std::time::Instant>,
    /// The system's "show animations", and when it was read.
    system_motion: Option<(std::time::Instant, bool)>,
    /// The vault as the last snapshot had it: a lock is seen once, when it happens.
    vault: Option<VaultState>,
    /// What the core was last told of "New address…" and "Fiat rate".
    core_told: Option<(bool, Option<&'static str>, bool, bool)>,
    /// The «Advanced» mode last said to the core while its snapshot said otherwise:
    /// said once, again only when what is wanted changes ([`advanced_to_tell`]).
    advanced_asked: Option<bool>,
    /// When the rate was last asked for because Send or «Request an amount» needed it
    /// (FEAT-0008, AC-T4).
    rate_asked: Option<evolite_api::Timestamp>,
    /// For `on_exit`, which gets no context: the copied phrase is wiped there too.
    egui_ctx: Option<egui::Context>,
    /// The data folder; `None` in the demo. Its `settings.json` holds the app's settings, each
    /// wallet's folder that wallet's. What both hold now, together.
    data_dir: Option<std::path::PathBuf>,
    /// The app's common folder (FEAT-0037): its `settings.json` holds the app's settings, the same
    /// for both networks; the last network chosen. `None` in the demo.
    app_dir: Option<std::path::PathBuf>,
    /// The other network's folder and wallets, for the switch (FEAT-0037).
    networks: network::Networks,
    /// A switch of network under way.
    net_switch: Option<network::Switching>,
    /// The network asked for is open in another window: said (AC-A6).
    switch_held: Option<evolite_api::Network>,
    /// The switch to this network did not start evolite there (review r1, Should 1): said.
    switch_failed: Option<evolite_api::Network>,
    /// Tests: the run a switch starts has ended (review r1, Should 1).
    #[cfg(test)]
    pub(crate) restart_ends: std::sync::Arc<std::sync::atomic::AtomicBool>,
    /// The command a switch would start again with (tests start nothing, AC-T6б).
    #[cfg(test)]
    pub(crate) restarted: Option<Vec<std::ffi::OsString>>,
    saved_prefs: crate::prefs::Prefs,
    /// The app's `settings.json` as read at the start: a file from before also holds the
    /// one wallet's settings, taken by that wallet ([`crate::prefs::load_wallet`]).
    read_prefs: crate::prefs::Prefs,
    /// The wallet whose settings are in [`Self::settings`] now; `None` before the first
    /// snapshot and while a wallet is being added.
    prefs_wallet: Option<String>,
    /// the wallet menu under the switcher is open.
    wallet_menu: bool,
    /// Which visit of the screen this is: its widgets, and so its scroll position, live under
    /// this number (BUG-48).
    visits: Visits<Screen>,
    /// "Add wallet" asked: the onboarding to open (none: the welcome screen) once the
    /// core has made room for the new wallet.
    adding: Option<Option<screens::onboarding::Flow>>,
    /// "Forgot the password?" for a wallet that was not open: its deletion, without the
    /// password, opens over its unlock screen.
    forgot_other: Option<String>,
    /// "Add wallet" or "‹ Back to "…"" clicked and the core has not answered yet: "Switching…"
    /// shows at once (BUG-39 №15), for [`WALLET_BUSY_FOR`] at most.
    wallet_busy: Option<(std::time::Instant, WalletBusy)>,
    /// The open wallet the screens' state belongs to: another one clears it (BUG-45).
    screens_wallet: Option<String>,
    /// TECH-spend-flow: the identity the wallet acts as, for the screens' state: another one
    /// ends the paid windows asked for the last one (`Why::IdentitySwitch`).
    screens_identity: Option<String>,
    /// "Open "…"" over the screen (Figma 29), while open.
    switching: Option<screens::switch_wallet::SwitchForm>,
    /// While a wallet is being added: the name of the one "‹ Back to "…"" goes back to.
    adding_back: Option<String>,
    /// Wallets already given their default name ([`Self::name_unnamed`]): asked once each.
    named: std::collections::HashSet<String>,
    /// The identity worked as, kept between runs; asked for again after the unlock
    /// until `identity_restored`.
    chosen_identity: Option<String>,
    identity_restored: bool,
    /// the system notifications, and the history's proofs they were last compared with.
    notifier: crate::notify::Notifier,
    seen: Option<std::collections::HashMap<u64, evolite_api::Proof>>,
    /// What the fonts were installed for: the language (Chinese, Japanese and Korean need their
    /// own) and whether the language picker was open (it shows every language's name).
    fonts: (crate::i18n::Lang, bool),
    /// Whether the window is kept out of screen captures now (a phrase is on screen).
    capture_hidden: bool,
    /// SEC-3: the window's input scope is a password's.
    secret_scope: bool,
    /// Screens and long frames for the journal.
    watch: crate::diagnostics::FrameWatch,
}

impl App {
    pub fn new(cc: &eframe::CreationContext<'_>, launch: Launch) -> Self {
        let art = evolite_core::ArtOptions {
            cache: Some(crate::cli::cache_for(&launch.core)),
            ..Default::default()
        };
        Self::with_art(cc, launch, art)
    }

    /// [`Self::new`] with NFT pictures drawn and kept as `art` says; the UI tests pass
    /// [`evolite_core::ArtOptions::off`].
    #[allow(
        clippy::too_many_lines,
        reason = "kept as one piece when the rule came in (TECH-quality-stage1); split it when it next changes"
    )]
    pub(crate) fn with_art(
        cc: &eframe::CreationContext<'_>,
        launch: Launch,
        art: evolite_core::ArtOptions,
    ) -> Self {
        // eframe restores egui's memory from the last run, scroll offsets too, and the visits
        // of the screens count from 1 again: a screen would open at the offset of whatever
        // held its number then (BUG-102).
        cc.egui_ctx
            .data_mut(|d| d.remove_by_type::<egui::containers::scroll_area::State>());
        #[cfg(feature = "dev-tools")]
        let mut launch = launch;
        egui_extras::install_image_loaders(&cc.egui_ctx);
        // Arabic: the whole frame mirrored (menu on the right), see `rtl`.
        cc.egui_ctx.add_plugin(crate::rtl::Mirror::default());
        // Before the mirror's output: the ring is mirrored with the frame.
        cc.egui_ctx.add_plugin(crate::focus::FocusRing::default());
        let p = if launch.dark {
            theme::DARK
        } else {
            theme::LIGHT
        };
        theme::apply_visuals(&cc.egui_ctx, &p);
        let repaint = cc.egui_ctx.clone();
        #[cfg(demo_core)]
        let demo = matches!(launch.core, CoreChoice::Mock) || !cfg!(feature = "real");
        #[cfg(not(demo_core))]
        let demo = false;
        // "Own node" is set: for the journal, whether only.
        let own_node = match &launch.core {
            CoreChoice::Real(dir) => dir.join("core-node.txt").exists(),
            #[cfg(demo_core)]
            CoreChoice::Mock => false,
        };
        // `--zoom` first: `--window`'s size is in points, so the window grows with it.
        #[cfg(feature = "dev-tools")]
        if let Some(zoom) = launch.dev.zoom {
            cc.egui_ctx.set_zoom_factor(zoom);
        }
        // `--window`: Windows may open the window maximized whatever size was asked for.
        #[cfg(feature = "dev-tools")]
        if let Some([w, h]) = launch.dev.window {
            cc.egui_ctx
                .send_viewport_cmd(egui::ViewportCommand::Maximized(false));
            cc.egui_ctx
                .send_viewport_cmd(egui::ViewportCommand::InnerSize(egui::vec2(w, h)));
        }
        let data_dir = match &launch.core {
            CoreChoice::Real(dir) if !demo => Some(dir.clone()),
            _ => None,
        };
        let app_dir = data_dir.as_ref().map(|_| launch.app_dir.clone());
        // The other network's folder: the same one with `--data-dir` (the common folder is the
        // data folder then), else its own beside this one.
        let other = network::other(launch.network);
        let other_dir = data_dir.as_ref().map(|dir| {
            if Some(dir) == app_dir.as_ref() {
                dir.clone()
            } else {
                crate::cli::network_dir(other)
            }
        });
        let other_wallets = other_dir
            .as_deref()
            .map_or(0, |d| evolite_core::wallets_on(d, other));
        let networks = network::Networks {
            own_dir: data_dir.clone(),
            other_wallets,
            other_wallets_read: other_wallets,
            other_dir,
            app_dir: app_dir.clone(),
            switched: launch.switched,
        };
        let core = match launch.core {
            // The demo on mainnet only for screenshots of how mainnet looks; it has no wallet.
            #[cfg(demo_core)]
            CoreChoice::Mock => {
                evolite_core::network::choose(launch.network);
                Core::mock(art, move || repaint.request_repaint())
            }
            #[cfg(feature = "real")]
            CoreChoice::Real(ref dir) => {
                Core::real_on(launch.network, dir.clone(), art, move || {
                    repaint.request_repaint()
                })
                .expect("one network per process")
            }
            // Built without the real core: the demo is all there is.
            #[cfg(not(feature = "real"))]
            CoreChoice::Real(_) => Core::mock(art, move || repaint.request_repaint()),
        };
        // The Figma example only with the example wallet.
        let send = if demo {
            screens::send::SendForm {
                previewed: "@alice".into(),
                ..Default::default()
            }
        } else {
            screens::send::SendForm::empty()
        };
        let mut app = Self {
            a: Assets {
                p,
                icons: icons::Icons::load(),
                avatars: Default::default(),
            },
            core,
            unlock: Default::default(),
            snapshot: None,
            spend_pause: Default::default(),
            screen: launch.screen,
            drawn: launch.screen,
            back: None,
            history: Default::default(),
            send,
            receive: Default::default(),
            requests: Default::default(),
            identity: Default::default(),
            fund_address: Default::default(),
            contacts: Default::default(),
            pool: Default::default(),
            collection: Default::default(),
            tokens: Default::default(),
            workshop: Default::default(),
            settings: screens::settings::SettingsState::new(launch.dark, Section::Network, false),
            create_identity: Default::default(),
            sync_was_done: false,
            identity_keys: Default::default(),
            #[cfg(feature = "dev-tools")]
            dev: dev::DevState::new(&launch.dev, launch.screen),
            #[cfg(test)]
            last_done: None,
            #[cfg(test)]
            pretend_paid: false,
            system_motion: None,
            #[cfg(feature = "dev-tools")]
            onboarding: launch.dev.onboarding.take(),
            #[cfg(not(feature = "dev-tools"))]
            onboarding: None,
            touched: None,
            vault: None,
            egui_ctx: None,
            data_dir,
            app_dir,
            networks,
            net_switch: None,
            switch_held: None,
            switch_failed: None,
            #[cfg(test)]
            restart_ends: Default::default(),
            #[cfg(test)]
            restarted: None,
            saved_prefs: Default::default(),
            read_prefs: Default::default(),
            prefs_wallet: None,
            wallet_menu: false,
            visits: Visits::default(),
            adding: None,
            forgot_other: None,
            wallet_busy: None,
            screens_wallet: None,
            screens_identity: None,
            switching: None,
            adding_back: None,
            named: Default::default(),
            core_told: None,
            advanced_asked: None,
            rate_asked: None,
            notifier: Default::default(),
            seen: None,
            chosen_identity: None,
            identity_restored: false,
            fonts: (crate::i18n::Lang::Ru, false),
            capture_hidden: false,
            secret_scope: false,
            watch: Default::default(),
        };
        #[cfg(feature = "dev-tools")]
        app.apply_presets(&cc.egui_ctx, &launch.dev, demo);
        // SEC-2 B5: a secret a crashed run left on the clipboard goes now.
        if let Some(dir) = &app.data_dir {
            crate::clipboard::start(dir.join("clipboard-secret"));
        }
        if let (Some(dir), Some(common)) = (&app.data_dir, &app.app_dir) {
            // The app's settings from the common folder (FEAT-0037); the network folder's file
            // from before for a wallet's part not taken yet.
            let saved = crate::prefs::app_prefs(common, dir, app.networks.other_dir.as_deref());
            app.settings.apply(&saved, &mut app.collection.trusted);
            let old = crate::prefs::load(&crate::prefs::path(dir));
            app.chosen_identity = old.identity.clone().or(saved.identity.clone());
            app.read_prefs = old;
        }
        #[cfg(feature = "dev-tools")]
        app.apply_settings_presets(&launch.dev);
        app.saved_prefs = app.settings.prefs(&app.collection.trusted);
        app.saved_prefs.identity = app.chosen_identity.clone();
        // The language: `--lang`, else the one chosen, else the system's; the example wallet
        // stays Russian, as in Figma, unless asked.
        let lang = launch.lang.or(app.settings.lang).unwrap_or_else(|| {
            if demo {
                crate::i18n::Lang::Ru
            } else {
                crate::i18n::system()
            }
        });
        crate::i18n::set(lang);
        theme::install_fonts(&cc.egui_ctx, lang, false);
        app.fonts = (lang, false);
        app.tell_core_settings();
        evolite_core::diag::record(evolite_core::diag::Record::Start(
            crate::diagnostics::build(
                lang.code(),
                app.a.p.dark,
                cc.egui_ctx.pixels_per_point(),
                evolite_core::network::current(),
                own_node,
                demo,
            ),
        ));
        #[cfg(feature = "dev-tools")]
        app.unlock_for_shot();
        app
    }

    /// The script check (`--screen probe`, dev-tools) is open.
    fn probe_open(&self) -> bool {
        #[cfg(feature = "dev-tools")]
        return self.screen == Screen::Probe;
        #[cfg(not(feature = "dev-tools"))]
        false
    }

    /// `--screen first-run-mode` (dev-tools): the very first run's question, the demo's wallets
    /// not counted.
    fn first_run_preset(&self) -> bool {
        #[cfg(feature = "dev-tools")]
        return self.dev.first_run_preset;
        #[cfg(not(feature = "dev-tools"))]
        false
    }

    /// `--open` (dev-tools) only looks: it writes no settings and names no wallet.
    fn looking_only(&self) -> bool {
        #[cfg(feature = "dev-tools")]
        return self.dev.real_shot;
        #[cfg(not(feature = "dev-tools"))]
        false
    }

    /// what is new in `snapshot` goes to the system's notifications while the window is
    /// not in front (in front, the screens show it). The demo's example history never does.
    fn notify_changes(&mut self, ctx: &egui::Context, snapshot: &Snapshot) {
        let Some(wallet) = snapshot
            .wallet
            .as_ref()
            .filter(|_| !crate::is_demo(snapshot))
        else {
            self.seen = None;
            return;
        };
        let wanted = crate::notify::Wanted {
            incoming: self.settings.is_on("notify-incoming"),
            locks: self.settings.is_on("notify-locks"),
        };
        let notes = crate::notify::changes(
            self.seen.as_ref(),
            &wallet.activity,
            chrono::Utc::now().timestamp(),
            wanted,
        );
        self.seen = Some(crate::notify::proofs(&wallet.activity));
        if !ctx.input(|i| i.focused) {
            for note in &notes {
                self.notifier.show(note);
            }
        }
    }

    /// The settings the core acts on (auto-lock, the receive address, the rate), sent whole:
    /// at the start and to a new core after a deletion.
    fn tell_core_settings(&mut self) {
        for command in self.settings.core_commands() {
            self.core.send(command);
        }
        self.core_told = Some(self.core_settings());
    }

    /// The part of [`Self::tell_core_settings`] a switch changes in Settings.
    /// «Fiat rate» on and Send or «Request an amount» open: the rate is asked for again once it
    /// is older than 4 minutes, at most once in 4 minutes (the architect, 2026-11-07; the
    /// customer, analyst-107). The same command as the setting's: it restarts the 30-minute
    /// round with a fetch now. Nothing is asked with the setting off or the screens closed.
    fn rate_to_ask(&self, snapshot: &evolite_api::Snapshot) -> Option<(i64, Command)> {
        let currency = self.settings.fiat_currency()?;
        let open = match (self.screen, &snapshot.wallet) {
            (Screen::Send, Some(_)) => true,
            (Screen::Receive, Some(w)) => self.receive.requesting(w, snapshot.network),
            _ => false,
        };
        let now = chrono::Local::now().timestamp();
        let at = snapshot.fiat.as_ref().map(|f| f.at);
        evolite_api::fiat::ask_now(open, at, self.rate_asked, now).then(|| {
            (
                now,
                Command::FiatRate {
                    currency: Some(currency.to_owned()),
                },
            )
        })
    }

    fn core_settings(&self) -> (bool, Option<&'static str>, bool, bool) {
        (
            self.settings.is_on("new-address"),
            self.settings.fiat_currency(),
            self.settings.is_on("stranger-pictures"),
            // Р1: turned on or off, the core is told at once.
            self.settings.is_on("update-check"),
        )
    }

    /// FEAT-0045: a backup button pressed opens its dialog; the path chosen goes to the core,
    /// a save with the wallet's half of the settings (the architect, answer 5).
    fn backup_step(&mut self) {
        use crate::backup_file::Pick;
        let state = &mut self.settings.backup_file;
        if std::mem::take(&mut state.off) {
            self.core.send(Command::SetAutoBackup {
                folder: None,
                settings: None,
            });
            return;
        }
        if let Some(pick) = state.want.take() {
            let name = self
                .snapshot
                .as_ref()
                .and_then(|s| s.wallets.iter().find(|w| w.open))
                .map_or_else(String::new, |w| w.name.clone());
            let day = chrono::Local::now().format("%Y-%m-%d").to_string();
            let name = crate::backup_file::default_name(&name, evolite_core::network::name(), &day);
            state.said = None;
            state.asked = Some((pick, crate::backup_file::ask(pick, &name)));
        }
        let Some((pick, rx)) = &state.asked else {
            return;
        };
        let pick = *pick;
        let chosen = match rx.try_recv() {
            Ok(chosen) => chosen,
            Err(std::sync::mpsc::TryRecvError::Empty) => return,
            Err(std::sync::mpsc::TryRecvError::Disconnected) => None,
        };
        state.asked = None;
        let Some(path) = chosen else {
            return;
        };
        // The folder of the automatic copies: no answer to wait for on the screen.
        if pick == Pick::Folder {
            let mut now = self.settings.prefs(&self.collection.trusted);
            now.identity = self.chosen_identity.clone();
            let (_, wallet) = crate::prefs::split(&now);
            self.core.send(Command::SetAutoBackup {
                folder: Some(path),
                settings: serde_json::to_string(&wallet).ok(),
            });
            return;
        }
        state.waiting = Some(pick);
        let command = match pick {
            Pick::Save => {
                let mut now = self.settings.prefs(&self.collection.trusted);
                now.identity = self.chosen_identity.clone();
                let (_, wallet) = crate::prefs::split(&now);
                Command::SaveBackup {
                    path,
                    settings: serde_json::to_string(&wallet).ok(),
                }
            }
            Pick::Open => Command::RestoreBackup { path },
            Pick::Folder => return,
        };
        self.core.send(command);
    }

    /// FEAT-0045: the wallet's settings a restored file holds, filling only what is not set
    /// here (review r1, Must 1); the app's own stay.
    fn take_backup_settings(&mut self, from: &str) {
        let Ok(from) = serde_json::from_str::<crate::prefs::Prefs>(from) else {
            return;
        };
        let mut now = self.settings.prefs(&self.collection.trusted);
        now.identity = self.chosen_identity.clone();
        crate::prefs::take_wallet_half(&mut now, &from);
        self.settings.apply(&now, &mut self.collection.trusted);
        self.chosen_identity = now.identity.clone();
        self.tell_core_settings();
    }

    /// Writes the settings when they changed since the last write (a click, not every frame).
    fn save_prefs(&mut self) {
        // `--open` looks and changes nothing, not even the settings its presets show.
        if self.looking_only() {
            return;
        }
        let (Some(dir), Some(common)) = (&self.data_dir, &self.app_dir) else {
            return;
        };
        let mut now = self.settings.prefs(&self.collection.trusted);
        now.identity = self.chosen_identity.clone();
        if now == self.saved_prefs {
            return;
        }
        // the app's part to the data folder, the wallet's to its folder. With no wallet
        // open, only the app's — but an old file not split yet is written whole, so its wallet
        // part is not lost before its wallet takes it.
        // The app's part to the common folder (FEAT-0037). An old file in the network folder is
        // left as it was, so its wallet part is there until its wallet takes it; with
        // `--data-dir` that file is the common one, and is written whole while it holds one.
        let (app, wallet) = crate::prefs::split(&now);
        let app_file = crate::prefs::path(common);
        let written = match &self.prefs_wallet {
            Some(id) => crate::prefs::save(&app_file, &app)
                .and_then(|()| crate::prefs::save(&crate::prefs::wallet_path(dir, id), &wallet)),
            None if common == dir && self.read_prefs != crate::prefs::Prefs::default() => {
                crate::prefs::save(&app_file, &now)
            }
            None => crate::prefs::save(&app_file, &app),
        };
        if let Err(e) = written {
            eprintln!("settings not saved: {e}");
        }
        self.saved_prefs = now;
    }

    /// a wallet the core added without a name (new, or moved from an old folder) is
    /// named once, in the interface language of the moment. `--open` changes nothing.
    fn name_unnamed(&mut self, snapshot: &Snapshot) {
        if self.looking_only() {
            return;
        }
        for (place, w) in snapshot.wallets.iter().enumerate() {
            if w.name.is_empty() && self.named.insert(w.id.clone()) {
                self.core.send(Command::RenameWallet {
                    id: w.id.clone(),
                    name: screens::wallets::default_name(place),
                    color: w.color,
                });
            }
        }
    }

    /// the snapshot's open wallet is not the one whose settings are shown — the first
    /// snapshot, a switch, an added or a deleted wallet. Its own settings come in; the app's
    /// stay. A wallet without a file keeps what is on screen when nothing was open before (a
    /// new wallet keeps what its onboarding chose; the first wallet after an update keeps the
    /// old file's), else it starts from the defaults.
    fn follow_open_wallet(&mut self, snapshot: &Snapshot) {
        let open = snapshot
            .wallets
            .iter()
            .find(|w| w.open)
            .map(|w| w.id.clone());
        if open == self.prefs_wallet || crate::is_demo(snapshot) {
            return;
        }
        let before = self.prefs_wallet.take();
        let switched = before.is_some();
        let loaded = match (&self.data_dir, &open) {
            (Some(dir), Some(id)) => crate::prefs::load_wallet(dir, id, &self.read_prefs),
            _ => None,
        };
        // After the first time, the old file's wallet part belongs to no other wallet.
        self.read_prefs = Default::default();
        if switched || loaded.is_some() {
            self.settings.reset_wallet();
            self.collection.trusted.clear();
            self.chosen_identity = None;
            self.identity_restored = false;
            if let Some(saved) = &loaded {
                self.settings.apply(saved, &mut self.collection.trusted);
                self.chosen_identity = saved.identity.clone();
            }
        }
        if switched {
            // A new core over the other wallet knows none of the settings it acts on.
            self.tell_core_settings();
            self.wallet_menu = false;
            self.unlock = Default::default();
        }
        self.prefs_wallet = open;
        // Written at once: each part to its file (an old file is split now).
        self.saved_prefs = Default::default();
    }

    /// BUG-45: what the screens hold of one wallet — a top-up's "Credits added", the saved
    /// CSV, answers, forms half typed — is not shown in the next one. Only when another wallet
    /// opens: "Add wallet" then "Back to" the same one keeps it.
    fn follow_wallet_screens(&mut self, ctx: &egui::Context, snapshot: &Snapshot) {
        // TECH-spend-flow: the wallet acts as another identity of its own (the same wallet):
        // a window asked for the last one is over; the core still finishes what it was asked.
        let identity = snapshot
            .wallet
            .as_ref()
            .and_then(|w| w.identity.as_ref())
            .map(|i| i.id.clone());
        let same_wallet = snapshot
            .wallets
            .iter()
            .find(|w| w.open)
            .is_some_and(|open| self.screens_wallet.as_deref() == Some(open.id.as_str()));
        if same_wallet
            && identity.is_some()
            && self.screens_identity.is_some()
            && identity != self.screens_identity
        {
            forget_screens!(self, crate::screen_state::Why::IdentitySwitch);
        }
        if identity.is_some() {
            self.screens_identity = identity;
        }
        let Some(open) = snapshot.wallets.iter().find(|w| w.open) else {
            return;
        };
        if self.screens_wallet.as_deref() == Some(open.id.as_str()) {
            return;
        }
        if self.screens_wallet.replace(open.id.clone()).is_none() {
            return;
        }
        // Another wallet's screens open at the top (BUG-102).
        self.visits.forget();
        forget_screens!(self, crate::screen_state::Why::WalletSwitch);
        self.receive = Default::default();
        // BUG-228: another wallet ends the reading of a phrase shown.
        self.settings.phrase_reading.off();
        self.settings.check_reading.off();
        screens::activity::forget(ctx);
        // FEAT-0009 R-5: another wallet starts from «All».
        self.history = Default::default();
    }

    /// Any input means the person is here: the core's auto-lock starts again. Told at most
    /// every few seconds, not every frame.
    fn touch(&mut self, ctx: &egui::Context) {
        let active = ctx.input(|i| {
            i.events.iter().any(|e| {
                matches!(
                    e,
                    egui::Event::PointerMoved(_)
                        | egui::Event::PointerButton { .. }
                        | egui::Event::MouseWheel { .. }
                        | egui::Event::Key { .. }
                        | egui::Event::Text(_)
                )
            })
        });
        let due = self
            .touched
            .is_none_or(|at| at.elapsed() >= std::time::Duration::from_secs(5));
        if active && due {
            self.core.send(Command::Touch);
            self.touched = Some(std::time::Instant::now());
        }
    }

    /// Opens Identity with the contest card of `identity`'s claim on `label` (FEAT-0021, every
    /// entry: AC-T21). When another identity of the wallet claimed it, the wallet acts as that
    /// one first, and the card opens once the snapshot shows it.
    pub(crate) fn open_contest(&mut self, identity: &str, label: &str) {
        let shown = self
            .snapshot
            .as_ref()
            .and_then(|s| s.wallet.as_ref())
            .and_then(|w| w.identity.as_ref())
            .map(|i| i.id.clone());
        if shown.as_deref() != Some(identity) {
            self.core.send(Command::ChooseIdentity {
                id: identity.to_owned(),
            });
        }
        self.identity.open_contest(identity, label);
        self.screen = Screen::Identity;
    }

    /// Hands each answer from the core to whoever asked.
    #[allow(
        clippy::cognitive_complexity,
        clippy::too_many_lines,
        reason = "kept as one piece when the rule came in (TECH-quality-stage1); split it when it next changes"
    )]
    fn take_events(&mut self, ctx: &egui::Context) {
        for event in self.core.events() {
            #[cfg(test)]
            let event = match event {
                Event::Done {
                    what,
                    result: Err(evolite_api::CoreError::NotAvailable(_)),
                    ask,
                } if self.pretend_paid => Event::Done {
                    what,
                    result: Ok(()),
                    ask,
                },
                Event::Sent {
                    id,
                    result: Err(evolite_api::CoreError::NotAvailable(_)),
                } if self.pretend_paid => Event::Sent {
                    id,
                    result: Ok(evolite_api::SentPayment {
                        txid: "demo".into(),
                        amount: 0,
                        fee: 0,
                        relayed: true,
                    }),
                },
                other => other,
            };
            #[cfg(test)]
            match &event {
                Event::Done { what, result, .. } => {
                    self.last_done = Some((
                        format!("{what:?} {:?}", result.as_ref().err()),
                        result.is_ok(),
                    ));
                }
                Event::Sent { result, .. } => {
                    self.last_done =
                        Some((format!("Send {:?}", result.as_ref().err()), result.is_ok()));
                }
                Event::AddressFunded { .. } => {
                    self.last_done = Some(("FundAddress".into(), true));
                }
                _ => {}
            }
            match &event {
                Event::Snapshot(snapshot) => {
                    self.follow_open_wallet(snapshot);
                    self.follow_wallet_screens(ctx, snapshot);
                    self.name_unnamed(snapshot);
                    self.notify_changes(ctx, snapshot);
                    self.history.new_snapshot();
                    self.receive.new_snapshot();
                    self.snapshot = Some((**snapshot).clone());
                    // Shown with its default name until the rename lands — and always under
                    // `--open`, which writes nothing (a wallet made by the core alone, e.g. a
                    // live test's restore, has no name in the index).
                    if let Some(s) = self.snapshot.as_mut() {
                        screens::wallets::show_default_names(&mut s.wallets);
                        demo_notes_in_language(s);
                    }
                    #[cfg(feature = "dev-tools")]
                    self.dev_snapshot(ctx);
                }
                Event::NameSuggestions { seq, result } => {
                    self.send.names.on_answer(*seq, result);
                    self.contacts.on_suggestions(*seq, result);
                }
                Event::NameResolved { name, result } => {
                    if *name == self.send.asked {
                        self.send.resolution = Some(result.clone());
                    }
                    self.contacts.on_resolved(name, result);
                    self.tokens.on_resolved(name, result);
                }
                Event::Done {
                    what: DoneWhat::Contact,
                    result,
                    ask,
                } => {
                    self.contacts.on_done(*ask, result);
                    self.send.on_contact_done(*ask, result);
                }
                Event::Done {
                    what: DoneWhat::AddressBook,
                    result,
                    ..
                } => self.send.on_book_done(result),
                Event::Done {
                    what: DoneWhat::Profile,
                    result,
                    ask,
                } => self.identity.on_profile_saved(*ask, result),
                Event::Done {
                    what: DoneWhat::Note,
                    result,
                    ..
                } => screens::activity::on_note_done(ctx, result),
                Event::Done {
                    what: DoneWhat::TaxCategory,
                    result,
                    ..
                } => screens::activity_tax::on_tax_done(ctx, result),
                Event::Done {
                    what: DoneWhat::Rebroadcast,
                    result,
                    ..
                } => screens::activity_resend::on_resend_done(ctx, result),
                // BUG-204: «Try again» / «Start over» on a file set aside.
                Event::Done {
                    what: DoneWhat::LocalFile,
                    result,
                    ..
                } => {
                    let file = ctx.data_mut(|d| {
                        let id = screens::set_aside::asked_id();
                        let file = d.get_temp::<evolite_api::LocalFile>(id);
                        d.remove::<evolite_api::LocalFile>(id);
                        file
                    });
                    screens::set_aside::on_done(ctx, file, result);
                    // Read again or started over: its banner goes now, before the next snapshot.
                    if result.is_ok() {
                        if let Some(w) = self.snapshot.as_mut().and_then(|s| s.wallet.as_mut()) {
                            w.set_aside.retain(|s| Some(s.file) != file);
                        }
                        #[cfg(feature = "dev-tools")]
                        self.dev.set_aside.retain(|f| Some(*f) != file);
                    }
                }
                Event::Sent { id, result } => self.send.on_sent(*id, result),
                Event::Settled { .. } => {}
                Event::PaymentPreview { to, result } => self.send.on_preview(to, result),
                Event::Coins { ask, result } => {
                    // TECH-bug-prevention (г): the 300 coins of a many-coins preset.
                    #[cfg(feature = "dev-tools")]
                    let result = &self.dev_coins(result);
                    // Each takes only the answer to its own ask (BUG-201).
                    self.send.on_coins(*ask, result);
                    self.receive.on_coins(*ask, result);
                }
                // FEAT-0030: the plan of a payment from «Mixed».
                Event::MixedPreview { ask, result } => self.send.on_mixed_preview(*ask, result),
                // FEAT-0048 step 2: the plan of fully mixed coins to Platform — each screen takes
                // only its own ask's.
                Event::MixedLockPreview { ask, result } => {
                    self.create_identity.pool.mixed.on_preview(*ask, result);
                    self.pool.mixed.on_preview(*ask, result);
                    if let Some(top_up) = self.identity.top_up.as_mut() {
                        top_up.mixed.on_preview(*ask, result);
                    }
                }
                Event::Done {
                    what: DoneWhat::Gift,
                    result,
                    ask,
                } => self.collection.on_gift_done(*ask, result),
                Event::Done {
                    what: DoneWhat::Unlock,
                    result,
                    ..
                } => self.unlock.on_answer(result),
                // Another wallet by its password: from "Open "…"" or the unlock screen.
                Event::Done {
                    what: DoneWhat::Switch,
                    result,
                    ..
                } => match &mut self.switching {
                    Some(form) => {
                        if form.on_done(result) {
                            self.switching = None;
                        }
                    }
                    None => self.unlock.on_answer(result),
                },
                // The resync is marked: evolite starts again with the same arguments and this
                // window closes. The new one waits for this one to let go of the folder.
                Event::Done {
                    what: DoneWhat::Resync,
                    result,
                    ..
                } => {
                    let marked = self
                        .settings
                        .resync
                        .as_mut()
                        .is_some_and(|form| form.on_done(result));
                    if marked {
                        start_again(ctx);
                    }
                }
                // The wallet is gone: both deletion forms close, the welcome screen follows.
                Event::Done {
                    what: DoneWhat::Delete,
                    result,
                    ..
                } => {
                    let mut gone = false;
                    for form in [&mut self.settings.delete, &mut self.unlock.forgot]
                        .into_iter()
                        .flatten()
                    {
                        gone |= form.on_done(result);
                    }
                    if gone {
                        self.settings.delete = None;
                        self.unlock.forgot = None;
                        self.screen = Screen::Welcome;
                        // What belonged to the deleted wallet goes with it: the day its
                        // phrase was checked, the identity chosen, the NFT issuers trusted. The
                        // person's own choices (theme, auto-lock, switches) stay.
                        self.settings.forget_wallet();
                        self.chosen_identity = None;
                        self.collection.trusted.clear();
                    }
                }
                // Another wallet is gone (R-28): only its dialog closes, the open one stays.
                Event::Done {
                    what: DoneWhat::DeleteOther,
                    result,
                    ..
                } => {
                    if self
                        .settings
                        .delete
                        .as_mut()
                        .is_some_and(|form| form.on_done(result))
                    {
                        self.settings.delete = None;
                    }
                }
                Event::PhraseRevealed(result) => self.settings.on_revealed(result.clone()),
                Event::MessageSigned(result) => screens::message::on_signed(ctx, result),
                Event::Xpub(result) => self.settings.on_xpub(result.clone()),
                // FEAT-0045 step 2: an automatic copy's outcome is in the snapshot.
                Event::Done {
                    what: DoneWhat::AutoBackup,
                    ..
                } => {}
                // FEAT-0054: «Add a collection by id» / «Remove».
                Event::Done {
                    what: DoneWhat::Collection,
                    result,
                    ..
                } => self.settings.on_collection(result),
                Event::BackupSaved(result) => {
                    self.settings.backup_file.waiting = None;
                    self.settings.backup_file.said = Some(crate::backup_file::said_saved(result));
                }
                Event::BackupRestored(result) => {
                    self.settings.backup_file.waiting = None;
                    if let Ok(restored) = result
                        && let Some(from) = restored.settings.as_deref()
                    {
                        self.take_backup_settings(from);
                    }
                    self.settings.backup_file.said =
                        Some(crate::backup_file::said_restored(result));
                }
                Event::IdentityKeyRevealed(result) => {
                    self.identity_keys.on_revealed(result.clone())
                }
                Event::PhraseCheck(result) => self.settings.on_phrase_questions(result),
                Event::PhraseChecked {
                    wrong,
                    passphrase_wrong,
                } => self.settings.on_phrase_checked(
                    *wrong,
                    *passphrase_wrong,
                    chrono::Utc::now().timestamp(),
                ),
                Event::Done {
                    what: DoneWhat::Password,
                    result,
                    ..
                } => self.settings.on_password_changed(result),
                Event::Done {
                    what: DoneWhat::PasswordEachSend,
                    result,
                    ..
                } => self.settings.on_password_each_send(result),
                Event::Done {
                    what: DoneWhat::LargeSpend,
                    result,
                    ..
                } => self.settings.on_large_spend(result),
                Event::Done {
                    what: DoneWhat::Wallet,
                    result,
                    ..
                } => {
                    if self
                        .settings
                        .rename
                        .as_mut()
                        .is_some_and(|form| form.on_done(result))
                        && let Some(form) = self.settings.rename.take()
                        && let Some(snapshot) = self.snapshot.as_mut()
                    {
                        // Saved: shown now, not with the core's next snapshot (BUG-23).
                        form.show_saved(&mut snapshot.wallets);
                    }
                }
                Event::Done {
                    what: DoneWhat::CoreNode,
                    result,
                    ..
                } => self.settings.on_node_saved(result),
                Event::AppRequest { request, ask } => {
                    if let Ok(request) = request
                        && self.settings.is_on("notify-apps")
                        && !ctx.input(|i| i.focused)
                    {
                        self.notifier.show(&crate::notify::app_request(
                            &crate::screens::app_requests::app_label(&request.app),
                        ));
                    }
                    self.requests.on_request(request.clone(), *ask);
                }
                Event::Done {
                    what: DoneWhat::App,
                    result,
                    ask,
                } => self.requests.on_answer(*ask, result.clone()),
                Event::Done {
                    what: DoneWhat::Disconnect,
                    result,
                    ask,
                } => self.requests.on_disconnected(*ask, result.clone()),
                Event::Done {
                    what: DoneWhat::Keys,
                    result,
                    ask,
                } => self.identity_keys.on_changed(*ask, result.clone()),
                Event::Done {
                    what: DoneWhat::KeysRead,
                    result,
                    ..
                } => {
                    self.identity_keys.on_read(result.clone());
                    // FEAT-0057 П2 r2: Contacts' «Check again» is answered too.
                    self.contacts.on_keys_read();
                }
                // FEAT-0020-resend: whichever window sent it.
                // FEAT-0020-resend: the window whose request it answers (`ask`), only.
                Event::Done {
                    what: DoneWhat::Resend,
                    result,
                    ask,
                } => {
                    if !self.identity_keys.on_resent(*ask, result) {
                        self.contacts.on_resent(*ask, result);
                    }
                }
                // "Hide" and "Unshield" share the pool's progress: one move at a time. BUG-317:
                // only the pool's own move, awaited by its flow — a top-up from the pool sent
                // from «Top up the identity» is that window's, and its answer is taken there.
                Event::Progress {
                    what: "shield" | "unshield" | "pool-top-up" | "shield-refund"
                        | "shield-from-mixed",
                    fraction,
                } => self.pool.on_progress(*fraction),
                Event::Done {
                    what: what @ (DoneWhat::Shield | DoneWhat::Unshield | DoneWhat::PoolTopUp),
                    result,
                    ask,
                } => {
                    // UC-7: a top-up from the pool sent from «Top up the identity» is its own.
                    if !(*what == DoneWhat::PoolTopUp && self.identity.on_top_up_done(*ask, result)) {
                        let done = screens::shielded::PoolMove::of(*what);
                        self.pool.on_done(*ask, done, result);
                    }
                    // BUG-317: a move ended, whoever took its answer — no progress left behind
                    // that nothing will end.
                    self.pool.settle_progress();
                }
                // FEAT-0021 R-11: a vote's result, even with the window in the background.
                Event::NameContestEnded {
                    identity,
                    label,
                    result,
                } => {
                    if let Some(note) = crate::notify::name_contest(label, *result) {
                        self.notifier.show_contest(&note, identity, label);
                    }
                }
                Event::NameChecked { label, result } => {
                    if *label == self.create_identity.asked {
                        self.create_identity.check = Some(result.clone());
                    }
                    self.identity.on_name_checked(label, result);
                }
                Event::Done {
                    what: DoneWhat::Name,
                    result,
                    ask,
                } => self.identity.on_name_done(*ask, result),
                Event::Done {
                    what: DoneWhat::Identity,
                    result,
                    ask,
                } => {
                    // Made (FEAT-0014, analyst-44): Identity shows it chosen, with its banner;
                    // the form starts empty for the next one.
                    if self.create_identity.on_done(*ask, result) {
                        let before = self.create_identity.before.take();
                        // FEAT-0021 UC-5: the contested name typed, to claim on Identity now.
                        let claim = self.create_identity.claim.take();
                        self.create_identity = Default::default();
                        self.identity.on_created(before);
                        self.identity.claim_after = claim;
                        if self.screen == Screen::CreateIdentity {
                            self.screen = Screen::Identity;
                        }
                    }
                }
                // Which of the four steps of "Create an identity" the core is on.
                Event::Progress {
                    what: "identity",
                    fraction,
                } => self.create_identity.on_progress(*fraction),
                // FEAT-0048: a creation from the pool: a timer, said as its steps.
                Event::Progress {
                    what: "identity-from-pool",
                    fraction,
                } => self.create_identity.on_pool_progress(*fraction),
                Event::Done {
                    what: DoneWhat::TopUp,
                    result,
                    ask,
                } => {
                    self.identity.on_top_up_done(*ask, result);
                }
                Event::AddressFunded { credited } => self.fund_address.on_funded(*credited),
                // FEAT-0038 W2: the new collection's check, its registration and its answer.
                Event::ContractChecked { draft, result, .. } => {
                    self.workshop.new.on_checked(draft, result)
                }
                Event::ContractRegistered { id, .. } => self.workshop.new.on_registered(id),
                Event::Done {
                    what: DoneWhat::Contract,
                    result,
                    ask,
                } => {
                    self.workshop.new.on_done(*ask, result);
                }
                // FEAT-0038 W5, W6: the new model's check, its copy and its issue.
                Event::ModelPlanned { result } => self.workshop.model.on_planned(result),
                Event::PictureFitted { result } => self.workshop.model.on_fitted(result),
                Event::Done {
                    what: DoneWhat::Series,
                    result,
                    ask,
                } => {
                    let taken = self.workshop.model.on_done(*ask, result)
                        || self
                            .workshop
                            .series
                            .as_mut()
                            .is_some_and(|form| form.on_done(*ask, result));
                    // W10: a series on one copy, from the Collection's card.
                    if !taken && let Some(form) = &mut self.collection.series {
                        form.on_done(*ask, result);
                    }
                }
                // FEAT-0038 W8: a series' plan, for its window.
                Event::SeriesPlanned {
                    target,
                    kind,
                    result,
                } => {
                    if let Some(form) = &mut self.workshop.series {
                        form.on_planned(target, kind, result);
                    }
                    if let Some(form) = &mut self.collection.series {
                        form.on_planned(target, kind, result);
                    }
                }
                Event::Done {
                    what: DoneWhat::FundAddress,
                    result,
                    ask,
                } => self.fund_address.on_done(*ask, result),
                Event::Art {
                    art,
                    side,
                    partial,
                    result,
                } => {
                    let cache = if art.starts_with("avatar:") {
                        &mut self.a.avatars
                    } else {
                        &mut self.collection.art
                    };
                    cache.on_answer(ctx, art, *side, *partial, result);
                }
                // The onboarding has these below; a new kind of answer has to be placed here.
                Event::NewPhrase(_)
                | Event::PhraseAccepted(_)
                | Event::Progress { .. }
                | Event::Done {
                    what: DoneWhat::Create
                        | DoneWhat::Lock
                        | DoneWhat::Rescan
                        | DoneWhat::Send
                        // The new snapshot shows what was read (FEAT-0023; its card is round 4's).
                        | DoneWhat::AppBudgets
                        | DoneWhat::ForgetApp,
                    ..
                } => {}
                // FEAT-0019: the tokens screen's dialogs.
                Event::TokenFound { query, result } => self.tokens.on_found(query, result),
                // FEAT-0038 item 2: the Workshop's reading, for its pages.
                Event::Workshop { ask, result } => self.workshop.on_read(ask, result),
                Event::Done {
                    what: DoneWhat::Token,
                    result,
                    ..
                } => self.tokens.on_tracked(result),
                Event::Done {
                    what: DoneWhat::SendToken,
                    result,
                    ask,
                } => self.tokens.on_sent(*ask, result),
                // FEAT-0019 T-2: «Claim» and «Buy».
                Event::Done {
                    what: DoneWhat::ClaimToken,
                    result,
                    ask,
                } => self.tokens.on_claimed(*ask, result),
                Event::Done {
                    what: DoneWhat::BuyToken,
                    result,
                    ask,
                } => self.tokens.on_bought(*ask, result),
                // FEAT-0019 T-3: an issuer action.
                Event::Done {
                    what: DoneWhat::IssuerAction,
                    result,
                    ask,
                } => self.tokens.on_issuer(*ask, result),
            }
            if let Some(o) = &mut self.onboarding {
                o.on_event(&event);
            }
        }
    }
}

/// Counts the visits of a place (a screen, a settings section): a new number each time the
/// place shown changes, the same while it stays. A scroll area under that number opens at the
/// top on every visit and keeps its place while the person stays (BUG-48).
pub(crate) struct Visits<T> {
    shown: Option<T>,
    n: u32,
}

impl<T> Default for Visits<T> {
    fn default() -> Self {
        Self { shown: None, n: 0 }
    }
}

impl<T: PartialEq + Copy> Visits<T> {
    /// The visit `now` is in: a new one when the last call showed another place.
    pub(crate) fn of(&mut self, now: T) -> u32 {
        if self.shown != Some(now) {
            self.shown = Some(now);
            self.n = self.n.wrapping_add(1);
        }
        self.n
    }

    /// The visit is over though the same place may be shown next: that will be a new one.
    pub(crate) fn forget(&mut self) {
        self.shown = None;
    }
}

/// The demo's notes are examples written in English: shown in the interface's language. A
/// person's own note is never translated (the real core's notes are not touched).
fn demo_notes_in_language(s: &mut Snapshot) {
    if !crate::is_demo(s) {
        return;
    }
    for act in s.wallet.iter_mut().flat_map(|w| w.activity.iter_mut()) {
        if let Some(note) = act.note.as_mut() {
            *note = crate::i18n::t_in(crate::i18n::current(), note).into_owned();
        }
    }
}

/// BUG-169 r1 Should 1: the return to `place` is given up (Send left another way than back, or
/// a lock): what was left open there for it closes — a contact's profile on Contacts, an
/// operation's card on History or Overview.
fn give_up_return(
    contacts: &mut screens::contacts::ContactsState,
    ctx: &egui::Context,
    place: Screen,
) {
    match place {
        Screen::Contacts => contacts.profile = None,
        Screen::Activity | Screen::Overview => screens::activity_card::close_card(ctx),
        _ => {}
    }
}

/// The open wallet's keys went since the last snapshot: locked, or deleted (a deletion goes from
/// open straight to no wallet, never through "locked").
fn keys_gone(before: Option<VaultState>, now: VaultState) -> bool {
    before == Some(VaultState::Unlocked) && now != VaultState::Unlocked
}

/// Whether "Switching…" still waits: "Add wallet" until the app has taken the core's answer
/// (`adding` gone), "Back to" until the core has stopped adding — and never past
/// [`WALLET_BUSY_FOR`].
fn wallet_still_busy(
    busy: WalletBusy,
    since: std::time::Instant,
    adding: bool,
    core_adding: bool,
) -> bool {
    since.elapsed() < WALLET_BUSY_FOR
        && match busy {
            WalletBusy::Adding => adding,
            WalletBusy::Back => core_adding,
        }
}

/// "Switching…" with a spinner at the top of whatever is on screen, from the click on "Add
/// wallet" or "Back to" until the core has answered (BUG-39 №15): its answer takes seconds.
fn wallet_busy_indicator(
    ui: &mut egui::Ui,
    p: &theme::Palette,
    busy: &mut Option<(std::time::Instant, WalletBusy)>,
    adding: bool,
    core_adding: bool,
) {
    let Some((since, what)) = *busy else {
        return;
    };
    if !wallet_still_busy(what, since, adding, core_adding) {
        *busy = None;
        return;
    }
    let width = ui.ctx().content_rect().width();
    egui::Area::new(egui::Id::new("wallet-busy"))
        .order(egui::Order::Foreground)
        .pivot(egui::Align2::CENTER_TOP)
        .fixed_pos(egui::pos2(width / 2.0, 64.0))
        .show(ui.ctx(), |ui| {
            Frame::new()
                .fill(p.surface)
                .stroke(Stroke::new(1.0, p.line))
                .corner_radius(egui::CornerRadius::same(18))
                .inner_margin(Margin::symmetric(14, 8))
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 8.0;
                        ui.add(egui::Spinner::new().size(14.0).color(p.muted));
                        ui.label(txt(tr!("Switching…"), 13.0, theme::Weight::Medium, p.text));
                    });
                });
        });
    // The spinner turns, and the answer is looked for, while nothing else moves.
    ui.ctx()
        .request_repaint_after(std::time::Duration::from_millis(100));
}

/// evolite starts again with the same arguments and this window closes; the new one waits
/// for this one to let go of the folder. After a resync, or for a new Core node.
fn start_again(ctx: &egui::Context) {
    // 2026-11-22: through relaunch, so a test (a resync done in the demo) never starts the test
    // binary again beside the person's windows.
    match crate::relaunch::start(std::env::args_os().skip(1).collect()) {
        Ok(_) => ctx.send_viewport_cmd(egui::ViewportCommand::Close),
        Err(e) => eprintln!("evolite did not start again: {e}"),
    }
}

impl App {
    /// BUG-351 (В3, the class of BUG-266 for the paid forms): when the sync ends, a payment the
    /// core refused «wait for the sync to finish» (`CoreError::NotSynced`) while it ran is no
    /// longer said as if it held — in Send, the top-up, a new identity, a name and the pool's
    /// moves. Nothing is sent again (they are payments): the form is as before the press, and
    /// pressing again sends. A refusal that comes once the sync is done stays.
    fn forget_not_synced(&mut self) {
        use evolite_api::CoreError;
        let done = self
            .snapshot
            .as_ref()
            .is_some_and(|s| s.sync.stage == evolite_api::SyncStage::Done);
        let ended = done && !self.sync_was_done;
        self.sync_was_done = done;
        if !ended {
            return;
        }
        // Every flow's own answer (the windows that show it from their flow).
        crate::components::spend_flow::note_sync_ended();
        let not_synced = |r: &Result<(), CoreError>| matches!(r, Err(CoreError::NotSynced));
        if matches!(self.send.result, Some(Err(CoreError::NotSynced))) {
            self.send.result = None;
        }
        if self
            .identity
            .top_up_result
            .as_ref()
            .is_some_and(|(_, r)| not_synced(r))
        {
            self.identity.top_up_result = None;
        }
        if let Some(form) = self.identity.adding_name.as_mut()
            && form.result.as_ref().is_some_and(not_synced)
        {
            form.result = None;
        }
        if self.create_identity.result.as_ref().is_some_and(not_synced) {
            self.create_identity.result = None;
        }
        if self
            .pool
            .result
            .as_ref()
            .is_some_and(|(_, r)| not_synced(r))
        {
            self.pool.result = None;
        }
        // The windows that keep the answer out of their flow (r1 Should): a contact request.
        if self.contacts.result.as_ref().is_some_and(not_synced) {
            self.contacts.result = None;
        }
    }
}

impl eframe::App for App {
    /// egui keeps its zoom in the memory eframe saves: a `--zoom` run (dev-tools) would leave the
    /// next ordinary run zoomed (screenshot-zoom r1). Its memory is not saved.
    fn persist_egui_memory(&self) -> bool {
        #[cfg(feature = "dev-tools")]
        if self.dev.zoomed {
            return false;
        }
        true
    }

    /// `--screenshot` (dev-tools): the picture does not depend on where the mouse happens to be
    /// — a window larger than the screen lies under it, and a hover or a tooltip on whatever it
    /// points at would be in the shot. The pointer is gone for the whole run.
    fn raw_input_hook(&mut self, _ctx: &egui::Context, raw: &mut egui::RawInput) {
        #[cfg(feature = "dev-tools")]
        if self.dev.shooting() {
            raw.events.retain(|e| {
                !matches!(
                    e,
                    egui::Event::PointerMoved(_)
                        | egui::Event::MouseMoved(_)
                        | egui::Event::PointerButton { .. }
                        | egui::Event::MouseWheel { .. }
                )
            });
            raw.events.push(egui::Event::PointerGone);
        }
        #[cfg(not(feature = "dev-tools"))]
        let _ = raw;
    }

    /// The phrase does not outlive the app on the clipboard.
    fn on_exit(&mut self) {
        if let Some(ctx) = &self.egui_ctx {
            crate::clipboard::wipe_now(ctx);
        }
        self.save_prefs();
    }

    #[allow(
        clippy::cognitive_complexity,
        clippy::too_many_lines,
        reason = "kept as one piece when the rule came in (TECH-quality-stage1); split it when it next changes"
    )]
    fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
        // TECH-mainnet-lock r1: what is known of mainnet here, for every way into it.
        crate::network_choice::set_mainnet_known(self.mainnet_known());
        let frame_started = std::time::Instant::now();
        self.forget_not_synced();
        self.egui_ctx.get_or_insert_with(|| ui.ctx().clone());
        crate::clipboard::set_wipe_copies(self.settings.is_on("clipboard"));
        crate::clipboard::tick(ui.ctx());
        // A language chosen in Settings takes its fonts with it; the open language picker
        // needs the fonts of every language's name.
        theme::fonts_applied();
        let fonts = (crate::i18n::current(), theme::take_name_fonts());
        if fonts != self.fonts {
            theme::install_fonts(ui.ctx(), fonts.0, fonts.1);
            self.fonts = fonts;
            ui.ctx().request_repaint();
        }
        // The eye beside an amount (FEAT-0007) switches Settings' «Hide amounts»; what the last
        // frame changed in Settings goes to disk now.
        if crate::components::take_amounts_flip(ui.ctx()) {
            self.settings.flip_hide_amounts();
        }
        self.save_prefs();
        self.backup_step();
        self.take_events(ui.ctx());
        // FEAT-0057 П8 R-8.2: Ctrl+L (⌘L) locks from anywhere, a text field too — taken before
        // any widget of the frame sees it; with no open wallet it does nothing.
        // A8.4: not on the welcome, the unlock or the onboarding — only beside the menu.
        let wallet_screen = !matches!(
            self.screen,
            Screen::Welcome | Screen::Unlock | Screen::Onboarding(_)
        );
        if wallet_screen
            && self
                .snapshot
                .as_ref()
                .is_some_and(screens::sidebar::lockable)
            && ui.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::L))
        {
            self.core.send(Command::Lock);
        }
        // BUG-204: «Report a problem» from a banner of a file set aside, its subject filled in.
        if let Some(subject) = ui
            .ctx()
            .data_mut(|d| d.remove_temp::<String>(screens::set_aside::report_id()))
        {
            self.settings.section = screens::settings::Section::About;
            self.settings.report = Some(screens::settings::report::ReportForm {
                summary: crate::i18n::t(&subject).into_owned(),
                ..Default::default()
            });
            self.screen = Screen::Settings;
        }
        // FEAT-0050 R-5: «Change the mode» from a line of money in what Simple hides.
        if ui
            .ctx()
            .data_mut(|d| d.remove_temp::<bool>(screens::settings::open_mode_id()))
            .is_some()
        {
            self.settings.section = screens::settings::Section::Advanced;
            self.screen = Screen::Settings;
        }
        // FEAT-0021 AC-T22, entry 4: a click on a vote's result brings the window forward (from
        // this process) and opens the claim's contest card.
        if let Some((identity, label)) = self.notifier.take_click() {
            ui.ctx().send_viewport_cmd(egui::ViewportCommand::Focus);
            self.open_contest(&identity, &label);
        }
        // Settings → Collection: whether NFT pictures move, and whether a stranger's picture waits
        // for "Show". The system's choice is read again every few seconds.
        let now = std::time::Instant::now();
        if self
            .system_motion
            .is_none_or(|(at, _)| now.duration_since(at).as_secs() >= 3)
        {
            self.system_motion = Some((now, crate::motion::system_animations()));
        }
        let system_on = self.system_motion.is_none_or(|(_, on)| on);
        // The rail's sync mark moves only when the system lets it (BUG-75).
        crate::motion::set_system_on(ui.ctx(), system_on);
        self.collection.art.still = !self.settings.nft_animations(system_on);
        self.a.avatars.still = self.collection.art.still;
        self.collection.ask_unknown = self.settings.ask_unknown_issuers();
        // Pictures off screen for a minute (another screen, scrolled far away) give back their
        // memory.
        let time = ui.input(|i| i.time);
        self.collection.art.forget_unseen(time, 60.0);
        self.a.avatars.forget_unseen(time, 60.0);
        self.touch(ui.ctx());
        let p = self.a.p;
        let mut go = None;
        let mut commands: Vec<Command> = Vec::new();

        // FEAT-0037: a switch of network under way, the switch on the sign-in screens, the
        // Settings question and the «open in another window» answer.
        if let Some((vault, network, wallets, open, elsewhere, adding_wallet)) =
            self.snapshot.as_ref().map(|s| {
                (
                    s.vault,
                    s.network,
                    s.wallets.len(),
                    s.wallets.iter().find(|w| w.open).map(|w| w.name.clone()),
                    s.elsewhere,
                    s.adding_wallet,
                )
            })
        {
            let ctx = ui.ctx().clone();
            self.tick_switch(&ctx, vault);
            // §8d-2 (the class sweep): not while a wallet is being added — the core says so
            // after `adding` is taken — where Figma 31's bar has the network's chip in its
            // place; the two were drawn on each other.
            if matches!(self.screen, Screen::Unlock | Screen::Welcome)
                && self.adding.is_none()
                && !adding_wallet
                && self.net_switch.is_none()
                && !elsewhere
            {
                self.sign_in_switch(&ctx, network, wallets);
            }
            self.switch_dialog(ui, open.as_deref());
            self.held_dialog(ui, network);
            self.failed_dialog(ui, network);
            self.switching_screen(&ctx);
        }
        let Some(snapshot) = &self.snapshot else {
            egui::CentralPanel::default()
                .frame(Frame::new().fill(p.bg))
                .show(ui, |ui| {
                    ui.centered_and_justified(|ui| {
                        ui.label(txt(
                            tr!("Connecting to the wallet core…"),
                            14.0,
                            theme::Weight::Regular,
                            p.muted,
                        ))
                    });
                });
            return;
        };
        // FEAT-0004 FR-7: the threshold and the fees every spend's flow judges by this frame.
        crate::components::set_large_rule(snapshot);
        // FEAT-0004 B: the open wallet's pause for every spend's password field this frame.
        crate::components::set_pause(
            ui.ctx(),
            crate::components::open_wallet_pause(
                snapshot,
                &mut self.spend_pause,
                chrono::Local::now().timestamp(),
            ),
        );
        // Mainnet: a band over every screen, so real money is never taken for test coins (N3).
        if snapshot.network == evolite_api::Network::Mainnet {
            network::mainnet_band(ui, &mut self.a);
        }
        // The wallet's database refused a folder (BUG-94): sync cannot start until the person
        // changes it, and only the whole sentence says how.
        if let Some(what_to_do) = &snapshot.sync.folder_refused {
            Panel::top("folder-refused")
                .resizable(false)
                .show_separator_line(false)
                .frame(
                    Frame::new()
                        .fill(p.danger)
                        .inner_margin(Margin::symmetric(16, 8)),
                )
                .show(ui, |ui| {
                    ui.add(crate::components::para(
                        what_to_do,
                        13.0,
                        theme::Weight::SemiBold,
                        if p.dark { p.bg } else { egui::Color32::WHITE },
                    ));
                });
        }
        // The data folder is another window's: nothing here but why.
        #[cfg(feature = "dev-tools")]
        let elsewhere = snapshot.elsewhere || self.dev.show_elsewhere;
        #[cfg(not(feature = "dev-tools"))]
        let elsewhere = snapshot.elsewhere;
        if elsewhere {
            // Started by a switch: that network is open in another window (FEAT-0037 AC-A6).
            let here = snapshot.network;
            let switched = self.networks.switched.then(|| (here, network::other(here)));
            let back = egui::CentralPanel::default()
                .frame(Frame::new().fill(p.bg))
                .show(ui, |ui| screens::elsewhere(ui, &mut self.a, switched))
                .inner;
            if back {
                let ctx = ui.ctx().clone();
                self.switch_network(&ctx, network::other(here), false);
            }
            #[cfg(feature = "dev-tools")]
            self.take_screenshot(&ui.ctx().clone());
            return;
        }
        // `--open`: back to the screen asked for, however late the vault opened.
        #[cfg(feature = "dev-tools")]
        let after_unlock = self.dev.shot_screen.unwrap_or(Screen::Overview);
        #[cfg(not(feature = "dev-tools"))]
        let after_unlock = Screen::Overview;
        // Where the vault sends us: no wallet → welcome, closed keys → unlock. Screens with the
        // sidebar need the wallet, so locking from anywhere lands on Unlock.
        self.screen = match (snapshot.vault, self.screen) {
            (VaultState::Locked, Screen::Welcome) => Screen::Unlock,
            (VaultState::Unlocked, Screen::Unlock) => after_unlock,
            (_, Screen::Welcome | Screen::Unlock | Screen::Onboarding(_)) => self.screen,
            // The script check opens from the welcome screen, before any wallet exists.
            #[cfg(feature = "dev-tools")]
            (_, Screen::Probe) => self.screen,
            _ if snapshot.wallet.is_some() => self.screen,
            (VaultState::Locked, _) => Screen::Unlock,
            _ => Screen::Welcome,
        };
        if self.screen == Screen::Unlock && snapshot.vault != VaultState::Locked {
            self.screen = Screen::Welcome;
        }
        #[cfg(feature = "dev-tools")]
        if self.dev.preset_forgot {
            self.screen = Screen::Unlock;
        }
        // the core has made room for the wallet being added: its onboarding opens.
        if snapshot.adding_wallet
            && snapshot.vault == VaultState::NoWallet
            && let Some(flow) = self.adding.take()
        {
            self.onboarding = None;
            self.screen = flow.map_or(Screen::Welcome, Screen::Onboarding);
        }
        // "Forgot the password?" for a wallet that was not open: it is open now, at its unlock
        // screen, and the deletion asks no password.
        if let Some(id) = &self.forgot_other
            && snapshot.vault == VaultState::Locked
            && snapshot.wallets.iter().any(|w| w.open && &w.id == id)
        {
            self.unlock.forgot = Some(screens::delete_wallet::DeleteForm::forgot());
            self.forgot_other = None;
        }
        // A lock (by the button, the timer or the core) takes what was typed or shown with it.
        if keys_gone(self.vault, snapshot.vault) {
            // A QR picture still being read is dropped when it ends (FEAT-0006).
            crate::qr_scan::on_lock();
            // FEAT-0044 R-10: the message window closes, its texts go.
            screens::message::close(ui.ctx());
            // BUG-169 R-3: after a lock there is no place to go back to; what was left open for
            // it closes (r1 Should 1).
            if let Some(given_up) = self.back.take() {
                give_up_return(&mut self.contacts, ui.ctx(), given_up.screen);
            }
            self.settings.forget_secrets();
            // BUG-366: «Open "…"» closes and its password goes with it (`Zeroizing`): it stayed
            // typed over the unlock screen, ready to open another wallet.
            self.switching = None;
            // SEC-2 B5: a secret copied leaves the clipboard with the keys.
            crate::clipboard::wipe_secret_now(ui.ctx());
            // And a private key shown or asked for (FEAT-0020 AC-T13).
            // FEAT-0009 R-5: the filters and the search go with the lock.
            self.history = Default::default();
            // And a note half edited in an operation's card (FEAT-0003).
            screens::activity::forget_note(ui.ctx());
            // And what was typed for a spend (BUG-42).
            forget_screens!(self, crate::screen_state::Why::Lock);
            // The lock ends the visit: the screen after it opens at the top (BUG-102).
            self.visits.forget();
        }
        // A deleted wallet: the new core over the folder knows none of the settings.
        let deleted = snapshot.vault == VaultState::NoWallet
            && self.vault.is_some_and(|v| v != VaultState::NoWallet);
        if deleted {
            for command in self.settings.core_commands() {
                self.core.send(command);
            }
            self.core_told = Some(self.core_settings());
        } else if self.core_told != Some(self.core_settings()) {
            let (fresh, currency, strangers, updates) = self.core_settings();
            self.core.send(Command::ReceiveAddress { fresh });
            self.core.send(Command::FiatRate {
                currency: currency.map(str::to_owned),
            });
            // Off acts at once: nothing more is downloaded (AC-A10).
            self.core.send(Command::StrangerPictures { on: strangers });
            // Р1: off, the check stops and what it learnt is forgotten at once.
            self.core.send(Command::CheckUpdate { on: updates });
            self.core_told = Some((fresh, currency, strangers, updates));
        }
        // FEAT-0040…0046: the core has the app's switch while the wallet is open; the lock turns
        // it off there and it stays off until the unlock (BUG-252), then it is said again — so
        // after a new core too.
        if let Some(on) = advanced_to_tell(
            snapshot.advanced_allowed,
            snapshot.advanced_features,
            self.settings.is_on("advanced"),
            &mut self.advanced_asked,
        ) {
            self.core.send(Command::AdvancedFeatures { on });
        }
        crate::format::set_display(self.settings.display(snapshot.fiat.as_ref()));
        // FEAT-0051 R-1: the statuses' words follow the mode, every frame.
        crate::text::set_advanced(self.settings.is_on("advanced"));
        if let Some((now, ask)) = self.rate_to_ask(snapshot) {
            self.rate_asked = Some(now);
            self.core.send(ask);
        }
        if std::mem::take(&mut self.settings.restart) && !crate::is_demo(snapshot) {
            start_again(ui.ctx());
        }
        self.vault = Some(snapshot.vault);
        self.identity_keys
            .hide_unless_on(self.screen == Screen::IdentityKeys);
        // BUG-326 r1: the forms of the identity they were opened for only.
        self.identity.keep_forms_of(
            snapshot
                .wallet
                .as_ref()
                .and_then(|w| w.identity.as_ref())
                .map(|i| i.id.as_str()),
        );
        self.identity
            .read_again_unless_on(self.screen == Screen::Identity);
        self.settings.hide_phrase_unless_shown(
            self.screen == Screen::Settings && self.settings.phrase_dialog,
        );
        self.settings
            .close_check_unless_shown(self.screen == Screen::Settings);
        // The identity chosen last time: asked for again once the search has found it, then
        // whatever is shown is the choice to keep.
        if let Some(w) = &snapshot.wallet {
            let shown = w.identity.as_ref().map(|i| i.id.clone());
            if self.identity_restored {
                if w.identities.len() > 1 && shown.is_some() {
                    self.chosen_identity = shown;
                }
            } else if let Some(id) = &self.chosen_identity {
                if w.identities.iter().any(|c| &c.id == id) {
                    if shown.as_ref() != Some(id) {
                        commands.push(Command::ChooseIdentity { id: id.clone() });
                    }
                    self.identity_restored = true;
                } else if w.identity_search == evolite_api::IdentitySearch::Done {
                    // Not among this wallet's identities (another wallet, or gone).
                    self.identity_restored = true;
                }
            } else {
                self.identity_restored = true;
            }
        }
        // BUG-169: where a returning screen goes back to, as its «‹ {place}» names it.
        let here = back::here(snapshot);
        // BUG-248: no plate of an operation with locked DASH before the sync has read Core and
        // Platform; every screen draws from this one snapshot.
        // All four kinds of DASH locked on Core for an operation (review r1 Should).
        let unfinished_lock = snapshot.wallet.as_ref().is_some_and(|w| {
            w.unfinished_identity.is_some()
                || w.unfinished_top_up.is_some()
                || w.unfinished_address_top_up.is_some()
                || w.pool.unfinished_shield.is_some()
        });
        let known = crate::text::without_unknown_locks(snapshot);
        let snapshot = known.as_ref().unwrap_or(snapshot);
        let mut cx = Ctx::new(snapshot, &mut commands, &mut go);
        // The deletion's warning stays during the sync (the coordinator, BUG-248).
        cx.unfinished_lock = unfinished_lock;
        cx.back = back::back_to(self.back.as_ref(), &here, snapshot.network, self.screen);
        cx.show_advanced(self.settings.is_on("advanced"));
        // FEAT-0050 A10: with a wallet the mode is known — after deleting the last one, or
        // adding another, the first run's question is never asked.
        if !snapshot.wallets.is_empty() && !self.first_run_preset() {
            self.settings.mode_known();
        }
        // FEAT-0038 W0, AC-A1: off, the Workshop is nowhere — its open page goes to the Overview
        // (what it made and a series going on are not touched).
        // FEAT-0050: only in Advanced — in Simple it counts as off, its own switch kept.
        let workshop = self.settings.is_on("workshop") && self.settings.is_on("advanced");
        cx.show_workshop(workshop);
        if !workshop && self.screen == Screen::Workshop {
            cx.go(Screen::Overview);
        }
        // FEAT-0050 A2: an identity's keys are Advanced only — Simple goes back to the identity;
        // but «Enable DashPay» and «Add the missing keys» from Contacts and Identity (in both
        // modes) add their keys there (`KeyChange::in_simple`; review r1, question 3).
        let in_simple = self
            .identity_keys
            .change
            .as_ref()
            .is_some_and(|c| c.in_simple());
        if !cx.advanced() && self.screen == Screen::IdentityKeys && !in_simple {
            cx.go(Screen::Identity);
        }
        cx.set_fee(self.settings.fee);
        cx.set_keys_not_now(self.settings.keys_not_now.clone());
        // By the window's width, once a frame (responsive spec R2).
        cx.bp = crate::theme::Breakpoint::of(ui.ctx().content_rect().width());
        // A countdown preset (FEAT-0002) shows the time it names.
        #[cfg(feature = "dev-tools")]
        if let Some(now) = self.dev.frozen_now {
            cx.now = now;
        }

        if self.screen == Screen::Unlock {
            egui::CentralPanel::default()
                .frame(Frame::new().fill(p.bg))
                .show(ui, |ui| {
                    screens::unlock::unlock(
                        ui,
                        &mut self.a,
                        &mut cx,
                        &mut self.unlock,
                        &mut self.settings,
                    );
                });
        } else if matches!(self.screen, Screen::Welcome) {
            let first_run = self.first_run_preset();
            egui::CentralPanel::default()
                .frame(Frame::new().fill(p.bg))
                .show(ui, |ui| {
                    screens::welcome(
                        ui,
                        &mut self.a,
                        &mut cx,
                        &mut self.settings,
                        self.networks.other_wallets,
                        first_run,
                    );
                });
        } else if self.probe_open() {
            // `--screen probe` (dev-tools): no sidebar, there may be no wallet.
            #[cfg(feature = "dev-tools")]
            egui::CentralPanel::default()
                .frame(Frame::new().fill(p.bg).inner_margin(Margin::same(40)))
                .show(ui, |ui| {
                    screens::probe(ui, &mut self.a, &mut cx);
                });
        } else if let Screen::Onboarding(flow) = self.screen {
            let state = match &mut self.onboarding {
                Some(o) if o.flow == flow => o,
                slot => slot.insert(Onboarding::new(flow)),
            };
            egui::CentralPanel::default()
                .frame(Frame::new().fill(p.bg))
                .show(ui, |ui| {
                    match screens::onboarding::onboarding(ui, &mut self.a, &mut cx, state) {
                        Outcome::Stay => {}
                        Outcome::Welcome => {
                            self.settings.nodes = None;
                            cx.go(Screen::Welcome);
                        }
                        Outcome::Wallet => {
                            self.settings.nodes = None;
                            cx.go(Screen::Overview);
                        }
                        // The nodes over the sync, as Settings → Network shows them; the sync
                        // stays where it is.
                        Outcome::Nodes => {
                            self.settings.nodes = Some(screens::settings::NodesTab::Core);
                        }
                    }
                    if let Some(tab) = &mut self.settings.nodes
                        && screens::settings::nodes_dialog(ui, &mut self.a, &cx, tab)
                    {
                        self.settings.nodes = None;
                    }
                    if let Some(i) = state.take_lock_choice() {
                        self.settings.lock_after = i;
                        cx.send(Command::AutoLock {
                            after_secs: self.settings.auto_lock_secs(),
                        });
                    }
                });
        } else {
            // The rail below 1280, margins 24 or 40, the content no wider than 1200 (R2).
            let bp = cx.bp;
            let rail = bp.rail();
            let side = if rail { 12 } else { 16 };
            let (across, down) = bp.margins();
            // The first Tab goes to the screen, the menu after it (BUG-74 №4).
            let first_tab = crate::focus::hold_first_tab(ui.ctx());
            // Right to left (Arabic) `rtl` mirrors the frame: the menu stands on the right.
            Panel::left("sidebar")
                .exact_size(bp.menu_width())
                .resizable(false)
                .show_separator_line(false)
                .frame(
                    Frame::new()
                        .fill(p.surface)
                        .stroke(Stroke::new(1.0, p.line))
                        .inner_margin(Margin {
                            left: side,
                            right: side,
                            top: 0,
                            bottom: 0,
                        }),
                )
                .show(ui, |ui| {
                    screens::sidebar(
                        ui,
                        &mut self.a,
                        &mut cx,
                        self.screen,
                        rail,
                        &mut self.wallet_menu,
                    );
                });
            egui::CentralPanel::default()
                .frame(Frame::new().fill(p.bg).inner_margin(Margin {
                    left: across,
                    right: across,
                    top: down,
                    bottom: down,
                }))
                .show(ui, |ui| {
                    let content = crate::theme::content_rect(ui.max_rect());
                    crate::components::wheel_over_margins(
                        ui,
                        ui.max_rect()
                            .expand2(egui::vec2(f32::from(across), f32::from(down))),
                        content,
                    );
                    ui.scope_builder(egui::UiBuilder::new().max_rect(content), |ui| {
                        crate::focus::give_first_tab(ui.ctx(), first_tab);
                        // Left a screen: what it forgets on leaving (BUG-39 №10).
                        if self.drawn != self.screen {
                            if self.drawn == Screen::Receive {
                                self.receive.leave();
                            }
                            self.drawn = self.screen;
                        }
                        // `--screen remind` (dev-tools): the reminder whatever the dates say.
                        #[cfg(feature = "dev-tools")]
                        let remind = self.dev.remind_preset;
                        #[cfg(not(feature = "dev-tools"))]
                        let remind = false;
                        let a = &mut self.a;
                        // Each visit of a screen gets ids of its own: it opens at the top, not
                        // where the last screen was scrolled to (all share one scroll area id
                        // otherwise), and keeps its place while it stays (BUG-48).
                        let visit = self.visits.of(self.screen);
                        ui.push_id(("screen", visit), |ui| match self.screen {
                            Screen::Overview => {
                                let out = egui::ScrollArea::vertical().auto_shrink(false).show(
                                    ui,
                                    |ui| {
                                        screens::settings::check_reminder(
                                            ui,
                                            a,
                                            &mut cx,
                                            &mut self.settings,
                                            remind,
                                        );
                                        // FEAT-0045 UC-5: the automatic copy not written;
                                        // TECH-bug-prevention (а2): its setting not read.
                                        if let Some((line, to_setting)) =
                                            screens::settings::auto_backup_notice(cx.wallet())
                                        {
                                            // BUG-316: the link inside the notice, one
                                            // warning with its action, not two.
                                            let open = if to_setting {
                                                crate::components::notice_with_action(
                                                    ui,
                                                    a,
                                                    "warning",
                                                    a.p.danger,
                                                    &line,
                                                    tr!("Open the backup settings ›"),
                                                )
                                            } else {
                                                crate::components::notice(
                                                    ui, a, "warning", a.p.danger, &line,
                                                );
                                                false
                                            };
                                            if open {
                                                self.settings.section =
                                                    screens::settings::Section::Backup;
                                                cx.go(Screen::Settings);
                                            }
                                            ui.add_space(6.0);
                                        }
                                        screens::overview(
                                            ui,
                                            a,
                                            &mut cx,
                                            &mut self.fund_address,
                                            &mut self.settings.empty_hint_closed,
                                        )
                                    },
                                );
                                crate::diagnostics::screen_offset(out.state.offset.y);
                            }
                            Screen::Activity => {
                                screens::activity(ui, a, &mut cx, &mut self.history)
                            }
                            Screen::Send => screens::send::send(ui, a, &mut cx, &mut self.send),
                            Screen::Receive => {
                                screens::receive::receive(ui, a, &mut cx, &mut self.receive)
                            }
                            Screen::Identity => {
                                self.identity.creating = self.create_identity.waiting();
                                screens::identity::identity(ui, a, &mut cx, &mut self.identity)
                            }
                            Screen::Shielded => {
                                screens::shielded::shielded(ui, a, &mut cx, &mut self.pool)
                            }
                            Screen::Contacts => {
                                screens::contacts::contacts(ui, a, &mut cx, &mut self.contacts)
                            }
                            Screen::Apps => screens::apps::apps(ui, a, &mut cx, &mut self.requests),
                            Screen::Collection => screens::collection::collection(
                                ui,
                                a,
                                &mut cx,
                                &mut self.collection,
                            ),
                            // BUG-277 (the class): a page taller than the window scrolls.
                            Screen::Tokens => scrolled(ui, |ui| {
                                screens::tokens::tokens(ui, a, &mut cx, &mut self.tokens)
                            }),
                            Screen::Workshop => screens::workshop::workshop(
                                ui,
                                a,
                                &mut cx,
                                &mut self.workshop,
                                &mut self.collection.art,
                            ),
                            Screen::TokenPage => scrolled(ui, |ui| {
                                screens::tokens::manage::page_screen(
                                    ui,
                                    a,
                                    &mut cx,
                                    &mut self.tokens,
                                )
                            }),
                            Screen::Settings => screens::settings::settings(
                                ui,
                                a,
                                &mut cx,
                                &mut self.settings,
                                &mut self.collection.trusted,
                            ),
                            Screen::CreateIdentity => screens::create_identity::create_identity(
                                ui,
                                a,
                                &mut cx,
                                &mut self.create_identity,
                                &mut self.pool,
                            ),
                            Screen::IdentityKeys => scrolled(ui, |ui| {
                                screens::identity::identity_keys(
                                    ui,
                                    a,
                                    &mut cx,
                                    &mut self.identity_keys,
                                )
                            }),
                            // Drawn above, without the sidebar.
                            Screen::Welcome | Screen::Unlock | Screen::Onboarding(_) => {}
                            #[cfg(feature = "dev-tools")]
                            Screen::Probe => {}
                        });
                    });
                });
        }
        // "Open "…"" over whatever is on screen (Figma 29) — never over the unlock screen (BUG-366).
        if self.vault != Some(VaultState::Locked)
            && let Some(form) = &mut self.switching
            && screens::switch_wallet::switch_dialog(ui, &mut self.a, &mut cx, form)
        {
            self.switching = None;
        }
        // FEAT-0015 stage 2 (frame 14): «Check and top up» on Send opens the funding's review
        // (22b) over the screen; signed, the Overview shows its steps (23). On the Overview the
        // dialog is the Overview's own.
        // Drawn from the next frame: in this one the click that asked for it would close it as a
        // click outside.
        // FEAT-0040: a fee chosen on Send is the wallet's from now on (R-12; saved with it).
        if let Some(fee) = cx.take_fee_chosen() {
            self.settings.fee = fee;
        }
        if let Some((id, missing)) = cx.take_keys_not_now() {
            crate::prefs::join_not_now(&mut self.settings.keys_not_now, &[(id, missing)].into());
        }
        let asked_now = cx.take_fund().map(|amount| {
            self.fund_address.form = Some(screens::fund_address::FundForm {
                amount: crate::format::input_text(amount),
                suggested: None,
                review: true,
            });
        });
        if asked_now.is_none()
            && self.screen != Screen::Overview
            && self.fund_address.form.is_some()
            && let Some(wallet) = cx.snap.wallet.clone()
        {
            let mut asked = Vec::new();
            screens::fund_address::fund_dialog(
                ui,
                &mut self.a,
                &mut self.fund_address,
                &wallet,
                &cx.snap.sync,
                cx.now,
                &mut asked,
            );
            if !asked.is_empty() {
                cx.go(Screen::Overview);
            }
            for command in asked {
                cx.send(command);
            }
        }
        // BUG-169: «Cancel» and the link ask for it; Esc without a dialog and the mouse's
        // «back» do the same on a returning screen (R-6).
        let going_back = cx.take_go_back()
            || (back::returning(self.screen) && back::esc_or_mouse_back(ui.ctx()));
        let back_to = cx.back;
        let pay = cx.take_pay();
        if let Some((identity, label)) = cx.take_contest() {
            // As [`Self::open_contest`], with the frame's snapshot borrowed.
            let shown = snapshot
                .wallet
                .as_ref()
                .and_then(|w| w.identity.as_ref())
                .map(|i| i.id.as_str());
            if shown != Some(identity.as_str()) {
                self.core.send(Command::ChooseIdentity {
                    id: identity.clone(),
                });
            }
            self.identity.open_contest(&identity, &label);
        }
        // FEAT-0057 П1 (А-1): the identity list is open — every identity's credits (the core
        // reads them at most once a minute).
        if ui
            .ctx()
            .data_mut(|d| d.remove_temp::<bool>(crate::components::read_all_asked_id()))
            .is_some()
        {
            cx.send(evolite_api::Command::ReadAllCredits);
        }
        // FEAT-0057 П3: «Top up» from the line «Credits: now › after» in any window that writes.
        if ui
            .ctx()
            .data_mut(|d| d.remove_temp::<bool>(crate::components::top_up_asked_id()))
            .is_some()
        {
            cx.top_up();
        }
        if cx.take_top_up() {
            self.identity.open_top_up();
            // BUG-326 r1: «Top up» of the identity chosen with it (the creation's card).
            if let Some(id) = cx.choosing() {
                self.identity.open_for(id);
            }
        }
        if cx.take_add_name() {
            self.identity.open_add_name();
        }
        if cx.take_add_missing_keys()
            && let Some(id) = snapshot.wallet.as_ref().and_then(|w| w.identity.as_ref())
        {
            self.identity_keys.open_add_missing(&id.keys);
        }
        if let Some(query) = cx.take_history_query() {
            self.history.query = query;
        }
        let wallet_request = cx.take_wallets();
        // "‹ Back to "…"" while a wallet is being added (Figma 31): back to the one it
        // started from. Only over Welcome: the onboarding has its own top bar, whose "‹ Back"
        // goes a step back (to Welcome from the first step), and the two were drawn on each
        // other (BUG-43).
        if snapshot.adding_wallet && matches!(self.screen, Screen::Welcome) {
            let label = match &self.adding_back {
                Some(name) => format!(tr!("Back to “{name}”"), name = crate::i18n::own(name)),
                None => tr!("Go back").to_owned(),
            };
            // Clicked once: "Switching…" stands in its place until the core is back.
            let going_back = matches!(self.wallet_busy, Some((_, WalletBusy::Back)));
            egui::Area::new(egui::Id::new("cancel-adding"))
                .order(egui::Order::Foreground)
                .fixed_pos(egui::pos2(32.0, 22.0))
                .show(ui.ctx(), |ui| {
                    if !going_back
                        && crate::components::text_action(ui, &mut self.a, "chevron-left", &label)
                            .clicked()
                    {
                        commands.push(Command::CancelAddWallet);
                        self.onboarding = None;
                        go = Some(Screen::Welcome);
                        self.wallet_busy = Some((std::time::Instant::now(), WalletBusy::Back));
                    }
                });
            // The rest of Figma 31's top bar: the logo in the middle, the network on the right.
            let width = ui.ctx().content_rect().width();
            let p = self.a.p;
            egui::Area::new(egui::Id::new("adding-logo"))
                .order(egui::Order::Foreground)
                .fixed_pos(egui::pos2(width / 2.0 - 53.0, 18.0))
                .show(ui.ctx(), |ui| {
                    ui.add(self.a.icons.logo(icons::Logo::Horizontal, &p, 28.0));
                });
            egui::Area::new(egui::Id::new("adding-network"))
                .order(egui::Order::Foreground)
                .anchor(egui::Align2::RIGHT_TOP, egui::vec2(-32.0, 22.0))
                .show(ui.ctx(), |ui| {
                    crate::components::network_chip(ui, &mut self.a, snapshot.network);
                });
        }
        wallet_busy_indicator(
            ui,
            &p,
            &mut self.wallet_busy,
            self.adding.is_some(),
            snapshot.adding_wallet,
        );

        for command in commands {
            // `--screen names-offline`: a network that never answers the suggestions.
            #[cfg(feature = "dev-tools")]
            if self.dev.names_offline && matches!(command, Command::SuggestNames { .. }) {
                continue;
            }
            self.core.send(command);
        }
        match wallet_request {
            Some(crate::context::WalletRequest::Add(flow)) => {
                self.core.send(Command::AddWallet);
                self.adding = Some(flow);
                self.wallet_busy = Some((std::time::Instant::now(), WalletBusy::Adding));
                self.adding_back = snapshot
                    .wallets
                    .iter()
                    .find(|w| w.open)
                    .map(|w| w.name.clone());
            }
            Some(crate::context::WalletRequest::Manage) => {
                self.settings.section = Section::Wallets;
                go = Some(Screen::Settings);
            }
            Some(crate::context::WalletRequest::ForgotOther(id)) => {
                self.core.send(Command::SwitchWallet {
                    id: id.clone(),
                    password: None,
                });
                self.forgot_other = Some(id);
            }
            Some(crate::context::WalletRequest::Open(id)) => {
                self.switching = Some(screens::switch_wallet::SwitchForm::new(id));
            }
            None => {}
        }
        // "Send" on a contact: the Send screen, from Core, to that name.
        if let Some(to) = self.contacts.pay.take() {
            self.send.replace(screens::send::SendForm {
                recipient: to,
                ..screens::send::SendForm::empty()
            });
            go = Some(Screen::Send);
        }
        // "Withdraw to Core", "Transfer", "Send again": the Send screen from that source,
        // to that recipient (and that amount).
        if let Some(pay) = pay {
            if pay.rows.len() > 1 {
                self.send
                    .replace(screens::send::SendForm::paying_many(pay.rows));
            } else {
                self.send
                    .replace(screens::send::SendForm::paying(pay.source, pay.to));
                if let Some(amount) = pay.amount {
                    self.send.amount = crate::format::input_text(amount);
                }
            }
        }
        if going_back && go.is_none() {
            // Going back is giving the payment up: the form is cleared, as «Cancel» clears it
            // (R-5), whichever way it was asked.
            if self.screen == Screen::Send {
                self.send.replace(screens::send::SendForm::empty());
            }
            go = Some(back_to);
        }
        if let Some(screen) = go {
            // BUG-169: entering a returning screen remembers where from (one step, R-4).
            let before = self.back.take();
            self.back = back::back_after(self.screen, screen, before.clone(), here.clone());
            // r1 Should 1: Send left another way than back — what was left open for the return
            // (a contact's profile, an operation's card) closes; coming back anew finds the list.
            if let Some(given_up) = before
                && self.back.is_none()
                && !going_back
            {
                give_up_return(&mut self.contacts, ui.ctx(), given_up.screen);
            }
            if !matches!(screen, Screen::Onboarding(_)) {
                // Leaving the onboarding forgets what was typed there.
                self.onboarding = None;
            }
            self.screen = screen;
        }
        // BUG-147: each visit of «Apps» asks for the budgets again, whichever way it was left.
        if self.screen != Screen::Apps {
            self.requests.budgets_asked.clear();
        }
        // Settings → Appearance picks the theme; "Match the system" follows the OS.
        let dark = match self.settings.theme {
            ThemeChoice::Dark => true,
            ThemeChoice::Light => false,
            ThemeChoice::System => ui.ctx().system_theme() != Some(egui::Theme::Light),
        };
        if dark != p.dark {
            self.a.p = if dark { theme::DARK } else { theme::LIGHT };
            theme::apply_visuals(ui.ctx(), &self.a.p);
        }
        self.watch
            .screen(crate::diagnostics::screen_name(self.screen));
        // BUG-71: what can scroll a screen just opened, to the journal.
        self.watch
            .scroll_input(crate::diagnostics::ScrollInput::of_frame(ui.ctx()));
        self.watch.scroll_offset();
        self.watch.frame(frame_started.elapsed());
        // A screen with the phrase on it keeps the window out of screenshots and recordings
        // from this very frame; the window comes back once no such screen is drawn.
        // SEC-7: which protocol the window speaks, for the Linux warning (once it is known).
        crate::capture::note_window(frame);
        let hide = crate::capture::take();
        if hide != self.capture_hidden && (crate::capture::apply(frame, hide) || !hide) {
            self.capture_hidden = hide;
        }
        // SEC-3: a password's input scope while a phrase-word or password field has the
        // focus, the default again after (the IME itself follows egui's own request).
        let secret = crate::secret_input::take();
        if secret != self.secret_scope && (crate::secret_input::apply(frame, secret) || !secret) {
            self.secret_scope = secret;
        }
        #[cfg(feature = "dev-tools")]
        self.take_screenshot(&ui.ctx().clone());
    }
}

/// What to tell the core of the «Advanced» mode, if anything (FEAT-0040…0046,
/// BUG-252): only to an open wallet's core — locked, the core keeps it off and nothing is said;
/// open, what the app wants when the core has otherwise, once until that changes (`asked`).
fn advanced_to_tell(
    allowed: bool,
    core_has: bool,
    wanted: bool,
    asked: &mut Option<bool>,
) -> Option<bool> {
    if !allowed || core_has == wanted {
        *asked = None;
        return None;
    }
    if *asked == Some(wanted) {
        return None;
    }
    *asked = Some(wanted);
    Some(wanted)
}

/// A screen with no scroll area of its own, in one: its words below the window are reached by
/// the wheel (BUG-277, the class of a page that does not scroll).
fn scrolled(ui: &mut egui::Ui, page: impl FnOnce(&mut egui::Ui)) {
    let out = egui::ScrollArea::vertical()
        .auto_shrink(false)
        .show(ui, page);
    crate::diagnostics::screen_offset(out.state.offset.y);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// BUG-252: locked, nothing is said and the core keeps it off; the unlock says it once; an
    /// answer that agrees ends it, and a lock after it says nothing again.
    #[test]
    fn the_switch_is_said_only_to_an_open_wallet() {
        let mut asked = None;
        for _ in 0..3 {
            assert_eq!(advanced_to_tell(false, false, true, &mut asked), None);
            assert_eq!(advanced_to_tell(false, false, true, &mut asked), None);
        }
        assert_eq!(advanced_to_tell(true, false, true, &mut asked), Some(true));
        assert_eq!(
            advanced_to_tell(true, false, true, &mut asked),
            None,
            "once"
        );
        assert_eq!(advanced_to_tell(true, true, true, &mut asked), None);
        assert_eq!(
            advanced_to_tell(false, false, true, &mut asked),
            None,
            "the lock"
        );
        assert_eq!(advanced_to_tell(true, false, true, &mut asked), Some(true));
        assert_eq!(advanced_to_tell(true, true, false, &mut asked), Some(false));
    }

    #[test]
    fn a_deletion_takes_what_was_typed_as_a_lock_does() {
        use VaultState::*;
        assert!(keys_gone(Some(Unlocked), Locked));
        // "Delete wallet" goes from open straight to no wallet.
        assert!(keys_gone(Some(Unlocked), NoWallet));
        assert!(!keys_gone(Some(Unlocked), Unlocked));
        assert!(!keys_gone(Some(Locked), NoWallet));
        assert!(!keys_gone(None, Locked));
    }

    /// BUG-48: History scrolled down, then Identity → Identity's scroll area is a new one
    /// (opens at the top); staying on a screen keeps it; coming back is a new visit again.
    #[test]
    fn every_visit_of_a_screen_scrolls_on_its_own() {
        let mut visits = Visits::default();
        let history = visits.of(Screen::Activity);
        assert_eq!(
            visits.of(Screen::Activity),
            history,
            "staying keeps the place"
        );
        let identity = visits.of(Screen::Identity);
        assert_ne!(identity, history);
        assert_eq!(visits.of(Screen::Identity), identity);
        let back = visits.of(Screen::Activity);
        assert_ne!(back, history, "coming back opens at the top");
        assert_ne!(back, identity);
    }

    /// BUG-48, end to end in egui: two places under different visits keep separate scroll
    /// offsets, though the scroll areas themselves have no id of their own.
    #[test]
    fn a_scrolled_screen_does_not_scroll_the_next_one() {
        let ctx = egui::Context::default();
        let offset = |visit: u32, scroll_to: Option<f32>| {
            let mut seen = 0.0;
            let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
                ui.push_id(("screen", visit), |ui| {
                    let mut area = egui::ScrollArea::vertical().max_height(100.0);
                    if let Some(y) = scroll_to {
                        area = area.vertical_scroll_offset(y);
                    }
                    seen = area
                        .show(ui, |ui| ui.allocate_space(egui::vec2(10.0, 1000.0)))
                        .state
                        .offset
                        .y;
                });
            });
            out.textures_delta.clear();
            seen
        };
        assert_eq!(offset(1, Some(500.0)), 500.0);
        assert_eq!(
            offset(1, None),
            500.0,
            "the scrolled screen keeps its place"
        );
        assert_eq!(offset(2, None), 0.0, "the next screen opens at the top");
    }
}

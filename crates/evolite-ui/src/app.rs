//! The app: the core's handle, its last snapshot, what each screen keeps between frames, and
//! the frame itself — which screen is open, the sidebar, and the theme.

#[cfg(feature = "dev-tools")]
mod dev;
// The whole app on the demo core, driven by simulated clicks and keys (egui_kittest). It
// opens screens by their `--screen` presets, which exist only with `dev-tools`.
#[cfg(all(test, demo_core, feature = "dev-tools"))]
mod ui_tests;
#[cfg(not(all(test, demo_core, feature = "dev-tools")))]
use crate::theme::install_fonts as install_app_fonts;
#[cfg(all(test, demo_core, feature = "dev-tools"))]
use ui_tests::install_fixture_fonts as install_app_fonts;
// Testnet and mainnet, a switch by starting again.
mod network;
// A screen entered from several places goes back to where it was entered from.
mod back;

use crate::cli::{CoreChoice, Launch};
use crate::components::{Assets, txt};
use crate::screens::Screen;
use crate::screens::onboarding::Onboarding;
use crate::screens::settings::Section;
use crate::{icons, screens, theme};
use egui::{Frame, Margin, Stroke};
use evolite_api::{Command, Snapshot, VaultState};
use evolite_core::Core;

/// What "Switching…" waits for (№15).
#[derive(Clone, Copy, Debug, PartialEq)]
enum WalletBusy {
    /// "Add wallet": the core making room for the new one.
    Adding,
    /// "‹ Back to "…"": the core going back to the wallet the adding started from.
    Back,
}

/// "Switching…" goes after this long even with no answer: never a spinner for good.
const WALLET_BUSY_FOR: std::time::Duration = std::time::Duration::from_secs(60);

/// Every screen state that forgets, in one list (AC-T2): the lock, a wallet
/// switch and an identity switch go through it. A macro over the fields, so it borrows only
/// them (the lock's frame holds the snapshot meanwhile).
macro_rules! screen_states {
    ($app:expr) => {
        [
            &mut $app.fund_address as &mut dyn crate::screen_state::ScreenState,
            &mut $app.masternode_rewards,
            &mut $app.identity,
            &mut $app.pool,
            &mut $app.collection,
            &mut $app.masternode_registration,
            &mut $app.voting,
            &mut $app.budget,
            &mut $app.proposals,
            &mut $app.contacts,
            &mut $app.create_identity,
            &mut $app.requests,
            &mut $app.tokens,
            &mut $app.masternode_updates,
            &mut $app.workshop,
            &mut $app.identity_keys,
            &mut $app.send,
            &mut $app.settings,
            &mut $app.message,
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

// After the macros above: the frame uses them.
mod events;
mod frame;

pub struct App {
    a: Assets,
    #[cfg(not(all(test, demo_core, feature = "dev-tools")))]
    pub core: Core,
    #[cfg(all(test, demo_core, feature = "dev-tools"))]
    pub(crate) core: ui_tests::TestCore,
    /// The last snapshot from the core; `None` until the first one arrives.
    snapshot: Option<Snapshot>,
    /// B: the open wallet's pause as the spends' password fields count it down, cut
    /// as the core cuts it when the clock is set back.
    spend_pause: crate::screens::pause::Cut,
    screen: Screen,
    /// The screen of the wallet drawn last: when it differs from `screen`, the person left it.
    drawn: Screen,
    /// Where Send goes back to (one step); none off a returning screen.
    back: Option<back::Back>,
    /// History's filters and search: kept for this wallet and this unlock only.
    history: screens::activity_filters::History,
    send: screens::send::SendForm,
    receive: screens::receive::ReceiveForm,
    /// The message window of Receive and Settings: signing with an address, checking a
    /// signature.
    shared_exit: screens::masternodes::exit::Flow,
    message: screens::message::MessageWindow,
    identity: screens::identity::IdentityState,
    /// Stage 2: the Platform address funded from Core.
    fund_address: screens::fund_address::FundAddressState,
    masternode_rewards: screens::masternodes::rewards::Rewards,
    voting: screens::voting::Voting,
    budget: screens::budget::BudgetState,
    proposals: screens::proposals::State,
    contacts: screens::contacts::ContactsState,
    pool: screens::shielded::PoolState,
    requests: screens::app_requests::AppRequests,
    collection: screens::collection::CollectionState,
    pub(crate) masternode_registration: screens::masternodes::registration::Registration,
    /// The tokens screen, its dialogs and their answers.
    tokens: screens::tokens::TokensState,
    masternode_updates: screens::masternodes::updates::Updates,
    /// The Workshop's pages (W1–W4) and the new collection's form.
    workshop: screens::workshop::WorkshopState,
    settings: screens::settings::SettingsState,
    create_identity: screens::create_identity::CreateIdentityForm,
    /// Whether the last frame's snapshot had the sync done — a payment refused «wait for
    /// the sync to finish» while it ran is let go of once it ends ([`App::forget_not_synced`]).
    sync_was_done: bool,
    /// The identity screen's key state, kept across frames.
    identity_keys: screens::identity::KeysState,
    unlock: screens::unlock::UnlockForm,
    onboarding: Option<Onboarding>,
    /// The screenshot tools' state (`dev-tools`).
    #[cfg(feature = "dev-tools")]
    dev: dev::DevState,
    /// The last spend's answer and whether it went through: the test of every paying dialog
    /// tells a success from a refusal by it.
    #[cfg(test)]
    pub last_done: Option<(String, bool)>,
    /// The demo has no wallet behind most spends and refuses them («NotAvailable»): on, such a
    /// refusal reaches the screens as the spend gone through — the test of every paying dialog
    /// sees what each does after a success.
    #[cfg(test)]
    pub pretend_paid: bool,
    #[cfg(all(test, demo_core, feature = "dev-tools"))]
    held_coin_reply: Option<ui_tests::HeldCoinReply>,
    #[cfg(all(test, demo_core, feature = "dev-tools"))]
    word_replies: ui_tests::WordReplies,
    /// When the core was last told the person is here (for its auto-lock).
    touched: Option<std::time::Instant>,
    /// The system's "show animations", and when it was read.
    system_motion: Option<(std::time::Instant, bool)>,
    /// The vault as the last snapshot had it: a lock is seen once, when it happens.
    vault: Option<VaultState>,
    /// What the core was last told of "New address…" and "Fiat rate".
    core_told: Option<CoreSettings>,
    /// The «Advanced» mode last said to the core while its snapshot said otherwise:
    /// said once, again only when what is wanted changes ([`advanced_to_tell`]).
    advanced_asked: Option<bool>,
    /// When the rate was last asked for because Send or «Request an amount» needed it.
    rate_asked: Option<evolite_api::Timestamp>,
    /// For `on_exit`, which gets no context: the copied phrase is wiped there too.
    egui_ctx: Option<egui::Context>,
    /// The data folder; `None` in the demo. Its `settings.json` holds the app's settings, each
    /// wallet's folder that wallet's. What both hold now, together.
    data_dir: Option<std::path::PathBuf>,
    /// The app's common folder: its `settings.json` holds the app's settings, the same
    /// for both networks; the last network chosen. `None` in the demo.
    app_dir: Option<std::path::PathBuf>,
    /// The other network's folder and wallets, for the switch.
    networks: network::Networks,
    /// A switch of network under way.
    net_switch: Option<network::Switching>,
    /// The network asked for is open in another window: said (AC-A6).
    switch_held: Option<evolite_api::Network>,
    /// The switch to this network did not start evolite there (review): said.
    switch_failed: Option<evolite_api::Network>,
    /// Tests: the run a switch starts has ended (review).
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
    /// this number.
    visits: Visits<Screen>,
    /// "Add wallet" asked: the onboarding to open (none: the welcome screen) once the
    /// core has made room for the new wallet.
    adding: Option<Option<screens::onboarding::Flow>>,
    /// "Forgot the password?" for a wallet that was not open: its deletion, without the
    /// password, opens over its unlock screen.
    forgot_other: Option<String>,
    /// "Add wallet" or "‹ Back to "…"" clicked and the core has not answered yet: "Switching…"
    /// shows at once (№15), for [`WALLET_BUSY_FOR`] at most.
    wallet_busy: Option<(std::time::Instant, WalletBusy)>,
    /// The open wallet the screens' state belongs to: another one clears it.
    screens_wallet: Option<String>,
    /// The identity the wallet acts as, for the screens' state: another one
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
    /// The window's input scope is a password's.
    secret_scope: bool,
    /// Screens and long frames for the journal.
    watch: crate::diagnostics::FrameWatch,
}

/// The settings the core keeps, as the app has them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct CoreSettings {
    /// A new receive address after each payment («new-address»).
    fresh: bool,
    /// The fiat rate's currency; none while «Fiat rate» is off.
    currency: Option<&'static str>,
    /// Strangers' NFT pictures are downloaded.
    strangers: bool,
    /// Updates are checked for.
    updates: bool,
}

impl App {
    pub fn new(cc: &eframe::CreationContext<'_>, launch: Launch) -> Result<Self, String> {
        #[cfg(all(feature = "real", feature = "dev-tools"))]
        if matches!(launch.core, CoreChoice::CreditDemo { .. }) {
            return Self::try_with_art(cc, launch, evolite_core::ArtOptions::off());
        }
        let art = evolite_core::ArtOptions {
            cache: Some(crate::cli::cache_for(&launch.core)),
            ..Default::default()
        };
        Self::try_with_art(cc, launch, art)
    }

    #[cfg(all(test, feature = "dev-tools"))]
    fn with_art(
        cc: &eframe::CreationContext<'_>,
        launch: Launch,
        art: evolite_core::ArtOptions,
    ) -> Self {
        Self::try_with_art(cc, launch, art).expect("start the test wallet")
    }

    /// [`Self::new`] with NFT pictures drawn and kept as `art` says; the UI tests pass
    /// [`evolite_core::ArtOptions::off`].
    #[allow(
        clippy::too_many_lines,
        reason = "kept as one piece when the rule came in; split it when it next changes"
    )]
    fn try_with_art(
        cc: &eframe::CreationContext<'_>,
        launch: Launch,
        art: evolite_core::ArtOptions,
    ) -> Result<Self, String> {
        // eframe restores egui's memory from the last run, scroll offsets too, and the visits
        // of the screens count from 1 again: a screen would open at the offset of whatever
        // held its number then.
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
            #[cfg(all(feature = "real", feature = "dev-tools"))]
            CoreChoice::CreditDemo { .. } => false,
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
        let (data_dir, app_dir) = match &launch.core {
            CoreChoice::Real(dir) if !demo => (Some(dir.clone()), Some(launch.app_dir.clone())),
            #[cfg(all(feature = "real", feature = "dev-tools"))]
            CoreChoice::CreditDemo { dir, reply } => {
                let profile = Core::training_profile_dir(dir, *reply);
                (Some(profile.clone()), Some(profile))
            }
            _ => (None, None),
        };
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
        #[cfg(feature = "dev-tools")]
        let mut scenario = launch.dev.scenario().unwrap_or_default();
        #[cfg(feature = "dev-tools")]
        if matches!(
            scenario.stall,
            Some(evolite_core::scenario::Stall::Pause(_))
        ) {
            scenario.frozen_now = Some(chrono::Local::now().timestamp());
        }
        let send = if demo {
            screens::send::SendForm {
                previewed: "@alice".into(),
                ..Default::default()
            }
        } else {
            screens::send::SendForm::empty()
        };
        #[cfg(all(test, demo_core, feature = "dev-tools"))]
        let (notify, core_woke) = std::sync::mpsc::sync_channel(1);
        let wake = move || {
            repaint.request_repaint();
            #[cfg(all(test, demo_core, feature = "dev-tools"))]
            let _ = notify.try_send(());
        };
        let core = match launch.core {
            #[cfg(all(feature = "real", feature = "dev-tools"))]
            CoreChoice::CreditDemo { ref dir, reply } => {
                Core::credit_demo(dir.clone(), reply, wake)?
            }
            // The demo on mainnet only for screenshots of how mainnet looks; it has no wallet.
            #[cfg(demo_core)]
            CoreChoice::Mock => {
                evolite_core::network::choose(launch.network);
                #[cfg(not(feature = "dev-tools"))]
                let scenario = Default::default();
                Core::mock_scenario(scenario, art, wake)
            }
            #[cfg(feature = "real")]
            CoreChoice::Real(ref dir) => Core::real_on(launch.network, dir.clone(), art, wake)
                .expect("one network per process"),
            // Built without the real core: the demo is all there is.
            #[cfg(not(feature = "real"))]
            CoreChoice::Real(_) => Core::mock(art, wake),
        };
        #[cfg(all(test, demo_core, feature = "dev-tools"))]
        let core = ui_tests::TestCore::new(core, core_woke);
        #[cfg(all(feature = "real", feature = "dev-tools"))]
        let training_many = matches!(launch.core, CoreChoice::CreditDemo { .. })
            && (launch.dev.preset("send-many") || launch.dev.preset("send-many-unknown"));
        #[cfg(all(feature = "real", feature = "dev-tools"))]
        let send = if training_many {
            // The preset is a payment to two from Core: the form opens with the rows the
            // screen's name promises, not as an empty ordinary form that a test would fill
            // behind the interface.
            screens::send::SendForm::paying_many(vec![
                ("yMrDQWqicXKL8xdJg23oYVVqKNtm5AwvXQ".into(), 1_000_000),
                ("yRd4FhXfVGHXpsuZXPNkMrfD9GVj46pnjt".into(), 2_000_000),
            ])
        } else if matches!(launch.core, CoreChoice::CreditDemo { .. })
            && (launch.dev.preset("send-credits")
                || launch.dev.preset("send-credits-unknown")
                || launch.dev.preset("send-credits-invalid"))
        {
            screens::send::SendForm::paying(evolite_api::Source::Credits, String::new())
        } else {
            send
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
            shared_exit: Default::default(),
            message: Default::default(),
            requests: Default::default(),
            identity: Default::default(),
            fund_address: Default::default(),
            masternode_rewards: Default::default(),
            voting: Default::default(),
            budget: Default::default(),
            proposals: Default::default(),
            contacts: Default::default(),
            pool: Default::default(),
            collection: Default::default(),
            masternode_registration: Default::default(),
            tokens: Default::default(),
            masternode_updates: Default::default(),
            workshop: Default::default(),
            settings: screens::settings::SettingsState::new(launch.dark, Section::Network, false),
            create_identity: Default::default(),
            sync_was_done: false,
            identity_keys: Default::default(),
            #[cfg(feature = "dev-tools")]
            dev: dev::DevState::new(&launch.dev, launch.screen, scenario),
            #[cfg(test)]
            last_done: None,
            #[cfg(test)]
            pretend_paid: false,
            #[cfg(all(test, demo_core, feature = "dev-tools"))]
            held_coin_reply: None,
            #[cfg(all(test, demo_core, feature = "dev-tools"))]
            word_replies: Default::default(),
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
        #[cfg(all(feature = "real", feature = "dev-tools"))]
        if matches!(launch.core, CoreChoice::CreditDemo { .. }) {
            app.dev.training_screen = Some(if launch.screen == Screen::Welcome {
                Screen::Overview
            } else {
                launch.screen
            });
        }
        #[cfg(feature = "dev-tools")]
        app.apply_presets(&cc.egui_ctx, &launch.dev, demo);
        // B5: a secret a crashed run left on the clipboard goes now.
        if let Some(dir) = &app.data_dir {
            crate::clipboard::start(dir.join("clipboard-secret"));
        }
        if let (Some(dir), Some(common)) = (&app.data_dir, &app.app_dir) {
            // The app's settings from the common folder; the network folder's file
            // from before for a wallet's part not taken yet.
            let saved = crate::prefs::app_prefs(
                common,
                dir,
                app.networks.other_dir.as_deref(),
                !app.looking_only(),
            );
            app.settings.apply(&saved, &mut app.collection.trusted);
            let old = crate::prefs::load(&crate::prefs::path(dir));
            app.chosen_identity = old.identity.clone().or(saved.identity.clone());
            app.read_prefs = old;
        }
        #[cfg(feature = "dev-tools")]
        app.apply_settings_presets(&launch.dev);
        // The payment-to-two presets are Advanced-only: the mode must be on before the first
        // frame reads the form, or the rows would be cleared as not offered.
        #[cfg(all(feature = "real", feature = "dev-tools"))]
        if training_many {
            app.settings.set("advanced", true);
        }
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
        install_app_fonts(&cc.egui_ctx, lang, false);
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
        #[cfg(any(qa_login, all(test, feature = "dev-tools", feature = "real")))]
        if let Some(password) = launch.qa_password.take() {
            app.core.send(evolite_api::Command::Unlock { password });
        }
        Ok(app)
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

    fn core_settings(&self) -> CoreSettings {
        CoreSettings {
            fresh: self.settings.is_on("new-address"),
            currency: self.settings.fiat_currency(),
            strangers: self.settings.is_on("stranger-pictures"),
            // Р1: turned on or off, the core is told at once.
            updates: self.settings.is_on("update-check"),
        }
    }

    /// A backup button pressed opens its dialog; the path chosen goes to the core,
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
            Pick::Folder | Pick::SharedExit => return,
        };
        self.core.send(command);
    }

    /// The wallet's settings a restored file holds, filling only what is not set
    /// here (review); the app's own stay.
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
        // The app's part to the common folder. An old file in the network folder is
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
        self.shared_exit = Default::default();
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

    /// What the screens hold of one wallet — a top-up's "Credits added", the saved
    /// CSV, answers, forms half typed — is not shown in the next one. Only when another wallet
    /// opens: "Add wallet" then "Back to" the same one keeps it.
    fn follow_wallet_screens(&mut self, ctx: &egui::Context, snapshot: &Snapshot) {
        // The wallet acts as another identity of its own (the same wallet):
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
        // Another wallet's screens open at the top.
        self.visits.forget();
        forget_screens!(self, crate::screen_state::Why::WalletSwitch);
        self.receive = Default::default();
        // Another wallet ends the reading of a phrase shown.
        self.settings.phrase_reading.off();
        self.settings.check_reading.off();
        screens::activity::forget(ctx);
        // R-5: another wallet starts from «All».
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

    /// Opens Identity with the contest card of `identity`'s claim on `label` (every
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
}

/// Counts the visits of a place (a screen, a settings section): a new number each time the
/// place shown changes, the same while it stays. A scroll area under that number opens at the
/// top on every visit and keeps its place while the person stays.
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

/// The return to `place` is given up (Send left another way than back, or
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
/// wallet" or "Back to" until the core has answered (№15): its answer takes seconds.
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
    // A resync restarts locked. The one-time input has already been consumed.
    let args = std::env::args_os()
        .skip(1)
        .filter(|arg| arg != "--qa-login");
    match crate::relaunch::start(args.collect()) {
        Ok(_) => ctx.send_viewport_cmd(egui::ViewportCommand::Close),
        Err(e) => eprintln!("evolite did not start again: {e}"),
    }
}

impl App {
    /// (В3, the class of for the paid forms): when the sync ends, a payment the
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
    /// next ordinary run zoomed (screenshot-zoom). Its memory is not saved.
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

    fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
        self.frame(ui, frame);
    }
}

/// What to tell the core of the «Advanced» mode, if anything (…0046,
/// Only to an open wallet's core — locked, the core keeps it off and nothing is said;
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
/// the wheel (the class of a page that does not scroll).
fn scrolled(ui: &mut egui::Ui, page: impl FnOnce(&mut egui::Ui)) {
    let out = egui::ScrollArea::vertical()
        .auto_shrink(false)
        .show(ui, page);
    crate::diagnostics::screen_offset(out.state.offset.y);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Locked, nothing is said and the core keeps it off; the unlock says it once; an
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

    /// History scrolled down, then Identity → Identity's scroll area is a new one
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

    /// End to end in egui: two places under different visits keep separate scroll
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

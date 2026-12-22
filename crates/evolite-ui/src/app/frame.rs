//! One frame of the window: what comes before the screens, the screen itself with the menu, what
//! the screens asked for, and what follows. The steps run in the order they always ran.

use super::{
    App, CoreSettings, WalletBusy, advanced_to_tell, back, give_up_return, keys_gone, network,
    scrolled, start_again, wallet_busy_indicator,
};
use crate::components::txt;
use crate::context::{Ctx, Pay, WalletRequest};
use crate::icons;
use crate::screens::onboarding::{Onboarding, Outcome};
use crate::screens::settings::{Section, ThemeChoice};
use crate::screens::{self, Screen};
use crate::theme::{self, Palette};
use egui::{Frame, Margin, Panel, Stroke};
use evolite_api::{Command, Snapshot, VaultState};

/// What the screens asked for this frame, taken from [`Ctx`] for after it.
struct Asked {
    going_back: bool,
    back_to: Screen,
    pay: Option<Pay>,
    wallet_request: Option<WalletRequest>,
}

impl App {
    pub(super) fn frame(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
        // What is known of mainnet here, for every way into it.
        crate::network_choice::set_mainnet_known(self.mainnet_known());
        let frame_started = std::time::Instant::now();
        self.start_frame(ui);
        let p = self.a.p;
        self.network_switch(ui);
        // The frame's snapshot is taken out for the frame and put back after it: the steps below
        // change the rest of `App` while they read it. Only the core's answers write it, and they
        // were taken at the start of the frame.
        let Some(snapshot) = self.snapshot.take() else {
            connecting(ui, &p);
            return;
        };
        let drawn = self.with_snapshot(ui, &snapshot, p);
        self.snapshot = Some(snapshot);
        if drawn {
            self.end_frame(ui, frame, p, frame_started);
        } else {
            #[cfg(feature = "dev-tools")]
            self.take_screenshot(&ui.ctx().clone());
        }
    }

    /// Before anything is drawn: settings and system state the frame works with, the answers,
    /// what was asked through egui's memory.
    fn start_frame(&mut self, ui: &mut egui::Ui) {
        self.forget_not_synced();
        self.egui_ctx.get_or_insert_with(|| ui.ctx().clone());
        crate::clipboard::set_wipe_copies(self.settings.is_on("clipboard"));
        crate::clipboard::tick(ui.ctx());
        // A language chosen in Settings takes its fonts with it; the open language picker
        // needs the fonts of every language's name.
        theme::fonts_applied();
        let fonts = (crate::i18n::current(), theme::take_name_fonts());
        if fonts != self.fonts {
            super::install_app_fonts(ui.ctx(), fonts.0, fonts.1);
            self.fonts = fonts;
            ui.ctx().request_repaint();
        }
        // The eye beside an amount switches Settings' «Hide amounts»; what the last
        // frame changed in Settings goes to disk now.
        if crate::components::take_amounts_flip(ui.ctx()) {
            self.settings.flip_hide_amounts();
        }
        self.save_prefs();
        self.backup_step();
        self.take_events(ui.ctx());
        // П8 R-8.2: Ctrl+L (⌘L) locks from anywhere, a text field too — taken before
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
        self.asked_through_memory(ui);
        self.motion_and_pictures(ui);
        self.touch(ui.ctx());
    }

    /// What a banner, a line or a notification asked for through egui's memory.
    fn asked_through_memory(&mut self, ui: &egui::Ui) {
        // «Report a problem» from a banner of a file set aside, its subject filled in.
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
        // R-5: «Change the mode» from a line of money in what Simple hides.
        if ui
            .ctx()
            .data_mut(|d| d.remove_temp::<bool>(screens::settings::open_mode_id()))
            .is_some()
        {
            self.settings.section = screens::settings::Section::Advanced;
            self.screen = Screen::Settings;
        }
        // AC-T22, entry 4: a click on a vote's result brings the window forward (from
        // this process) and opens the claim's contest card.
        if let Some((identity, label)) = self.notifier.take_click() {
            ui.ctx().send_viewport_cmd(egui::ViewportCommand::Focus);
            self.open_contest(&identity, &label);
        }
    }

    fn motion_and_pictures(&mut self, ui: &egui::Ui) {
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
        // The rail's sync mark moves only when the system lets it.
        crate::motion::set_system_on(ui.ctx(), system_on);
        self.collection.art.still = !self.settings.nft_animations(system_on);
        self.a.avatars.still = self.collection.art.still;
        self.collection.ask_unknown = self.settings.ask_unknown_issuers();
        // Pictures off screen for a minute (another screen, scrolled far away) give back their
        // memory.
        let time = ui.input(|i| i.time);
        self.collection.art.forget_unseen(time, 60.0);
        self.a.avatars.forget_unseen(time, 60.0);
    }

    /// A switch of network under way, the switch on the sign-in screens, the
    /// Settings question and the «open in another window» answer.
    fn network_switch(&mut self, ui: &mut egui::Ui) {
        let Some((vault, network, wallets, open, elsewhere, adding_wallet)) =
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
        else {
            return;
        };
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

    /// The frame from the snapshot on. False when the data folder is another window's: then
    /// nothing else is drawn.
    fn with_snapshot(&mut self, ui: &mut egui::Ui, snapshot: &Snapshot, p: Palette) -> bool {
        if !self.before_screens(ui, snapshot, p) {
            return false;
        }
        self.follow_vault(snapshot);
        // A lock (by the button, the timer or the core) takes what was typed or shown with it.
        if keys_gone(self.vault, snapshot.vault) {
            self.shared_exit = Default::default();
            self.on_keys_gone(ui.ctx());
        }
        self.tell_core(ui.ctx(), snapshot);
        self.keep_forms(snapshot);
        let mut go = None;
        let mut commands: Vec<Command> = Vec::new();
        self.restore_identity(snapshot, &mut commands);
        // Where a returning screen goes back to, as its «‹ {place}» names it.
        let here = back::here(snapshot);
        // No plate of an operation with locked DASH before the sync has read Core and
        // Platform; every screen draws from this one snapshot.
        // All four kinds of DASH locked on Core for an operation (review Should).
        let unfinished_lock = snapshot.wallet.as_ref().is_some_and(|w| {
            w.unfinished_identity.is_some()
                || w.unfinished_top_up.is_some()
                || w.unfinished_address_top_up.is_some()
                || w.pool.unfinished_shield.is_some()
        });
        let known = crate::text::without_unknown_locks(snapshot);
        let snapshot = known.as_ref().unwrap_or(snapshot);
        let asked = {
            let mut cx =
                self.frame_cx(ui, snapshot, unfinished_lock, &here, &mut commands, &mut go);
            self.draw_screens(ui, &mut cx, p);
            self.after_screens(ui, &mut cx, snapshot)
        };
        self.adding_bar(ui, snapshot, &mut commands, &mut go);
        wallet_busy_indicator(
            ui,
            &p,
            &mut self.wallet_busy,
            self.adding.is_some(),
            snapshot.adding_wallet,
        );
        self.send_commands(commands);
        self.on_wallet_request(asked.wallet_request, snapshot, &mut go);
        self.take_payments(asked.pay, &mut go);
        self.go_on(ui.ctx(), go, asked.going_back, asked.back_to, here);
        // Each visit of «Apps» asks for the budgets again, whichever way it was left.
        if self.screen != Screen::Apps {
            self.requests.budgets_asked.clear();
        }
        true
    }

    /// The spend rules of the frame and the bands over every screen. False when the data folder
    /// is another window's: its page is drawn instead of everything.
    fn before_screens(&mut self, ui: &mut egui::Ui, snapshot: &Snapshot, p: Palette) -> bool {
        // FR-7: the threshold and the fees every spend's flow judges by this frame.
        crate::components::set_large_rule(snapshot);
        // B: the open wallet's pause for every spend's password field this frame.
        #[cfg(feature = "dev-tools")]
        let now = self.dev.frozen_now.unwrap_or_else(chrono::Local::now);
        #[cfg(not(feature = "dev-tools"))]
        let now = chrono::Local::now();
        crate::components::set_pause(
            ui.ctx(),
            crate::components::open_wallet_pause(snapshot, &mut self.spend_pause, now.timestamp()),
        );
        // Mainnet: a band over every screen, so real money is never taken for test coins (N3).
        if snapshot.network == evolite_api::Network::Mainnet {
            network::mainnet_band(ui, &mut self.a);
        }
        // The wallet's database refused a folder: sync cannot start until the person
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
            // Started by a switch: that network is open in another window (AC-A6).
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
            return false;
        }
        true
    }

    /// Where the vault sends us, and the wallet being added or opened to be deleted.
    fn follow_vault(&mut self, snapshot: &Snapshot) {
        #[cfg(feature = "dev-tools")]
        if let Some(target) = self.dev.training_screen {
            use crate::screens::onboarding::{Flow, Onboarding, Step};
            match snapshot.vault {
                VaultState::NoWallet if self.onboarding.is_none() => {
                    let mut form = Onboarding::new(Flow::Create);
                    form.step = Step::Password;
                    self.onboarding = Some(form);
                    self.screen = Screen::Onboarding(Flow::Create);
                }
                VaultState::Unlocked
                    if matches!(
                        self.screen,
                        Screen::Welcome | Screen::Unlock | Screen::Onboarding(_)
                    ) =>
                {
                    self.onboarding = None;
                    self.screen = target;
                }
                _ => {}
            }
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
    }

    /// The keys went (a lock or a deletion): what was typed or shown with them goes too.
    fn on_keys_gone(&mut self, ctx: &egui::Context) {
        // A QR picture still being read is dropped when it ends.
        crate::qr_scan::on_lock();
        // R-3: after a lock there is no place to go back to; what was left open for
        // it closes (r1).
        if let Some(given_up) = self.back.take() {
            give_up_return(&mut self.contacts, ctx, given_up.screen);
        }
        // «Open "…"» closes and its password goes with it (`Secret`, wiped on drop): it stayed
        // typed over the unlock screen, ready to open another wallet.
        self.switching = None;
        // B5: a secret copied leaves the clipboard with the keys.
        crate::clipboard::wipe_secret_now(ctx);
        // a private key shown or asked for (AC-T13).
        // R-5: the filters and the search go with the lock.
        self.history = Default::default();
        // a note half edited in an operation's card.
        screens::activity::forget_note(ctx);
        // what was typed for a spend.
        forget_screens!(self, crate::screen_state::Why::Lock);
        // The lock ends the visit: the screen after it opens at the top.
        self.visits.forget();
    }

    /// The core is told what changed in the settings it keeps, and the display follows them.
    fn tell_core(&mut self, ctx: &egui::Context, snapshot: &Snapshot) {
        // A deleted wallet: the new core over the folder knows none of the settings.
        let deleted = snapshot.vault == VaultState::NoWallet
            && self.vault.is_some_and(|v| v != VaultState::NoWallet);
        if deleted {
            for command in self.settings.core_commands() {
                self.core.send(command);
            }
            self.core_told = Some(self.core_settings());
        } else if self.core_told != Some(self.core_settings()) {
            let CoreSettings {
                fresh,
                currency,
                strangers,
                updates,
            } = self.core_settings();
            self.core.send(Command::ReceiveAddress { fresh });
            self.core.send(Command::FiatRate {
                currency: currency.map(str::to_owned),
            });
            // Off acts at once: nothing more is downloaded (AC-A10).
            self.core.send(Command::StrangerPictures { on: strangers });
            // Р1: off, the check stops and what it learnt is forgotten at once.
            self.core.send(Command::CheckUpdate { on: updates });
            self.core_told = Some(CoreSettings {
                fresh,
                currency,
                strangers,
                updates,
            });
        }
        // …0046: The core has the app's switch while the wallet is open; the lock turns
        // it off there and it stays off until the unlock, then it is said again — so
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
        // R-1: the statuses' words follow the mode, every frame.
        crate::text::set_advanced(self.settings.is_on("advanced"));
        if let Some((now, ask)) = self.rate_to_ask(snapshot) {
            self.rate_asked = Some(now);
            self.core.send(ask);
        }
        if std::mem::take(&mut self.settings.restart) && !crate::is_demo(snapshot) {
            start_again(ctx);
        }
        self.vault = Some(snapshot.vault);
    }

    /// Forms kept only on their own screen and for their own identity.
    fn keep_forms(&mut self, snapshot: &Snapshot) {
        self.identity_keys
            .hide_unless_on(self.screen == Screen::IdentityKeys);
        // The forms of the identity they were opened for only.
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
    }

    /// The identity chosen last time: asked for again once the search has found it, then
    /// whatever is shown is the choice to keep.
    fn restore_identity(&mut self, snapshot: &Snapshot, commands: &mut Vec<Command>) {
        let Some(w) = &snapshot.wallet else {
            return;
        };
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

    /// The frame's [`Ctx`]: the snapshot, where back goes, the modes and the choices the screens
    /// draw by.
    fn frame_cx<'a>(
        &mut self,
        ui: &egui::Ui,
        snapshot: &'a Snapshot,
        unfinished_lock: bool,
        here: &back::Here,
        commands: &'a mut Vec<Command>,
        go: &'a mut Option<Screen>,
    ) -> Ctx<'a> {
        let mut cx = Ctx::new(snapshot, commands, go);
        // The deletion's warning stays during the sync (the coordinator).
        cx.unfinished_lock = unfinished_lock;
        cx.back = back::back_to(self.back.as_ref(), here, snapshot.network, self.screen);
        cx.show_advanced(self.settings.is_on("advanced"));
        // A10: with a wallet the mode is known — after deleting the last one, or
        // adding another, the first run's question is never asked.
        if !snapshot.wallets.is_empty() && !self.first_run_preset() {
            self.settings.mode_known();
        }
        // W0, AC-A1: off, the Workshop is nowhere — its open page goes to the Overview
        // (what it made and a series going on are not touched).
        // Only in Advanced — in Simple it counts as off, its own switch kept.
        let workshop = self.settings.is_on("workshop") && self.settings.is_on("advanced");
        cx.show_workshop(workshop);
        if !workshop && self.screen == Screen::Workshop {
            cx.go(Screen::Overview);
        }
        // A2: an identity's keys are Advanced only — Simple goes back to the identity;
        // but «Enable DashPay» and «Add the missing keys» from Contacts and Identity (in both
        // modes) add their keys there (`KeyChange::in_simple`; review, question 3).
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
        // By the window's width, once a frame (responsive spec).
        cx.bp = crate::theme::Breakpoint::of(ui.ctx().content_rect().width());
        // A countdown preset shows the time it names.
        #[cfg(feature = "dev-tools")]
        if let Some(now) = self.dev.frozen_now {
            cx.now = now;
        }
        cx
    }

    /// The screen: the sign-in screens and the onboarding alone, the rest with the menu.
    fn draw_screens(&mut self, ui: &mut egui::Ui, cx: &mut Ctx<'_>, p: Palette) {
        if self.screen == Screen::Unlock {
            egui::CentralPanel::default()
                .frame(Frame::new().fill(p.bg))
                .show(ui, |ui| {
                    screens::unlock::unlock(
                        ui,
                        &mut self.a,
                        cx,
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
                        cx,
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
                    screens::probe(ui, &mut self.a, cx);
                });
        } else if let Screen::Onboarding(flow) = self.screen {
            self.draw_onboarding(ui, cx, flow, p);
        } else {
            self.draw_with_menu(ui, cx, p);
        }
    }

    fn draw_onboarding(
        &mut self,
        ui: &mut egui::Ui,
        cx: &mut Ctx<'_>,
        flow: screens::onboarding::Flow,
        p: Palette,
    ) {
        let state = match &mut self.onboarding {
            Some(o) if o.flow == flow => o,
            slot => slot.insert(Onboarding::new(flow)),
        };
        egui::CentralPanel::default()
            .frame(Frame::new().fill(p.bg))
            .show(ui, |ui| {
                match screens::onboarding::onboarding(ui, &mut self.a, cx, state) {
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
                    && screens::settings::nodes_dialog(ui, &mut self.a, cx, tab)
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
    }

    /// The menu and the screen beside it.
    fn draw_with_menu(&mut self, ui: &mut egui::Ui, cx: &mut Ctx<'_>, p: Palette) {
        // The rail below 1280, margins 24 or 40, the content no wider than 1200 (R2).
        let bp = cx.bp;
        let rail = bp.rail();
        let side = if rail { 12 } else { 16 };
        let (across, down) = bp.margins();
        // The first Tab goes to the screen, the menu after it (№4).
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
                    cx,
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
                    self.draw_page(ui, cx);
                });
            });
    }

    /// The screen beside the menu.
    fn draw_page(&mut self, ui: &mut egui::Ui, cx: &mut Ctx<'_>) {
        // Left a screen: what it forgets on leaving (№10).
        if self.drawn != self.screen {
            if self.drawn == Screen::Masternodes {
                self.masternode_rewards.leave();
                self.masternode_updates.leave();
                self.masternode_registration.leave();
                self.voting.leave();
            }
            if self.drawn == Screen::Receive {
                self.receive.leave();
            }
            if self.drawn == Screen::Proposals {
                self.proposals.leave();
            }
            if self.drawn == Screen::Budget {
                self.budget.leave_screen();
            }
            self.drawn = self.screen;
        }
        // Each visit of a screen gets ids of its own: it opens at the top, not
        // where the last screen was scrolled to (all share one scroll area id
        // otherwise), and keeps its place while it stays.
        let visit = self.visits.of(self.screen);
        ui.push_id(("screen", visit), |ui| {
            let a = &mut self.a;
            match self.screen {
                Screen::Overview => self.draw_overview(ui, cx),
                Screen::Proposals => screens::proposals::show(ui, a, cx, &mut self.proposals),
                Screen::Budget => screens::budget::budget(ui, a, cx, &mut self.budget),
                Screen::Activity => screens::activity(ui, a, cx, &mut self.history),
                Screen::Send => screens::send::send(ui, a, cx, &mut self.send, &mut self.contacts),
                Screen::Receive => {
                    screens::receive::receive(ui, a, cx, &mut self.receive, &mut self.message)
                }
                Screen::Identity => {
                    self.identity.creating = self.create_identity.waiting();
                    screens::identity::identity(ui, a, cx, &mut self.identity)
                }
                Screen::Shielded => screens::shielded::shielded(ui, a, cx, &mut self.pool),
                Screen::Contacts => screens::contacts::contacts(ui, a, cx, &mut self.contacts),
                Screen::Apps => screens::apps::apps(ui, a, cx, &mut self.requests),
                Screen::Collection => {
                    screens::collection::collection(ui, a, cx, &mut self.collection)
                }
                // (The class): a page taller than the window scrolls.
                Screen::Tokens => scrolled(ui, |ui| {
                    screens::tokens::tokens(ui, a, cx, &mut self.tokens)
                }),
                Screen::Masternodes => screens::masternodes::masternodes(
                    ui,
                    a,
                    cx,
                    &mut screens::masternodes::States {
                        flow: &mut self.shared_exit,
                        rewards: &mut self.masternode_rewards,
                        updates: &mut self.masternode_updates,
                        registration: &mut self.masternode_registration,
                        voting: &mut self.voting,
                    },
                ),
                Screen::Workshop => screens::workshop::workshop(
                    ui,
                    a,
                    cx,
                    &mut self.workshop,
                    &mut self.collection.art,
                ),
                Screen::TokenPage => scrolled(ui, |ui| {
                    screens::tokens::manage::page_screen(ui, a, cx, &mut self.tokens)
                }),
                Screen::Settings => screens::settings::settings(
                    ui,
                    a,
                    cx,
                    &mut self.settings,
                    &mut self.collection.trusted,
                    &mut self.message,
                ),
                Screen::CreateIdentity => screens::create_identity::create_identity(
                    ui,
                    a,
                    cx,
                    &mut self.create_identity,
                    &mut self.pool,
                ),
                Screen::IdentityKeys => scrolled(ui, |ui| {
                    screens::identity::identity_keys(ui, a, cx, &mut self.identity_keys)
                }),
                // Drawn above, without the sidebar.
                Screen::Welcome | Screen::Unlock | Screen::Onboarding(_) => {}
                #[cfg(feature = "dev-tools")]
                Screen::Probe => {}
            }
        });
    }

    /// The Overview, with the phrase's reminder and the automatic copy's warning above it.
    fn draw_overview(&mut self, ui: &mut egui::Ui, cx: &mut Ctx<'_>) {
        // `--screen remind` (dev-tools): the reminder whatever the dates say.
        #[cfg(feature = "dev-tools")]
        let remind = self.dev.remind_preset;
        #[cfg(not(feature = "dev-tools"))]
        let remind = false;
        let a = &mut self.a;
        let out = egui::ScrollArea::vertical()
            .auto_shrink(false)
            .show(ui, |ui| {
                screens::settings::check_reminder(ui, a, cx, &mut self.settings, remind);
                // UC-5: the automatic copy not written;
                // (А2): its setting not read.
                if let Some((line, to_setting)) = screens::settings::auto_backup_notice(cx.wallet())
                {
                    // The link inside the notice, one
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
                        crate::components::error_notice(ui, a, &line, None);
                        false
                    };
                    if open {
                        self.settings.section = screens::settings::Section::Backup;
                        cx.go(Screen::Settings);
                    }
                    ui.add_space(6.0);
                }
                screens::overview(
                    ui,
                    a,
                    cx,
                    &mut self.fund_address,
                    &mut self.settings.empty_hint_closed,
                )
            });
        crate::diagnostics::screen_offset(out.state.offset.y);
    }

    /// Over the screen, and what the screens asked for this frame.
    fn after_screens(&mut self, ui: &mut egui::Ui, cx: &mut Ctx<'_>, snapshot: &Snapshot) -> Asked {
        self.dialogs_over(ui, cx);
        // «Cancel» and the link ask for it; Esc without a dialog and the mouse's
        // «back» do the same on a returning screen (R-6).
        let going_back = cx.take_go_back()
            || (back::returning(self.screen) && back::esc_or_mouse_back(ui.ctx()));
        let back_to = cx.back;
        let pay = cx.take_pay();
        self.asked_by_screens(ui, cx, snapshot);
        Asked {
            going_back,
            back_to,
            pay,
            wallet_request: cx.take_wallets(),
        }
    }

    /// "Open "…"" and the address funding over whatever is on screen; a fee and «not now»
    /// chosen on a screen.
    fn dialogs_over(&mut self, ui: &mut egui::Ui, cx: &mut Ctx<'_>) {
        // "Open "…"" over whatever is on screen (Figma 29) — never over the unlock screen.
        if self.vault != Some(VaultState::Locked)
            && let Some(form) = &mut self.switching
            && screens::switch_wallet::switch_dialog(ui, &mut self.a, cx, form)
        {
            self.switching = None;
        }
        // Stage 2 (frame 14): «Check and top up» on Send opens the funding's review
        // (22b) over the screen; signed, the Overview shows its steps (23). On the Overview the
        // dialog is the Overview's own.
        // Drawn from the next frame: in this one the click that asked for it would close it as a
        // click outside.
        // A fee chosen on Send is the wallet's from now on (R-12; saved with it).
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
    }

    /// A contest card, a top-up, a name, the missing keys, a history search asked for by a
    /// screen.
    fn asked_by_screens(&mut self, ui: &egui::Ui, cx: &mut Ctx<'_>, snapshot: &Snapshot) {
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
        // П1 (А-1): the identity list is open — every identity's credits (the core
        // reads them at most once a minute).
        if ui
            .ctx()
            .data_mut(|d| d.remove_temp::<bool>(crate::components::read_all_asked_id()))
            .is_some()
        {
            cx.send(evolite_api::Command::ReadAllCredits);
        }
        // П3: «Top up» from the line «Credits: now › after» in any window that writes.
        if ui
            .ctx()
            .data_mut(|d| d.remove_temp::<bool>(crate::components::top_up_asked_id()))
            .is_some()
        {
            cx.top_up();
        }
        if cx.take_top_up() {
            self.identity.open_top_up();
            // «Top up» of the identity chosen with it (the creation's card).
            if let Some(id) = cx.choosing() {
                self.identity.open_for(id);
            }
        }
        if let Some(name) = cx.take_add_contact()
            && !self.contacts.waiting()
        {
            self.contacts.result = None;
            self.contacts.flow.password.forget();
            self.contacts.adding = Some(screens::contacts::AddContact {
                name,
                ..Default::default()
            });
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
    }

    /// "‹ Back to "…"" while a wallet is being added (Figma 31): back to the one it
    /// started from. Only over Welcome: the onboarding has its own top bar, whose "‹ Back"
    /// goes a step back (to Welcome from the first step), and the two were drawn on each
    /// other.
    fn adding_bar(
        &mut self,
        ui: &egui::Ui,
        snapshot: &Snapshot,
        commands: &mut Vec<Command>,
        go: &mut Option<Screen>,
    ) {
        if !(snapshot.adding_wallet && matches!(self.screen, Screen::Welcome)) {
            return;
        }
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
                    *go = Some(Screen::Welcome);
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

    fn send_commands(&mut self, commands: Vec<Command>) {
        for command in commands {
            #[cfg(all(test, demo_core, feature = "dev-tools"))]
            if matches!(command, Command::FindMyTokens) {
                self.word_replies.token_search_requested = true;
            }
            // `--screen names-offline`: a network that never answers the suggestions.
            #[cfg(feature = "dev-tools")]
            if self.dev.names_offline && matches!(command, Command::SuggestNames { .. }) {
                continue;
            }
            if let Command::ResolveName { name } = &command {
                self.tokens.on_resolving(name);
            }
            self.contacts.track_public_request(&command);
            self.core.send(command);
        }
    }

    /// A wallet added, managed, opened or deleted from the menu.
    fn on_wallet_request(
        &mut self,
        request: Option<WalletRequest>,
        snapshot: &Snapshot,
        go: &mut Option<Screen>,
    ) {
        match request {
            Some(WalletRequest::Add(flow)) => {
                self.core.send(Command::AddWallet);
                self.adding = Some(flow);
                self.wallet_busy = Some((std::time::Instant::now(), WalletBusy::Adding));
                self.adding_back = snapshot
                    .wallets
                    .iter()
                    .find(|w| w.open)
                    .map(|w| w.name.clone());
            }
            Some(WalletRequest::Manage) => {
                self.settings.section = Section::Wallets;
                *go = Some(Screen::Settings);
            }
            Some(WalletRequest::ForgotOther(id)) => {
                self.core.send(Command::SwitchWallet {
                    id: id.clone(),
                    password: None,
                });
                self.forgot_other = Some(id);
            }
            Some(WalletRequest::Open(id)) => {
                self.switching = Some(screens::switch_wallet::SwitchForm::new(id));
            }
            None => {}
        }
    }

    /// A payment asked for by another screen opens Send filled in.
    fn take_payments(&mut self, pay: Option<Pay>, go: &mut Option<Screen>) {
        // "Send" on a contact: the Send screen, from Core, to that name.
        if let Some(to) = self.contacts.pay.take() {
            self.send.replace(screens::send::SendForm {
                recipient: to,
                ..screens::send::SendForm::empty()
            });
            *go = Some(Screen::Send);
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
    }

    /// To the screen asked for, or back.
    fn go_on(
        &mut self,
        ctx: &egui::Context,
        mut go: Option<Screen>,
        going_back: bool,
        back_to: Screen,
        here: back::Here,
    ) {
        if going_back && go.is_none() {
            // Going back is giving the payment up: the form is cleared, as «Cancel» clears it
            // (R-5), whichever way it was asked.
            if self.screen == Screen::Send {
                self.send.replace(screens::send::SendForm::empty());
            }
            go = Some(back_to);
        }
        let Some(screen) = go else {
            return;
        };
        // Entering a returning screen remembers where from (one step, R-4).
        let before = self.back.take();
        self.back = back::back_after(self.screen, screen, before.clone(), here);
        // Send left another way than back — what was left open for the return
        // (a contact's profile, an operation's card) closes; coming back anew finds the list.
        if let Some(given_up) = before
            && self.back.is_none()
            && !going_back
        {
            give_up_return(&mut self.contacts, ctx, given_up.screen);
        }
        if !matches!(screen, Screen::Onboarding(_)) {
            // Leaving the onboarding forgets what was typed there.
            self.onboarding = None;
        }
        if self.screen != screen {
            self.shared_exit = Default::default();
        }
        self.screen = screen;
    }

    /// After the screens: the theme, the journal, the window's protections.
    fn end_frame(
        &mut self,
        ui: &egui::Ui,
        frame: &mut eframe::Frame,
        p: Palette,
        frame_started: std::time::Instant,
    ) {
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
        // What can scroll a screen just opened, to the journal.
        self.watch
            .scroll_input(crate::diagnostics::ScrollInput::of_frame(ui.ctx()));
        self.watch.scroll_offset();
        self.watch.frame(frame_started.elapsed());
        // A screen with the phrase on it keeps the window out of screenshots and recordings
        // from this very frame; the window comes back once no such screen is drawn.
        // Which protocol the window speaks, for the Linux warning (once it is known).
        crate::capture::note_window(frame);
        let hide = crate::capture::take();
        if hide != self.capture_hidden && (crate::capture::apply(frame, hide) || !hide) {
            self.capture_hidden = hide;
        }
        // A password's input scope while a phrase-word or password field has the
        // focus, the default again after (the IME itself follows egui's own request).
        let secret = crate::secret_input::take();
        if secret != self.secret_scope && (crate::secret_input::apply(frame, secret) || !secret) {
            self.secret_scope = secret;
        }
        #[cfg(feature = "dev-tools")]
        self.take_screenshot(&ui.ctx().clone());
    }
}

/// No snapshot yet: the core is starting.
fn connecting(ui: &mut egui::Ui, p: &Palette) {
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
}

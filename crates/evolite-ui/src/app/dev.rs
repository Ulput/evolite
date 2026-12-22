//! The `dev-tools` part of the app: screens opened in a Figma state (`--screen`), the real
//! wallet looked at without changes (`--open`), and the screenshot that ends the run.

use super::App;
use crate::cli::DevLaunch;
use crate::presets::Open;
use crate::screens;
use crate::screens::Screen;
use crate::screens::settings::Section;
use evolite_api::{Command, VaultState};

#[cfg(test)]
pub(super) use evolite_core::scenario::{
    EARLIER_COINJOIN, EARLIER_SHOWN, demo_set_aside_dir, earlier_address, long_identities,
};

#[cfg(test)]
pub(crate) const LONG_IDENTITIES: [&str; 4] = [
    "identities-long",
    "tokens-identities-long",
    "collection-identities-long",
    "workshop-identities-long",
];

/// A preset's Platform address on the network the app runs on: `rest` after its prefix.
fn on_this_network(rest: &str) -> String {
    format!(
        "{}{rest}",
        evolite_api::address::hrp(crate::context::network())
    )
}

/// What the screenshot tools keep between frames.
pub(super) struct DevState {
    /// `--screenshot <file.png>`: save the window after a few frames and quit (for checks on
    /// other systems, where there is no way to capture the window from outside).
    screenshot: Option<String>,
    /// `--zoom`: egui's memory, which keeps the zoom, is not saved for the next run.
    pub(super) zoomed: bool,
    frames: u32,
    /// When the picture is due and whether it was asked for (`--open` waits for the wallet).
    shot_wait: crate::shot::ShotWait,
    started: std::time::Instant,
    /// `--open`: the shot waits for the real wallet (synced, open) and then a few seconds more.
    pub(super) real_shot: bool,
    /// `--open` asked the core to open the vault: the shot waits for it.
    shot_unlock: bool,
    /// `--open`: the screen to show once the vault is open.
    pub(super) shot_screen: Option<Screen>,
    /// Where to continue after creating or unlocking the isolated training vault.
    pub(super) training_screen: Option<Screen>,
    /// `--open activity-card` / `edit-profile`: opened from the real wallet once it is in.
    real_preset: Option<&'static str>,
    /// `--screen elsewhere`: the "open in another window" screen, for screenshots.
    pub(super) show_elsewhere: bool,
    /// `--screen first-run-mode` (UC-1): the very first run — no mode, and the demo's
    /// wallets not counted — so the Welcome asks «What suits you better?».
    pub(super) first_run_preset: bool,
    /// `--screen names-offline` (AC-A4): the network never answers the name
    /// suggestions — their asks do not reach the core.
    pub(super) names_offline: bool,
    /// `--screen forgot`: the unlock screen with "Forgot the password?", though the demo is open.
    pub(super) preset_forgot: bool,
    /// `--screen remind`: Overview with the phrase-check reminder.
    pub(super) remind_preset: bool,
    /// The contest card to open once the snapshot has the identity (`contest-card`, `contest-lost`).
    contest_preset: Option<&'static str>,
    /// `--screen contact-accept` / `contact-resend`: «Accept the request» over the
    /// demo's incoming request, «Send the requests again» over its first contact, once the
    /// snapshot has them.
    contact_preset: Option<&'static str>,
    /// The unlock presets of the wallets' wrong passwords as the core would send them.
    unlock_preset: bool,
    /// The clock the screens read, stopped at the start: a countdown in a screenshot shows
    /// the time its preset names (designer, Q-D5).
    pub(super) frozen_now: Option<chrono::DateTime<chrono::Local>>,
}

/// The demo's second wallet ("Savings").
const DEMO_OTHER: &str = "5e6f7a8b";

impl DevState {
    /// A `--screenshot` run: the picture is taken from the window.
    pub(super) fn shooting(&self) -> bool {
        self.screenshot.is_some()
    }

    #[allow(
        clippy::too_many_lines,
        reason = "kept as one piece when the rule came in; split it when it next changes"
    )]
    pub(super) fn new(
        dev: &DevLaunch,
        screen: Screen,
        scenario: evolite_core::scenario::Scenario,
    ) -> Self {
        let real_preset = ["activity-card", "edit-profile", "contact-profile"]
            .into_iter()
            .find(|name| dev.preset(name) && dev.real_shot);
        Self {
            screenshot: dev.screenshot.clone(),
            zoomed: dev.zoom.is_some(),
            frames: 0,
            shot_wait: Default::default(),
            started: std::time::Instant::now(),
            real_shot: dev.real_shot,
            shot_unlock: false,
            shot_screen: dev.real_shot.then_some(screen),
            training_screen: None,
            real_preset,
            show_elsewhere: dev.opens(Open::Elsewhere),
            first_run_preset: dev.opens(Open::FirstRunMode),
            names_offline: dev.opens(Open::NamesOffline),
            preset_forgot: dev.opens(Open::Forgot),
            remind_preset: dev.opens(Open::Remind),
            contest_preset: if dev.opens(Open::ContestCard) {
                Some("nakamoto-dev")
            } else if dev.opens(Open::ContestLost) {
                Some("bob")
            } else {
                None
            },
            contact_preset: ["contact-accept", "contact-resend"]
                .into_iter()
                .find(|name| dev.preset(name)),
            frozen_now: scenario
                .frozen_now
                .and_then(|now| chrono::DateTime::from_timestamp(now, 0))
                .map(|now| now.with_timezone(&chrono::Local)),
            unlock_preset: matches!(
                scenario.stall,
                Some(evolite_core::scenario::Stall::Pause(_))
            ),
        }
    }
}

impl App {
    /// `--open`: the real wallet is open and synced (or there is no wallet to open), and has
    /// been for `EVOLITE_SHOT_SETTLE` seconds (15 by default) — names, pictures and balances come
    /// in after the sync; at the latest 300 s past that ([`crate::shot::ShotWait`]).
    fn real_ready(&mut self) -> bool {
        let settled = self.snapshot.as_ref().is_some_and(|s| {
            s.sync.stage == evolite_api::SyncStage::Done
                && (s.vault == VaultState::Unlocked || !self.dev.shot_unlock)
        });
        // `EVOLITE_SHOT_SETTLE`: seconds to wait after the sync, for what comes later (the pool).
        let settle = std::env::var("EVOLITE_SHOT_SETTLE")
            .ok()
            .and_then(|s| s.parse::<u64>().ok())
            .unwrap_or(15);
        self.dev.shot_wait.ready(
            settled,
            self.dev.started,
            std::time::Duration::from_secs(settle),
            std::time::Instant::now(),
        )
    }

    pub(super) fn take_screenshot(&mut self, ctx: &egui::Context) {
        let Some(path) = self.dev.screenshot.clone() else {
            return;
        };
        self.dev.frames += 1;
        ctx.request_repaint();
        // The picture first, whatever this frame decides next: a frame that returned before
        // looking lost it, and the app waited for it forever.
        let shot = ctx.input(|i| {
            i.raw.events.iter().find_map(|e| match e {
                egui::Event::Screenshot { image, .. } => Some(image.clone()),
                _ => None,
            })
        });
        if let Some(image) = shot {
            let [w, h] = image.size;
            let rgba: Vec<u8> = image.pixels.iter().flat_map(|c| c.to_array()).collect();
            image::save_buffer(&path, &rgba, w as u32, h as u32, image::ColorType::Rgba8)
                .expect("save screenshot");
            println!("screenshot saved to {path} ({w} x {h})");
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            return;
        }
        // Images (SVG) load asynchronously and the core answers in its own time; NFT pictures
        // are drawn by the renderer, up to several seconds each.
        // With `--open` the pictures start after the sync: a minute from then.
        let drawing_since = if self.dev.real_shot {
            self.dev.shot_wait.since(self.dev.started)
        } else {
            self.dev.started
        };
        let limit = if self.dev.real_shot { 60 } else { 30 };
        let drawing = (self.collection.art.busy() || self.a.avatars.busy())
            && drawing_since.elapsed().as_secs() < limit;
        if self.dev.real_shot && !self.real_ready() {
            return;
        }
        if self.dev.frames >= 40 && !drawing && self.dev.shot_wait.ask(std::time::Instant::now()) {
            ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot(Default::default()));
        }
    }

    /// A new snapshot: `--screen identity-unfinished` gives it a stopped creation, and `--open`
    /// opens what it asked for once the real wallet has it.
    /// B (tests): the pause of a `*-wait` preset over — no wrong passwords, no end —
    /// in the snapshot shown and in the ones to come; the rest of the preset stays.
    #[cfg(test)]
    pub(super) fn end_pause_preset(&mut self) {
        if let Some(now) = &mut self.dev.frozen_now {
            *now += chrono::Duration::minutes(10);
        }
    }

    #[allow(
        clippy::cognitive_complexity,
        reason = "kept as one piece when the rule came in; split it when it next changes"
    )]
    pub(super) fn dev_snapshot(&mut self, ctx: &egui::Context) {
        self.snapshot_identity_and_contacts();
        self.open_real_preset(ctx);
    }

    /// `dev_snapshot`: no identity, one from the pool, contested names, a contest and a contact's
    /// dialog opened.
    fn snapshot_identity_and_contacts(&mut self) {
        if let Some(label) = self.dev.contest_preset
            && let Some(id) = self
                .snapshot
                .as_ref()
                .and_then(|s| s.wallet.as_ref())
                .and_then(|w| w.identity.as_ref())
        {
            self.dev.contest_preset = None;
            self.identity.open_contest(&id.id.clone(), label);
        }
        if let Some(which) = self.dev.contact_preset
            && let Some(w) = self.snapshot.as_ref().and_then(|s| s.wallet.as_ref())
        {
            use evolite_api::ContactState;
            let first = |state: ContactState| {
                w.contacts
                    .iter()
                    .find(|c| c.state == state)
                    .map(|c| c.identity_id.clone())
            };
            let opened = if which == "contact-accept" {
                first(ContactState::Incoming).map(|id| self.contacts.accepting = Some(id))
            } else {
                first(ContactState::Established).map(|id| {
                    self.contacts.resend =
                        Some(screens::identity::resend::ResendWindow::new(Some(id)));
                })
            };
            if opened.is_some() {
                self.dev.contact_preset = None;
            }
        }
    }

    /// `--open activity-card`, `edit-profile` and `contact-profile`: the newest operation's card,
    /// the profile form of the shown identity and the first contact's profile, as a click opens
    /// them, once the real wallet has them.
    fn open_real_preset(&mut self, ctx: &egui::Context) {
        let Some(wallet) = self.snapshot.as_ref().and_then(|s| s.wallet.as_ref()) else {
            return;
        };
        match self.dev.real_preset {
            Some("activity-card") if !wallet.activity.is_empty() => {
                screens::open_card(ctx, wallet.activity[0].id);
            }
            Some("contact-profile") if !wallet.contacts.is_empty() => {
                self.contacts.profile = Some(wallet.contacts[0].identity_id.clone());
            }
            Some("edit-profile") if wallet.identity.is_some() => {
                let profile = wallet.identity.as_ref().and_then(|i| i.profile.as_ref());
                self.identity.editing = Some(screens::identity::ProfileForm::from(profile));
            }
            _ => return,
        }
        self.dev.real_preset = None;
    }

    /// `--screen <name>`: the screen's forms and dialogs in their Figma state, before the
    /// settings saved in the data folder are read (`--open` reads them too).
    #[allow(
        clippy::cognitive_complexity,
        reason = "kept as one piece when the rule came in; split it when it next changes"
    )]
    pub(super) fn apply_presets(&mut self, ctx: &egui::Context, dev: &DevLaunch, demo: bool) {
        self.preset_mode_and_requests(dev);
        self.preset_history_filters(ctx, dev);
        self.preset_history_cards(ctx, dev);
        self.preset_history_notes(ctx, dev);
        self.preset_send_confirm(dev);
        if demo {
            self.shared_exit.demo_exit = dev.preset("masternode-share-exit");
            self.preset_send_form(dev);
            self.preset_send_from_address(dev);
            self.preset_send_coins(dev);
            self.preset_send_lookalike_and_fiat(dev);
            self.preset_receive(dev);
            self.preset_send_sources(dev);
        }
        self.preset_send_qr_menu(dev);
        self.preset_edit_profile(dev);
        self.preset_top_up(dev);
        self.preset_fund_address(dev);
        self.preset_names(dev);
        self.preset_give_up(dev);
        self.preset_create_identity_pool(dev);
        self.preset_contacts(dev);
        self.preset_pool(dev);
        self.preset_tokens_send_claim_buy(dev);
        self.preset_tokens_issuer(dev);
        self.preset_tokens_add(dev);
        self.preset_network(dev);
        self.preset_identity_keys(dev);
        self.preset_masternodes(dev);
        self.preset_voting(dev);
        if let Some(name) = dev.preset.as_deref()
            && (name == "budget" || name.starts_with("budget-"))
        {
            self.budget.preset(name);
        }
        self.preset_collection(dev);
        let report = dev.opens(Open::Report) || dev.opens(Open::ReportLetter);
        self.preset_settings_section(dev, report);
        self.preset_workshop_on(dev);
        self.preset_workshop_model(dev);
        self.preset_workshop_series(dev);
        self.preset_workshop_review_and_collection(dev);
        self.preset_create_identity(dev);
        self.preset_settings_dialogs(dev, report);
        self.preset_wallets(dev);
    }

    /// `apply_presets`: the mode's question, the Advanced-only screens, an app link and App
    /// Connect's requests.
    fn preset_mode_and_requests(&mut self, dev: &DevLaunch) {
        let preset = |name: &str| dev.preset(name);
        // UC-1: a screen of the mockups is drawn as after the first run's question;
        // `--screen first-run-mode` shows the question (and `--demo` alone asks, as a first run).
        if dev.preset.is_some() && !dev.opens(Open::FirstRunMode) {
            self.settings.set("mode-asked", true);
        }
        // The question shows as on a first run: no mode saved in the data folder either.
        if dev.opens(Open::FirstRunMode) {
            self.settings.as_first_run();
            self.networks.other_wallets = 0;
        }
        // The screens of what only Advanced shows open in Advanced.
        let advanced_only = [
            "identity-keys",
            "identity-key-shown",
            "identity-keys-no-encryption",
            "key-disable",
            "own-node",
            "resync",
            "send-from-address",
            "address-withdraw-warning",
            "address-withdraw-foreign",
            "address-top-up",
            "address-top-up-foreign",
            "address-confirm",
            // The proposal's Overview with the Platform address tile (the customer, 2026-11-29).
            "overview-advanced",
        ];
        let advanced_scenario = dev
            .scenario()
            .is_some_and(|scenario| scenario.opens_advanced());
        if advanced_scenario || advanced_only.into_iter().any(preset) {
            self.settings.set("advanced", true);
        }
        if let Some(link) = dev.example_link.filter(|_| !dev.real_shot) {
            self.core.send(Command::OpenAppLink {
                text: link.into(),
                ask: None,
            });
        }
        // Round 4: the request at its end (A1b), and the list's dialogs (R1, D1, D2)
        // or its disconnected part (L2).
        self.requests.body_to_end = dev.opens(Open::ConnectLimits) || dev.opens(Open::ConnectRenew);
        self.requests.preset = [
            ("apps-renew", "renew"),
            ("apps-disconnect", "disconnect"),
            ("apps-remove", "remove"),
            ("apps-disconnected", "to-end"),
        ]
        .into_iter()
        .find(|(name, _)| preset(name))
        .map(|(_, what)| what);
    }

    /// `apply_presets`: History's filters, layers and the days of mixing.
    fn preset_history_filters(&mut self, ctx: &egui::Context, dev: &DevLaunch) {
        let real_shot = dev.real_shot;
        // `--screen activity-card`: History with an operation's card open (24).
        if dev.opens(Open::ActivityCard) && !real_shot {
            screens::open_card(ctx, 3);
        }
        // `--screen activity-filters`: History with «Filters» open on «In» and «30 days»;
        // `activity-filters-empty`: «Pending» and «Names», which leave nothing.
        if dev.opens(Open::ActivityFilters) {
            let f = &mut self.history.filters;
            f.flow = Some(evolite_api::Flow::In);
            f.period = screens::activity_filters::Period::Days(30);
            self.history.open = true;
        }
        // History on «Apps» and «Identity»: sign-ins, disconnects, what apps spent and
        // tokens sent.
        if dev.opens(Open::ActivityApps) {
            self.history.filters.kinds =
                screens::activity_filters::kind::APPS | screens::activity_filters::kind::IDENTITY;
        }
        // H1: History on «Mixed».
        // T-1: History on «Tokens» (the designer's H1).
        if dev.opens(Open::ActivityTokens) {
            self.history.filters.layer = screens::activity_filters::TOKENS_LAYER;
        }
        if dev.opens(Open::ActivityMixed) {
            self.history.filters.layer = 2;
        }
        // Yesterday's day of mixing open (A2), and its collateral's card opened from
        // it, «Back» in it (UC-3).
        if dev.opens(Open::ActivityMixingDay) || dev.opens(Open::ActivityMixingCard) {
            let today = chrono::Local::now().date_naive();
            screens::activity_mixing::open_day(ctx, today.pred_opt());
        }
        if dev.opens(Open::OverviewMixing) {
            screens::show_latest(ctx);
        }
        if dev.opens(Open::ActivityMixingCard) {
            screens::open_card(ctx, evolite_core::scenario::mixing::EXAMPLE_IDS + 5);
        }
        if dev.opens(Open::ActivityFiltersEmpty) {
            let f = &mut self.history.filters;
            f.status = Some(screens::activity_filters::Status::Pending);
            f.kinds = screens::activity_filters::kind::NAMES;
        }
    }

    /// `apply_presets`: an operation's card opened in History.
    fn preset_history_cards(&mut self, ctx: &egui::Context, dev: &DevLaunch) {
        let real_shot = dev.real_shot;
        let preset = |name: &str| dev.preset(name);
        // A transfer between own addresses (mockup 01) and a payment in.
        if dev.opens(Open::ActivityCardSelf) && !real_shot {
            screens::open_card(ctx, 17);
        }
        if dev.opens(Open::ActivityCardReceived) && !real_shot {
            screens::open_card(ctx, 8);
        }
        // A card with the rate kept (frame 7) and one without (frame 8).
        if dev.opens(Open::ActivityCardFiat) && !real_shot {
            screens::open_card(ctx, 2);
        }
        if dev.opens(Open::ActivityCardFiatOld) && !real_shot {
            screens::open_card(ctx, 3);
        }
        // The demo's Platform lines (mockups 03-08).
        for (name, line) in [
            ("activity-card-name", 13),
            ("activity-card-withdrawal-waiting", 18),
            ("activity-card-withdrawal-paid", 12),
            ("activity-card-payout", 19),
            ("activity-card-lock-not-added", 20),
            ("activity-card-shield", 6),
            ("activity-card-old", 14),
            ("activity-card-stuck", 3),
            ("activity-card-pool-sent", 21),
            ("activity-card-pool-received", 22),
            ("activity-card-top-up", 4),
            ("activity-card-long-title", 14),
            ("activity-card-lock-used", 23),
            ("activity-card-lock-partly", 24),
            ("activity-card-lock-not-received", 25),
            ("activity-card-lock-unknown", 10),
        ] {
            if preset(name) && !real_shot {
                screens::open_card(ctx, line);
            }
        }
    }

    /// `apply_presets`: the notes and tax categories in History and an operation's card.
    fn preset_history_notes(&mut self, ctx: &egui::Context, dev: &DevLaunch) {
        let real_shot = dev.real_shot;
        let preset = |name: &str| dev.preset(name);
        // The notes in History and in an operation's card (Figma 05, 24; the designer's
        // frames 2, 4-7). The demo's note is the core's example, in the interface's language.
        if !real_shot {
            let note = crate::i18n::t_in(
                crate::i18n::current(),
                tr!("For the logo design · invoice no. 14 of 30 October"),
            );
            let edited = dev.opens(Open::ActivityCardNoteEdit);
            let failed = dev.opens(Open::ActivityCardNoteError);
            if dev.opens(Open::ActivityCardNote) || edited || failed {
                screens::open_card(ctx, 3);
            }
            if dev.opens(Open::ActivityCardAddNote) {
                screens::open_card(ctx, 2);
            }
            if edited {
                screens::activity::edit_note(ctx, "demo:3", &note);
            }
            if failed {
                screens::activity::note_failed_example(ctx, "demo:3", &note);
            }
            // The tax category switched to a transfer on a payment out (frames 02,
            // 04) and in (frame 03), its window open, and a change the core refused.
            for (name, line) in [
                ("activity-card-tax-transfer", 3),
                ("activity-card-tax-explainer", 3),
                ("activity-card-tax-received", 8),
            ] {
                if preset(name) {
                    screens::open_card(ctx, line);
                    self.core.send(Command::SetTaxTransfer {
                        key: format!("demo:{line}"),
                        transfer: true,
                        default_transfer: false,
                    });
                }
            }
            if dev.opens(Open::ActivityCardTaxExplainer) {
                screens::activity_tax::open_explainer(ctx);
            }
            if dev.opens(Open::ActivityCardTaxError) {
                screens::open_card(ctx, 3);
                screens::activity_tax::tax_failed_example(ctx, "demo:3", true);
            }
            // A word of the demo's note.
            if dev.opens(Open::ActivitySearchNote) {
                self.history.query =
                    crate::i18n::t_in(crate::i18n::current(), tr!("logo")).into_owned();
            }
        }
    }

    /// `apply_presets`: Send's last look asked for, and the payment to three.
    fn preset_send_confirm(&mut self, dev: &DevLaunch) {
        // `--screen send-confirm`: the last look asks where the payment goes, as a click does.
        if dev.opens(Open::SendConfirm)
            || dev.opens(Open::SendConfirmNote)
            || dev.opens(Open::SendConfirmLink)
            || dev.opens(Open::SendConfirmWait)
        {
            self.core.send(Command::PreviewPayment {
                to: "@alice".into(),
            });
        }
        // `--Screen send-many-confirm` — the last look of a payment to three (two
        // addresses and a contact), with the advanced features on.
        if dev.opens(Open::SendManyConfirm) {
            self.settings.set("advanced", true);
            let row = |to: &str, amount: &str| crate::screens::send::many::Row {
                to: to.into(),
                amount: amount.into(),
                all: false,
            };
            let rows = vec![
                row("yXdxCB2vAX6wPHeaQqyB6XJT9eSZGJx3qB", "0.1"),
                row("@alice", "0.2"),
                row("yMXp7gU4uQ4mVQ4V1V3H6cPCXxWfNrsW3d", "0.3"),
            ];
            for r in &rows {
                self.core.send(Command::PreviewPayment { to: r.to.clone() });
            }
            self.send.many = Some(crate::screens::send::many::Many {
                rows,
                ..Default::default()
            });
            // Demo presets audit: as «+ Recipient» does, the one recipient and amount went into
            // the rows — the form behind the window said «To @alice · 0.25» of the one payment.
            self.send.recipient.clear();
            self.send.amount.clear();
            self.send.suggested = None;
            self.send.confirming = true;
        }
    }

    /// `apply_presets`, demo: the last look opened, a payment just sent, a QR's link, a note and
    /// the recipient.
    fn preset_send_form(&mut self, dev: &DevLaunch) {
        // `--screen send-confirm` opens the last look before signing.
        self.send.confirming = dev.opens(Open::SendManyConfirm)
            || dev.opens(Open::SendConfirm)
            || dev.opens(Open::SendConfirmNote)
            || dev.opens(Open::SendConfirmLink)
            || dev.opens(Open::SendConfirmWait);
        // `--screen send-done` (S4): just after a payment — the form cleared, the
        // network's answer on it, «Done» in place of «Check and send».
        if dev.opens(Open::SendDone) {
            self.send.recipient.clear();
            self.send.amount.clear();
            self.send.result = Some(Ok(evolite_api::SentPayment {
                txid: "4f1c9e2b7a5d3086c1e4f7a2b9d0c3e6f8a1b4d7c0e3f6a9b2c5d8e1f4a7b0c3".into(),
                amount: 25_000_000,
                fee: 227,
                relayed: true,
            }));
        }
        // What a QR leaves in the form (Figma 02, 04, 09).
        const LINK: &str = "dash:yXk3Tq9mD8vJw2RfL6pN4sB7cH1eZ5aG9f?amount=0.25&label=Invoice%2014";
        if dev.opens(Open::SendQrFilled) {
            self.send.take_link(LINK);
            // The frame sets how amounts are written after this: shown as the example is.
            self.send.suggested = crate::format::parse_amount(&self.send.amount);
        } else if dev.opens(Open::SendConfirmLink) {
            self.send
                .take_link("dash:yXk3Tq9mD8vJw2RfL6pN4sB7cH1eZ5aG9f?user=alice&label=Invoice%2014");
        } else if dev.opens(Open::SendQrError) {
            self.send.recipient.clear();
            self.send.take_scan(&crate::qr_scan::Scanned::NoQr);
        }
        // `--screen send-note`, `send-confirm-note`: a note typed (Figma 03); `send-note-limit`:
        // more pasted than a note holds, cut and said so (the designer's frame 8).
        if dev.opens(Open::SendNote) || dev.opens(Open::SendConfirmNote) {
            self.send.type_note(&crate::i18n::t_in(
                crate::i18n::current(),
                tr!("For the logo design"),
            ));
        } else if dev.opens(Open::SendNoteLimit) {
            let long = crate::i18n::t_in(
                crate::i18n::current(),
                tr!(
                    "For the logo, business cards and letterhead design: invoice no. 14 of 30 October, the second stage under contract no. 7, the advance received, the rest by 15 November"
                ),
            );
            self.send.type_note(&format!("{long} {long}"));
        }
        // `--screen send-contact`: a name that is not a contact yet (21).
        // `--screen send-book`: nothing typed yet, the address book offered.
        if dev.opens(Open::SendContact) {
            self.send.recipient = "@carol".into();
        } else if dev.opens(Open::SendBook) || dev.opens(Open::NamesOffline) {
            self.send.recipient.clear();
        }
    }

    /// `apply_presets`, demo: paying from the Platform addresses and Core to a Platform address.
    fn preset_send_from_address(&mut self, dev: &DevLaunch) {
        let preset = |name: &str| dev.preset(name);
        // Paying from the Platform addresses: a transfer, a withdrawal costing much of
        // its amount, one to a foreign Core address, a top-up of the identity, the last look.
        let theirs = on_this_network("qqmz8fh2wl5c9u4hyrq3m4n0t7k2vx6s4u6aznp");
        let from_address = [
            ("send-from-address", theirs.as_str(), 5_000_000),
            ("address-confirm", theirs.as_str(), 5_000_000),
            (
                "address-withdraw-warning",
                "yXk3Tq9mD8vJw2RfL6pN4sB7cH1eZ5aG9f2c",
                2_000_000,
            ),
            (
                "address-withdraw-foreign",
                "yMrDQWqicXKL8xdJg23oYVVqKNtm5AwvXQ",
                2_000_000,
            ),
            ("address-top-up", "@satoshi", 1_000_000),
            ("address-top-up-foreign", "@alice", 1_000_000),
        ];
        if let Some((name, to, amount)) = from_address.into_iter().find(|(n, ..)| preset(n)) {
            self.send.replace(screens::send::SendForm::paying(
                evolite_api::Source::PlatformAddress,
                to.into(),
            ));
            self.send.amount = crate::format::input_text(amount);
            self.send.suggested = Some(amount);
            self.send.confirming = name == "address-confirm";
        }
        // Core to someone else's Platform address (frame 15): the way there from elsewhere.
        if dev.opens(Open::CoreToPlatformAddress) {
            self.send.recipient = on_this_network("qqmz8fh2wl5c9u4hyrq3m4n0t7k2vx6s4u6aznp");
        }
        // Stage 2 (frame 14): Core to the wallet's own Platform address — a top-up of it.
        if dev.opens(Open::SendFundOwn) {
            self.send.recipient = on_this_network("qq7x4m9n2r8v5k3j6h0w4p2s8d5f7g9l3c0zq");
            self.send.amount = crate::format::input_text(10_000_000);
        }
    }

    /// `apply_presets`, demo: «Coins» on Send and its dialog over the demo's coins.
    fn preset_send_coins(&mut self, dev: &DevLaunch) {
        let preset = |name: &str| dev.preset(name);
        // «Coins» on Send (F1–F3, P1) and its dialog (CC1–CC4), over the demo's
        // coins (`evolite_core::demo_coins::demo_coins`: n-th coin `<n repeated>:<n % 3>`).
        let coin = |n: u8| format!("{}:{}", format!("{n:02x}").repeat(32), n % 3);
        let coins_preset = [
            ("send-coins", &[][..], 0, false),
            ("send-coins-chosen", &[5u8, 6, 7][..], 12_000_000, false),
            ("send-coins-name", &[][..], 5_000_000, false),
            ("send-coins-confirm", &[5u8, 6, 7][..], 12_000_000, false),
            // The tallest last look — coins, the password, a look-alike address.
            ("send-confirm-tall", &[5u8, 6, 7][..], 12_000_000, false),
            ("coins-manual", &[4u8, 5][..], 5_000_000, true),
            ("coins-auto", &[][..], 5_000_000, true),
            ("coins-not-enough", &[6u8, 7][..], 20_000_000, true),
            ("coins-spent", &[6u8, 9][..], 5_000_000, true),
            // CC-M1, CC-M2: a coin not fully mixed alone, and with an ordinary one.
            ("coins-mixed", &[10u8][..], 500_000, true),
            ("coins-mixed-refused", &[4u8, 10][..], 500_000, true),
            // (Г): over 300 coins (`many_coins`), the chosen ones below.
            ("coins-many", &[][..], 50_000_000, true),
            ("send-coins-many", &[][..], 50_000_000, false),
            ("coins-collateral", &[][..], 0, true),
            ("send-collateral", &[][..], 0, false),
        ];
        if let Some((name, chosen, amount, dialog)) =
            coins_preset.into_iter().find(|(n, ..)| preset(n))
        {
            self.send.recipient = if name == "send-coins-name" {
                "@alice".into()
            } else if name == "send-confirm-tall" {
                self.core.send(Command::PreviewPayment {
                    to: LOOKALIKE.into(),
                });
                LOOKALIKE.into()
            } else {
                "yXk3Tq9mD8vJw2RfL6pN4sB7cH1eZ5aG9f".into()
            };
            // As a suggestion, so the field writes it in the screen's number format (the
            // preset runs before the language's marks are set).
            self.send.suggested = (amount > 0).then_some(amount);
            self.send.amount = if amount > 0 {
                crate::format::input_text(amount)
            } else {
                String::new()
            };
            let mut set: std::collections::BTreeSet<String> =
                chosen.iter().map(|n| coin(*n)).collect();
            if matches!(name, "coins-many" | "send-coins-many") {
                // 40 ordinary ones, over many addresses.
                set = (0..40)
                    .map(evolite_core::demo_coins::many_coin_outpoint)
                    .collect();
            }
            if dialog {
                self.send.coins.dialog = true;
                self.send.coins.manual = name != "coins-auto";
                self.send.coins.reveal_group = true;
                self.send.coins.ticked = set;
            } else {
                self.send.coins.chosen = set;
            }
            self.send.confirming = matches!(name, "send-coins-confirm" | "send-confirm-tall");
            self.core.send(self.send.coins.ask_again());
        }
    }

    /// `apply_presets`, demo: a look-alike address's last look and an amount typed in the currency.
    fn preset_send_lookalike_and_fiat(&mut self, dev: &DevLaunch) {
        // (ADR2): the last look of a payment to an address only like the
        // address book's «Workshop rent» — characters 9–11 differ.
        if dev.opens(Open::SendLookalike) {
            self.send.recipient = LOOKALIKE.into();
            // As a suggestion, so the field writes it in the screen's number format.
            self.send.amount = crate::format::input_text(1_000_000);
            self.send.suggested = Some(1_000_000);
            self.send.confirming = true;
            self.core.send(Command::PreviewPayment {
                to: LOOKALIKE.into(),
            });
        }
        // 25 USD typed (frame 1), its last look (frame 4), an old rate (frame 3).
        if dev.opens(Open::SendFiat)
            || dev.opens(Open::SendFiatConfirm)
            || dev.opens(Open::SendFiatStale)
        {
            self.send.recipient = "yXk3Tq9mD8vJw2RfL6pN4sB7cH1eZ5aG9f".into();
            self.send.in_currency = true;
            self.send.fiat = "25".into();
            self.send.fiat_typed = true;
            self.send.amount.clear();
            self.send.suggested = None;
            self.send.confirming = dev.opens(Open::SendFiatConfirm);
            if dev.opens(Open::SendFiatStale) {
                self.send.amount = crate::format::input_text(25_000_000);
            }
        }
    }

    /// `apply_presets`, demo: Receive's earlier addresses, their search and an amount in the
    /// currency.
    fn preset_receive(&mut self, dev: &DevLaunch) {
        let preset = |name: &str| dev.preset(name);
        // Step 0: the whole list, a search that finds (A3: an address's end) and
        // one that does not.
        let search = [
            ("receive-earlier-all", ""),
            ("receive-earlier-search", "9f2c"),
            ("receive-earlier-none", "zzzz"),
        ]
        .into_iter()
        .find(|(name, _)| preset(name));
        self.receive.scroll_to_end = dev.opens(Open::ReceiveEarlier).then_some(0.0);
        if let Some((_, typed)) = search {
            self.receive.earlier = Some(screens::receive::EarlierList {
                search: typed.into(),
                ..Default::default()
            });
        }
        if dev.opens(Open::ReceiveFiat) {
            self.receive.in_currency = true;
            self.receive.fiat = "25".into();
        }
    }

    /// `apply_presets`, demo: paying from Core with a part not to sign for, from «Mixed» and from
    /// the pool.
    fn preset_send_sources(&mut self, dev: &DevLaunch) {
        let preset = |name: &str| dev.preset(name);
        // S1: from «Mixed» to an address; the demo's two 0.100001 coins pay it with an
        // excess under 0.001 DASH and 1 %, shown in the summary.
        // From Core with a part not to sign for; `-short` asks for the whole balance less
        // the fee, more than can be spent.
        if dev.opens(Open::SendUnsignable) || dev.opens(Open::SendUnsignableShort) {
            self.send.pick(evolite_api::Source::Core);
            self.send.recipient = "yXk3Tq9mD8vJw2RfL6pN4sB7cH1eZ5aG9f".into();
            let amount = if dev.opens(Open::SendUnsignableShort) {
                841_199_000
            } else {
                10_000_000
            };
            self.send.suggested = Some(amount);
            self.send.amount = crate::format::input_text(amount);
        }
        if dev.opens(Open::SendMixed) {
            self.send.pick(evolite_api::Source::Mixed);
            self.send.recipient = "yXk3Tq9mD8vJw2RfL6pN4sB7cH1eZ5aG9f".into();
            self.send.suggested = Some(19_990_000);
            self.send.amount = crate::format::input_text(19_990_000);
        }
        // The rest of 's frames: S2 to a name, S3 an excess over 0.01 DASH, and the
        // last look — P1 a small excess, P2 one to agree to (the password asked), P2b the core
        // found another, P4 the core refused.
        let mixed_presets = [
            // A name not a contact yet (bob's request came in, not answered).
            ("send-mixed-name", "@bob", 19_990_000, false),
            ("send-mixed-refused", "", 15_000_000, false),
            ("send-mixed-confirm", "", 19_990_000, true),
            ("send-mixed-agree", "", 19_500_000, true),
            ("send-mixed-changed", "", 19_500_000, true),
            ("send-mixed-refused-confirm", "", 15_000_000, true),
        ];
        if let Some((name, to, amount, confirming)) =
            mixed_presets.into_iter().find(|(n, ..)| preset(n))
        {
            self.send.pick(evolite_api::Source::Mixed);
            self.send.recipient = if to.is_empty() {
                "yXk3Tq9mD8vJw2RfL6pN4sB7cH1eZ5aG9f".into()
            } else {
                to.into()
            };
            self.send.suggested = Some(amount);
            self.send.amount = crate::format::input_text(amount);
            self.send.confirming = confirming;
            if name == "send-mixed-changed" {
                // As after the core's answer to a payment with another excess agreed.
                self.send.mixed.changed = Some(499_860);
            }
        }
        // `--screen send-pool-unread` / `send-pool-unknown`: from the pool, to an address: the card,
        // the line under the row, «Left» and the button.
        if dev.opens(Open::SendPoolUnread) || dev.opens(Open::SendPoolUnknown) {
            self.send.pick(evolite_api::Source::Pool);
            self.send.recipient = "yXk3Tq9mD8vJw2RfL6pN4sB7cH1eZ5aG9f".into();
        }
    }

    /// `apply_presets`: «To»'s QR menu open.
    fn preset_send_qr_menu(&mut self, dev: &DevLaunch) {
        // `--screen send-qr-menu` (`--open send-qr-menu` over the real wallet): «To»'s QR menu
        // open, «From the clipboard» active — not the clipboard's own answer, so that the shot
        // is the same on every machine. Nothing is read until an item is chosen.
        if dev.opens(Open::SendQrMenu) {
            self.send.scanner.menu = true;
            self.send.scanner.clip_picture = Some(true);
        }
    }

    /// `apply_presets`: the profile form over Identity.
    fn preset_edit_profile(&mut self, dev: &DevLaunch) {
        let real_shot = dev.real_shot;
        // `--screen edit-profile` opens 23 over Identity; `edit-profile-imgur-page` with a link
        // to an Imgur album in it (frame AV2).
        let imgur_page = dev.opens(Open::EditProfileImgurPage);
        if (dev.opens(Open::EditProfile) || dev.opens(Open::EditProfilePassword) || imgur_page)
            && !real_shot
        {
            self.identity.editing = Some(screens::identity::ProfileForm {
                display: "Satoshi Nakamoto".into(),
                about: tr!("I write about Dash Platform and collect generative NFTs. Pay through a DashPay contact — that way each payment goes to a new address.").into(),
                avatar_url: if imgur_page {
                    "https://imgur.com/a/Xq3b9Tz"
                } else {
                    "https://ipfs.io/ipfs/bafybeigdyrz/satoshi.png"
                }
                .into(),
                ..Default::default()
            });
        }
    }

    /// `apply_presets`: «Top up the identity» and its sources.
    fn preset_top_up(&mut self, dev: &DevLaunch) {
        let real_shot = dev.real_shot;
        // `--screen top-up` opens "Top up the identity" over Identity.
        // `--screen top-up-bad-amount`: with «1,234.56» typed, the line under the field.
        // `--screen top-up-many-coins` / `top-up-not-final` (SPV Б2, item 3): 0.011 and 0.1 DASH
        // the coins cannot lock.
        let lock_coins = dev.opens(Open::TopUpManyCoins) || dev.opens(Open::TopUpNotFinal);
        // UC-7: `top-up-pool` opens by the order (the pool first), `top-up-mixed` from
        // fully mixed coins with 0.05 typed and the coins' plan put in (the demo answers «not
        // enough»); the frames before them are Core's.
        let private = dev.opens(Open::TopUpPool) || dev.opens(Open::TopUpMixed);
        self.identity.top_up =
            (dev.opens(Open::TopUp) || dev.opens(Open::TopUpBadAmount) || lock_coins || private)
                .then(|| {
                    let mut form = screens::identity::TopUpForm::default();
                    if !private {
                        form.from = Some(screens::identity::TopUpFrom::Core);
                    }
                    if dev.opens(Open::TopUpMixed) {
                        form.from = Some(screens::identity::TopUpFrom::Mixed);
                        form.amount = crate::format::input_text(5_000_000);
                        form.suggested = Some(5_000_000);
                        form.mixed.set(
                            evolite_api::MixedTo::TopUp,
                            5_000_000,
                            Ok(evolite_api::MixedLockQuote {
                                amount: 5_000_000,
                                nominal: 10_000_000,
                                exact: false,
                                excess: 5_000_000,
                                confirm: true,
                                coins: 1,
                                fee: 2_260,
                                exactly: Some(3_000_000),
                            }),
                        );
                    } else if dev.opens(Open::TopUpBadAmount) {
                        form.amount = "1,234.56".into();
                    } else if lock_coins {
                        let amount = if dev.opens(Open::TopUpManyCoins) {
                            1_100_000
                        } else {
                            10_000_000
                        };
                        form.amount = crate::format::input_text(amount);
                        form.suggested = Some(amount);
                    } else if !real_shot {
                        // The demo frame opens with a typed amount. The real form starts empty.
                        form.amount = crate::format::input_text(10_000_000);
                        form.suggested = Some(10_000_000);
                    }
                    form
                });
    }

    /// `apply_presets`: the funding of the Platform address, frame by frame.
    fn preset_fund_address(&mut self, dev: &DevLaunch) {
        // Stage 2: the funding of the Platform address frame by frame (22–25).
        if dev.opens(Open::FundAddress) || dev.opens(Open::FundAddressReview) {
            // The frames with an amount (22, 22b): 0.1 DASH, put in as the person would type it.
            // The form itself opens empty (frame F1).
            self.fund_address.form = Some(screens::fund_address::FundForm {
                amount: crate::format::input_text(10_000_000),
                suggested: Some(10_000_000),
                review: dev.opens(Open::FundAddressReview),
            });
        }
        if dev.opens(Open::FundAddressSteps) {
            self.fund_address
                .flow
                .set_stage(crate::components::spend_flow::Stage::Waiting {
                    ask: 0,
                    signed: 10_000_000,
                });
            self.fund_address.steps_open = true;
        }
        self.fund_address.resume_open =
            dev.opens(Open::FundAddressResume) || dev.opens(Open::FundAddressRecovered);
        if dev.opens(Open::FundAddressDone) {
            self.fund_address
                .flow
                .set_stage(crate::components::spend_flow::Stage::Answered {
                    signed: 10_000_000,
                    result: Ok(()),
                });
        }
    }

    /// `apply_presets`: «Give up the name» — the contested @satoshi (nothing chosen, closing
    /// chosen, its own step, not enough credits) and the ordinary @satoshi-workshop-notes
    /// (freeing chosen, reading the choices, a failed read, done, an unclear answer).
    fn preset_give_up(&mut self, dev: &DevLaunch) {
        use screens::identity::give_up::{GiveUpWindow, Step, Way};
        let choices =
            |can_free, next_primary: Option<&str>, last_name| evolite_api::GiveUpChoices {
                document_id: "6voHRaoiPcfmMhbqCA9dixH98xcgPQ9UEcuaXjpVu3LD".into(),
                can_free,
                can_close: true,
                next_primary: next_primary.map(str::to_owned),
                last_name,
                fee: None,
            };
        let contested = |way| Step::Choose {
            choices: choices(false, Some("satoshi-workshop-notes"), false),
            way,
            understood: false,
        };
        let free = |way| Step::Choose {
            choices: choices(true, None, false),
            way,
            understood: false,
        };
        let (label, step) = if dev.opens(Open::GiveUp) {
            ("satoshi", contested(None))
        } else if dev.opens(Open::GiveUpClose) {
            ("satoshi", contested(Some(Way::Close)))
        } else if dev.opens(Open::GiveUpConfirm) {
            (
                "satoshi",
                Step::ConfirmClose(choices(false, Some("satoshi-workshop-notes"), false)),
            )
        } else if dev.opens(Open::GiveUpFree) {
            ("satoshi-workshop-notes", free(Some(Way::Free)))
        } else if dev.opens(Open::GiveUpReading) {
            ("satoshi-workshop-notes", Step::Reading)
        } else if dev.opens(Open::GiveUpReadFailed) {
            (
                "satoshi-workshop-notes",
                Step::ReadFailed(evolite_api::CoreError::Failed(
                    "the node did not answer in time".into(),
                )),
            )
        } else if dev.opens(Open::GiveUpTopUp) {
            ("satoshi-workshop-notes", free(Some(Way::Free)))
        } else if dev.opens(Open::GiveUpDone) {
            ("satoshi-workshop-notes", free(Some(Way::Free)))
        } else if dev.opens(Open::GiveUpUnclear) {
            ("satoshi-workshop-notes", free(Some(Way::Free)))
        } else {
            return;
        };
        let mut win = GiveUpWindow::at(label, step);
        if dev.opens(Open::GiveUpDone) {
            win.flow
                .set_stage(crate::components::spend_flow::Stage::Answered {
                    signed: (),
                    result: Ok(()),
                });
        } else if dev.opens(Open::GiveUpUnclear) {
            win.flow
                .set_stage(crate::components::spend_flow::Stage::Answered {
                    signed: (),
                    result: Err(evolite_api::CoreError::Unclear),
                });
        }
        self.identity.give_up = Some(win);
    }

    /// `apply_presets`: «Add a name», a contested name, its review and the request sent.
    fn preset_names(&mut self, dev: &DevLaunch) {
        // `--screen add-name` opens "Add a name" with a name being checked.
        self.identity.adding_name = dev
            .opens(Open::AddName)
            .then(|| screens::identity::NameForm {
                name: "satoshi-nakamoto-2026".into(),
                ..Default::default()
            });
        // «Add a name» on a contested name (N1), its review (N2), the fund risen
        // since (R-2), and the request sent (N3).
        if dev.opens(Open::AddNameContested) {
            self.identity.adding_name = Some(screens::identity::NameForm {
                name: "sam".into(),
                ..Default::default()
            });
        }
        if dev.opens(Open::AddNameReview)
            || dev.opens(Open::AddNameSent)
            || dev.opens(Open::AddNameFundRose)
        {
            let now = chrono::Local::now().timestamp();
            let fund = 10_000_000;
            self.identity.adding_name = Some(screens::identity::NameForm {
                name: "sam".into(),
                asked: "sam".into(),
                check: Some(Ok(evolite_api::NameCheck::NeedsVote)),
                result: dev.opens(Open::AddNameSent).then_some(Ok(())),
                review: Some(screens::identity::Review {
                    fund: if dev.opens(Open::AddNameFundRose) {
                        2 * fund
                    } else {
                        fund
                    },
                    was: dev.opens(Open::AddNameFundRose).then_some(fund),
                    join_until: now + 45 * 60,
                    ends_about: now + 90 * 60,
                }),
                ..Default::default()
            });
        }
    }

    /// `apply_presets`: creating an identity from Core or privately, its review and «Shield again».
    fn preset_create_identity_pool(&mut self, dev: &DevLaunch) {
        let preset = |name: &str| dev.preset(name);
        // UC-5: the advanced level's «Create from Core (not private)» chosen — and so
        // for the frames of the Core form, which keep showing it.
        self.create_identity.pool.core = CORE_FRAMES.into_iter().any(&preset);
        // «Create privately», its review open over the form.
        self.create_identity.pool.confirming = dev.opens(Open::CreateIdentityPoolReview);
        // UC-4 «Shield again» open over the refusal plate.
        self.create_identity.pool.refund = dev
            .opens(Open::CreateIdentityPoolRefund)
            .then_some(2_742_313);
    }

    /// `apply_presets`: adding a contact, my QR and a contact's profile.
    fn preset_contacts(&mut self, dev: &DevLaunch) {
        let real_shot = dev.real_shot;
        // `--screen add-contact` opens 20 with @carol, `--screen contact-profile` opens 22.
        self.contacts.adding = dev
            .opens(Open::AddContact)
            .then(|| screens::contacts::AddContact {
                name: "@carol".into(),
                ..Default::default()
            });
        self.contacts.my_qr = dev.opens(Open::MyQr);
        if dev.opens(Open::ContactProfile) && !real_shot {
            self.contacts.profile = Some("3Ah7Kp2Qx9Lm4Vt8Rn5Wc1Jd6Yb2Fs7Ge4Hu3Mz9Lp1".into());
        }
    }

    /// `apply_presets`: the private pool's dialogs — shield, unshield and the pool address.
    fn preset_pool(&mut self, dev: &DevLaunch) {
        let real_shot = dev.real_shot;
        // `--screen shield` opens 09 with the proof part-way, as in Figma.
        // With `--open` the dialog opens empty: no made-up proof under way.
        self.pool = if dev.opens(Open::Shield) && !real_shot {
            screens::shielded::PoolState {
                shielding: true,
                progress: Some(0.42),
                ..Default::default()
            }
        } else {
            // `--screen unshield` and `--screen pool-address`: the other two dialogs.
            // `--screen unshield-bad-amount`: «1,234.56» typed, the line under the field.
            let bad = dev.opens(Open::UnshieldBadAmount);
            let unshield = dev.opens(Open::Unshield) || dev.opens(Open::UnshieldIdentity) || bad;
            screens::shielded::PoolState {
                // `--screen shield-core` and `--screen unshield-identity`: the Core source and
                // the identity destination; `--open shield` is the empty dialog over the real core.
                // `--screen shield-mixed` (UC-8): from fully mixed coins, 0.05 typed.
                shielding: dev.opens(Open::ShieldCore)
                    || dev.opens(Open::ShieldUnfinished)
                    || dev.opens(Open::Shield)
                    || dev.opens(Open::ShieldMixed),
                from_mixed: dev.opens(Open::ShieldMixed),
                // The demo has no fully mixed coins to lock: the plan the real core gives, put in
                // as `top-up-mixed` does — 0.05 exactly from denominations, no excess.
                mixed: {
                    let mut plan = crate::screens::mixed_lock::MixedLock::default();
                    if dev.opens(Open::ShieldMixed) {
                        plan.set(
                            evolite_api::MixedTo::Pool,
                            5_000_000,
                            Ok(evolite_api::MixedLockQuote {
                                amount: 5_000_000,
                                nominal: 5_000_000,
                                exact: true,
                                excess: 0,
                                confirm: false,
                                coins: 1,
                                fee: 2_260,
                                exactly: None,
                            }),
                        );
                    }
                    plan
                },
                from: if dev.opens(Open::ShieldCore) || dev.opens(Open::ShieldUnfinished) {
                    2
                } else {
                    0
                },
                // An example amount only in `--screen shield-core`: the dialog opens empty.
                amount: if dev.opens(Open::ShieldCore) && !real_shot {
                    crate::format::input_text(50_000_000)
                } else if dev.opens(Open::ShieldMixed) && !real_shot {
                    crate::format::input_text(5_000_000)
                } else {
                    String::new()
                },
                suggested: (dev.opens(Open::ShieldCore) && !real_shot).then_some(50_000_000),
                unshielding: unshield,
                unshield_to: if dev.opens(Open::UnshieldIdentity) {
                    screens::shielded::UnshieldTo::Identity
                } else {
                    screens::shielded::UnshieldTo::Core
                },
                unshield_amount: if bad {
                    "1,234.56".into()
                } else if unshield && !real_shot {
                    crate::format::input_text(30_000_000)
                } else {
                    String::new()
                },
                unshield_suggested: (unshield && !real_shot).then_some(30_000_000),
                address_open: dev.opens(Open::PoolAddress),
                ..Default::default()
            }
        };
    }

    /// `apply_presets`: the tokens' send, claim and purchase windows.
    fn preset_tokens_send_claim_buy(&mut self, dev: &DevLaunch) {
        let real_shot = dev.real_shot;
        let preset = |name: &str| dev.preset(name);
        // `--screen tokens-send*` / `tokens-review` / `tokens-add*`: the tokens screen's dialogs
        // (design T6, T6b and its refusals; «Add a token» and its results), over the demo's Evo
        // Coffee. A name in «To» is asked of the demo core, as «Check» asks it.
        let send_preset = [
            ("tokens-send", "", ""),
            ("tokens-review", "@alice", "5"),
            (
                "tokens-send-address",
                "yNk2Hc8pWq4mR7vT3sLb9XeJ6uZa5Df1Gh",
                "5",
            ),
            ("tokens-send-more", "@alice", "1000"),
            ("tokens-send-credits", "@alice", "5"),
            ("tokens-send-unknown", "@nobody-here", "5"),
        ]
        .into_iter()
        .find(|(name, _, _)| preset(name));
        if let Some((name, to, amount)) = send_preset {
            let mut send = screens::tokens::SendState::new(DEMO_TOKEN);
            if !real_shot {
                send.to = to.into();
                send.amount = amount.into();
                if matches!(name, "tokens-review" | "tokens-send-unknown") {
                    send.checking = Some(to.into());
                    self.core.send(Command::ResolveName { name: to.into() });
                }
            }
            self.tokens.sending = Some(send);
        }
        // `--screen tokens-claim*` / `tokens-buy*` (T-2): K1, K1u, P1 and P2 over Evo
        // Coffee. P2: the purchase was refused for a price that grew from 0.0006 DASH.
        if dev.opens(Open::TokensClaim) || dev.opens(Open::TokensClaimUnknown) {
            self.tokens.claiming = Some(screens::tokens::ClaimState::new(DEMO_TOKEN));
        }
        if dev.opens(Open::TokensBuy) || dev.opens(Open::TokensBuyChanged) {
            let mut buy = screens::tokens::BuyState::new(DEMO_TOKEN);
            if !real_shot {
                buy.count = "15".into();
                if dev.opens(Open::TokensBuyChanged) {
                    buy.was = Some(600_000);
                }
            }
            self.tokens.buying = Some(buy);
        }
    }

    /// `apply_presets`: a token's page and the issuer windows over it.
    fn preset_tokens_issuer(&mut self, dev: &DevLaunch) {
        let real_shot = dev.real_shot;
        let preset = |name: &str| dev.preset(name);
        // `--screen tokens-page` and the issuer windows over it (T-3: M1, M2, M3, M4,
        // M5, M6, M7) on the demo's Evo Coffee, whose page the demo core reads.
        let issuer_preset = [
            ("tokens-page", None),
            ("tokens-page-destroy", None),
            (
                "tokens-names",
                Some(screens::tokens::manage::IssuerWindow::Setting(
                    evolite_api::tokens::SettingField::Names,
                    screens::tokens::manage::SettingEdit::Value,
                )),
            ),
            (
                "tokens-mint",
                Some(screens::tokens::manage::IssuerWindow::Mint),
            ),
            (
                "tokens-burn",
                Some(screens::tokens::manage::IssuerWindow::Burn),
            ),
            (
                "tokens-destroy",
                Some(screens::tokens::manage::IssuerWindow::Destroy(
                    "9Xc4Wn2Pk7Lm3Qr8Ts5Vy1Bz6Hd4Fj2Gs9Ku3Mp7Nq".into(),
                )),
            ),
            (
                "tokens-suspend",
                Some(screens::tokens::manage::IssuerWindow::Pause),
            ),
            (
                "tokens-price",
                Some(screens::tokens::manage::IssuerWindow::Price),
            ),
            (
                "tokens-setting",
                Some(screens::tokens::manage::IssuerWindow::Setting(
                    evolite_api::tokens::SettingField::Who(evolite_api::tokens::IssuerAction::Mint),
                    screens::tokens::manage::SettingEdit::Makers,
                )),
            ),
        ]
        .into_iter()
        .find(|(name, _)| preset(name));
        if let Some((_, window)) = issuer_preset {
            self.tokens.page = Some(screens::tokens::manage::PageState::new(DEMO_TOKEN));
            if let Some(window) = window {
                let mut form = screens::tokens::manage::IssuerForm::new(DEMO_TOKEN, window);
                if !real_shot {
                    form.amount = "250".into();
                    form.price_kind = 2;
                    form.tiers = vec![
                        ("1".into(), "0.001".into()),
                        ("100".into(), "0.0008".into()),
                    ];
                }
                self.tokens.issuer = Some(form);
            }
        }
    }

    /// `apply_presets`: «Add a token» and its results.
    fn preset_tokens_add(&mut self, dev: &DevLaunch) {
        let real_shot = dev.real_shot;
        let preset = |name: &str| dev.preset(name);
        let add_preset = [
            ("tokens-add", ""),
            ("tokens-add-one", DEMO_TOKEN),
            ("tokens-add-many", "coffee"),
            ("tokens-add-none", "nothing"),
            ("tokens-add-hidden", "coffee"),
        ]
        .into_iter()
        .find(|(name, _)| preset(name));
        // `tokens-add-hidden`: Evo Coffee hidden first, so the search offers «Return to the list».
        if dev.opens(Open::TokensAddHidden) && !real_shot {
            self.core.send(Command::TrackToken {
                token_id: DEMO_TOKEN.into(),
                on: false,
            });
        }
        if let Some((_, query)) = add_preset {
            match screens::tokens::AddState::asking(query).filter(|_| !real_shot) {
                Some((add, command)) => {
                    self.core.send(command);
                    self.tokens.adding = Some(add);
                }
                None => self.tokens.adding = Some(screens::tokens::AddState::default()),
            }
        }
    }

    /// `apply_presets`: the other network's wallets and the switch's question.
    fn preset_network(&mut self, dev: &DevLaunch) {
        // `--screen welcome-other` (L2m): the other network has three wallets.
        if dev.opens(Open::WelcomeOther) {
            self.networks.other_wallets = 3;
        }
        // `--screen network-switch` (N2d, N2t): Settings → Network with the switch's
        // question, to the other network.
        if dev.opens(Open::NetworkSwitch) {
            self.settings.switch_to = Some(super::network::other(evolite_core::network::current()));
        }
    }

    /// `apply_presets`: the identity's keys — one shown, a change, and Advanced for the keys
    /// screen.
    fn preset_identity_keys(&mut self, dev: &DevLaunch) {
        let preset = |name: &str| dev.preset(name);
        // `--screen identity-key-shown` (K6b): K1 with key 2 shown — the demo's test key.
        if dev.opens(Open::IdentityKeyShown) {
            self.identity_keys.reveal_for_preset();
        }
        // `--screen key-disable` and its kin: K3, K4, K3b, K5 over K1.
        for name in [
            "key-disable",
            "key-replace-main",
            "key-replace-dashpay",
            "key-add",
            "key-enable-dashpay-foreign",
        ] {
            if preset(name) {
                self.identity_keys.change_for_preset(name);
            }
        }
        // A keys screen the «Simple» mode does not keep (the redirect in
        // `App`, `KeyChange::in_simple`) opens in «Advanced», whichever preset opened it — one
        // rule with the redirect, so no preset of it falls back to Overview.
        if self.screen == Screen::IdentityKeys
            && !self
                .identity_keys
                .change
                .as_ref()
                .is_some_and(|c| c.in_simple())
        {
            self.settings.set("advanced", true);
        }
    }

    /// `apply_presets`: the masternodes' registration, node actions/updates and reward
    /// withdrawals.
    fn preset_masternodes(&mut self, dev: &DevLaunch) {
        let preset = |name: &str| dev.preset(name);
        for name in [
            "masternode-register",
            "masternode-register-evonode",
            "masternode-register-method",
            "masternode-register-evonode-method",
            "masternode-register-existing",
            "masternode-register-no-collateral",
            "masternode-register-transfer",
            "masternode-register-internal",
            "masternode-register-selected",
        ] {
            if preset(name)
                && let Some(command) = self.masternode_registration.preset(name)
            {
                self.core.send(command);
            }
        }
        for name in [
            "masternode-actions",
            "masternode-update",
            "masternode-update-keys",
            "masternode-update-payout",
            "masternode-update-explain",
            "masternode-update-unverified",
        ] {
            if preset(name) {
                self.masternode_updates.preset(name);
            }
        }
        for name in [
            "masternode-rewards-withdraw",
            "masternode-rewards-confirm",
            "masternode-rewards-checking",
            "masternode-rewards-queued",
            "masternode-rewards-retrying",
            "masternode-rewards-paid",
            "masternode-rewards-failed",
            "masternode-rewards-missing-key",
        ] {
            if preset(name) {
                self.masternode_rewards.preset(name);
            }
        }
    }

    /// `apply_presets`: the names voting list, vote windows and results.
    fn preset_voting(&mut self, dev: &DevLaunch) {
        let preset = |name: &str| dev.preset(name);
        for name in [
            "voting-contests",
            "voting-contests-loading",
            "voting-contests-partial",
            "voting-contests-error",
            "voting-contests-empty",
            "voting-contests-nodes-loading",
            "voting-all-voted",
            "voting-vote",
            "voting-vote-selected",
            "voting-vote-five",
            "voting-vote-nodes",
            "voting-vote-sending",
            "voting-vote-result",
            "voting-vote-ended",
            "voting-vote-no-nodes",
        ] {
            if preset(name) {
                self.voting.preset(name);
            }
        }
    }

    /// `apply_presets`: the collection's gift dialog and the «Orange pin» card's windows.
    fn preset_collection(&mut self, dev: &DevLaunch) {
        let preset = |name: &str| dev.preset(name);
        // `--screen gift` opens the collection with the gift dialog.
        self.collection.gifting = dev.opens(Open::Gift);
        // W10: the card of the demo's one copy, «Orange pin», and its series windows
        // filled as in the frames (`--screen collection-pin…`).
        self.collection.preset_pin = [
            ("collection-pin", None),
            (
                "collection-pin-give",
                Some(screens::collection::CopyAct::Give),
            ),
            (
                "collection-pin-reprice",
                Some(screens::collection::CopyAct::ChangePrice),
            ),
            (
                "collection-pin-unprice",
                Some(screens::collection::CopyAct::TakeOff),
            ),
        ]
        .into_iter()
        .find(|(name, _)| preset(name))
        .map(|(_, act)| act);
    }

    /// `apply_presets`: the Settings section opened and the phrase dialog.
    fn preset_settings_section(&mut self, dev: &DevLaunch, report: bool) {
        // `--screen phrase` opens 17 over Backup, `--screen appearance` that section.
        self.settings.section =
            if dev.opens(Open::Phrase) || dev.opens(Open::CheckPhrase) || dev.opens(Open::Backup) {
                Section::Backup
            } else if dev.opens(Open::Appearance)
                || dev.opens(Open::AppearanceRate)
                || dev.opens(Open::Language)
            {
                Section::Appearance
            } else if dev.opens(Open::ChangePassword)
                || dev.opens(Open::ChangePasswordWait)
                || dev.opens(Open::Delete)
                || dev.opens(Open::DeleteNotes)
                || dev.opens(Open::Security)
            {
                Section::Security
            } else if dev.opens(Open::About) || dev.opens(Open::AboutEnd) || report {
                Section::About
            } else if dev.opens(Open::Notifications) {
                Section::Notifications
            } else if dev.opens(Open::Advanced) || dev.opens(Open::AdvancedWorkshop) {
                Section::Advanced
            } else if dev.opens(Open::Wallets)
                || dev.opens(Open::WalletRename)
                || dev.opens(Open::WalletMore)
            {
                Section::Wallets
            } else {
                Section::Network
            };
        self.settings.phrase_dialog = dev.opens(Open::Phrase);
    }

    /// `apply_presets`: «Show the Workshop» on, Advanced for the day of mixing, and a new
    /// collection.
    fn preset_workshop_on(&mut self, dev: &DevLaunch) {
        let preset = |name: &str| dev.preset(name);
        // `--Screen advanced-workshop` W0 with «Show the Workshop» on; `workshop*` the
        // Workshop's pages (W1, W2, W3, the steps, W4) with it on.
        let workshop = [
            "advanced-workshop",
            "workshop",
            "no-identity-workshop",
            "workshop-identities-long",
            "workshop-new",
            "workshop-review",
            "workshop-steps",
            "workshop-collection",
            "workshop-model",
            "workshop-model-copy",
            "workshop-model-page",
            "workshop-give",
            "workshop-issue",
            "workshop-sell",
            "workshop-reprice",
            "workshop-unprice",
            "workshop-sale-done",
            "workshop-model-page-actions",
            "workshop-sale-done-actions",
            "workshop-model-review",
        ];
        if workshop.into_iter().any(preset) {
            self.settings.set("workshop", true);
            // The Workshop is in Advanced mode only.
            self.settings.set("advanced", true);
        }
        // A7: the day of mixing in the advanced mode (the app tells the core).
        if dev.opens(Open::ActivityMixingAdvanced) {
            self.settings.set("advanced", true);
        }
        if dev.opens(Open::WorkshopNew)
            || dev.opens(Open::WorkshopReview)
            || dev.opens(Open::WorkshopSteps)
        {
            self.workshop.page = screens::workshop::Page::New;
            self.workshop.new.preset(
                "Dash Pins",
                dev.opens(Open::WorkshopReview),
                dev.opens(Open::WorkshopSteps),
            );
        }
    }

    /// `apply_presets`: a new model with a photo too large for its record.
    fn preset_workshop_model(&mut self, dev: &DevLaunch) {
        // W5 with a photo too large for its record (`-copy`: its smaller copy made).
        if dev.opens(Open::WorkshopModel) || dev.opens(Open::WorkshopModelCopy) {
            let contract = "FzKL9288ZzoQcXKWvXc6kRwbNciboLpJnX4egZo9iz9P";
            self.workshop.model = screens::workshop::ModelForm::new(contract);
            self.workshop.page = screens::workshop::Page::NewModel(contract.into());
            let photo = image::RgbaImage::from_fn(240, 160, |x, y| {
                let n = ((x * 7919 + y * 104_729) % 97) as u8;
                image::Rgba([(x as u8) ^ n, (y as u8).wrapping_mul(3), n, 255])
            });
            let mut png = std::io::Cursor::new(Vec::new());
            let _ = photo.write_to(&mut png, image::ImageFormat::Png);
            let fit = self.workshop.model.preset(
                "Orange pin",
                "orange-pin.png",
                png.into_inner(),
                dev.opens(Open::WorkshopModelCopy),
            );
            if let Some(command) = fit.filter(|_| !dev.real_shot) {
                self.core.send(command);
            }
        }
    }

    /// `apply_presets`: the example model's page and its series windows.
    fn preset_workshop_series(&mut self, dev: &DevLaunch) {
        // W7: the demo's example model; W8 «Give» or «Issue more», W9 «Put up for sale» (S2),
        // «Change the price» of the copies at 1 DASH (S4) or «Take off sale» of them (S5) open
        // over it; `workshop-sale-done`: three put up at 0.5 DASH, its plate in (S3).
        let price_window = dev.opens(Open::WorkshopSell)
            || dev.opens(Open::WorkshopReprice)
            || dev.opens(Open::WorkshopUnprice);
        // W9 (the designer, 2026-11-25): S1 and S3 at 800 scrolled to the actions and «Prices».
        let actions =
            dev.opens(Open::WorkshopModelPageActions) || dev.opens(Open::WorkshopSaleDoneActions);
        let sale_done =
            dev.opens(Open::WorkshopSaleDone) || dev.opens(Open::WorkshopSaleDoneActions);
        self.workshop.scroll_to_actions = actions;
        if dev.opens(Open::WorkshopModelPage)
            || actions
            || dev.opens(Open::WorkshopGive)
            || dev.opens(Open::WorkshopIssue)
            || price_window
            || sale_done
        {
            self.workshop.page = screens::workshop::Page::Model {
                contract: "FzKL9288ZzoQcXKWvXc6kRwbNciboLpJnX4egZo9iz9P".into(),
                model: "7Yowk46VwwHqmD5yZyyygggh937aP6h2UW7aQWBdWpM5".into(),
            };
            let action = if dev.opens(Open::WorkshopGive) {
                Some(screens::workshop::SeriesAction::Give)
            } else if dev.opens(Open::WorkshopIssue) {
                Some(screens::workshop::SeriesAction::Issue)
            } else {
                None
            };
            let identity = self
                .snapshot
                .as_ref()
                .and_then(|s| s.wallet.as_ref())
                .and_then(|w| w.identity.as_ref())
                .map(|i| i.id.clone())
                .unwrap_or_default();
            let target = evolite_api::series::SeriesTarget {
                identity,
                contract: "FzKL9288ZzoQcXKWvXc6kRwbNciboLpJnX4egZo9iz9P".into(),
                model: "7Yowk46VwwHqmD5yZyyygggh937aP6h2UW7aQWBdWpM5".into(),
            };
            let price_action = if dev.opens(Open::WorkshopSell) {
                Some(screens::workshop::SeriesAction::Sell)
            } else if dev.opens(Open::WorkshopReprice) {
                Some(screens::workshop::SeriesAction::Reprice { from: 100_000_000 })
            } else if dev.opens(Open::WorkshopUnprice) {
                Some(screens::workshop::SeriesAction::Unprice)
            } else {
                None
            };
            if sale_done && !dev.real_shot {
                // Signed as a person signs it: the demo core writes it and shows its plate.
                self.core.send(Command::Spend {
                    op: evolite_api::Spend::NftBatch {
                        target: target.clone(),
                        kind: evolite_api::series::SeriesKind::Price {
                            count: 3,
                            price: 50_000_000_000,
                        },
                        fee_max: 3 * 5_400,
                    },
                    password: Some(evolite_api::Password::new("demo".into())),
                    ask: 0,
                    large_confirmed: true,
                });
            }
            self.workshop.series = action
                .map(|action| screens::workshop::SeriesForm::preset(action, target.clone()))
                .or_else(|| {
                    price_action
                        .map(|action| screens::workshop::SeriesForm::preset_price(action, target))
                });
        }
    }

    /// `apply_presets`: a model's «Check the model» and the example collection.
    fn preset_workshop_review_and_collection(&mut self, dev: &DevLaunch) {
        // W5's «Check the model» open (: its summary in the sweeps).
        if dev.opens(Open::WorkshopModelReview) {
            let contract = "FzKL9288ZzoQcXKWvXc6kRwbNciboLpJnX4egZo9iz9P";
            self.workshop.model = screens::workshop::ModelForm::new(contract);
            self.workshop.page = screens::workshop::Page::NewModel(contract.into());
            self.workshop.model.preset_review("Orange pin");
        }
        if dev.opens(Open::WorkshopCollection) {
            // The demo core's example collection (`evolite_demo::workshop::CONTRACT`).
            self.workshop.page = screens::workshop::Page::Collection(
                "FzKL9288ZzoQcXKWvXc6kRwbNciboLpJnX4egZo9iz9P".into(),
            );
        }
    }

    /// `apply_presets`: the new identity's form, its review, the creation under way and the wallet
    /// menu.
    fn preset_create_identity(&mut self, dev: &DevLaunch) {
        // `--screen create-identity` shows a name, as in Figma; `--screen creating` the
        // same while the core is on step 2.
        if dev.opens(Open::CreateIdentity)
            || dev.opens(Open::Creating)
            || dev.opens(Open::CreateIdentityConfirm)
        {
            self.create_identity.name = "evolite-2026".into();
        }
        // `--screen create-identity-many-coins` (SPV Б2): a nameless identity of 0.011 DASH from
        // 300 coins of 0.0001.
        if dev.opens(Open::CreateIdentityManyCoins) {
            self.create_identity.amount = crate::format::input_text(1_100_000);
        }
        // `--screen create-identity-confirm`: «Check the new identity» over it (
        // frame 7); `create-identity-nameless`, `-short`, `-unchecked` keep the name empty.
        self.create_identity.confirming = dev.opens(Open::CreateIdentityConfirm);
        // `--screen identity-created`: the banner after a creation (frame 5).
        self.identity.created = dev
            .opens(Open::IdentityCreated)
            .then_some(screens::identity::Created::Awaiting(None));
        self.create_identity.set_waiting(dev.opens(Open::Creating));
        self.create_identity.step = dev.opens(Open::Creating).then_some(2);
        self.wallet_menu = dev.opens(Open::WalletMenu);
    }

    /// `apply_presets`: the Settings dialogs — check the phrase, password, delete, report, resync.
    fn preset_settings_dialogs(&mut self, dev: &DevLaunch, report: bool) {
        let real_shot = dev.real_shot;
        // `--screen check-phrase` opens "Check the phrase" over Backup with the words asked.
        if dev.opens(Open::CheckPhrase) {
            self.settings.check = Some(screens::settings::PhraseCheckForm {
                password: crate::secret::Secret::new(if real_shot {
                    String::new()
                } else {
                    "demo".into()
                }),
                ask_on_open: !real_shot,
                ..Default::default()
            });
        }
        // `--screen change-password` opens that dialog over Security.
        if dev.opens(Open::ChangePassword) || dev.opens(Open::ChangePasswordWait) {
            self.settings.change = Some(Default::default());
        }
        // `--screen delete` and `--screen forgot`: the deletion dialogs, for screenshots.
        // `--screen delete-notes`: the same, for its block about the notes (the demo has notes).
        if dev.opens(Open::Delete) || dev.opens(Open::DeleteNotes) {
            self.settings.delete = Some(Default::default());
        }
        // `--screen report`: "Report a problem" filled in, for screenshots.
        if report {
            self.settings.report = Some(screens::settings::report::ReportForm {
                summary: tr!("A payment from the Platform address does not go through").into(),
                steps: tr!("Opened “Send”, chose “Platform address”, pasted a Core address, pressed “Review and send”.").into(),
                expected: tr!("The payment review window.").into(),
                actual: tr!("Nothing happens, the button becomes active again.").into(),
                often: 2,
                letter: dev.opens(Open::ReportLetter),
                ..Default::default()
            });
        }
        // `--screen about-end`: About scrolled to the journal.
        self.settings.scroll_to_end = dev.opens(Open::AboutEnd).then_some(0.0);
        if dev.opens(Open::Resync) {
            self.settings.resync = Some(Default::default());
        }
        if self.dev.preset_forgot {
            self.unlock.forgot = Some(screens::delete_wallet::DeleteForm::forgot());
        }
    }

    /// `apply_presets`: the demo's three wallets — unlock, switch, rename, «…» and add.
    fn preset_wallets(&mut self, dev: &DevLaunch) {
        // For screenshots of the demo's three wallets (Figma 28–32): the unlock screen's
        // choice (the same forced screen as `forgot`, without its dialog), "Open "…"", the
        // name and colour, the onboarding of another wallet, a wallet's "…".
        let demo_other = DEMO_OTHER;
        // The unlock screen of one wallet or three; the typing kept in a pause.
        if self.dev.unlock_preset
            && !dev.opens(Open::WalletSwitchWait)
            && !dev.opens(Open::SendConfirmWait)
            && !dev.opens(Open::ChangePasswordWait)
        {
            self.dev.preset_forgot = true;
        }
        if dev.opens(Open::UnlockWait) || dev.opens(Open::UnlockWaitEnd) {
            self.unlock.password = crate::secret::Secret::new("main-wallet-26".into());
        }
        if dev.opens(Open::UnlockWarn) {
            self.unlock.error = Some(tr!("Wrong password").into());
        }
        if dev.opens(Open::WalletUnlockWait) {
            self.unlock.chosen = Some(demo_other.into());
        }
        if dev.opens(Open::WalletSwitchWait) {
            self.switching = Some(screens::switch_wallet::SwitchForm::new(demo_other.into()));
        }
        if dev.opens(Open::WalletUnlock) {
            self.dev.preset_forgot = true;
            self.unlock.password = crate::secret::Secret::new("main-wallet-26".into());
        }
        if dev.opens(Open::WalletSwitch) {
            let mut form = screens::switch_wallet::SwitchForm::new(demo_other.into());
            form.password = crate::secret::Secret::new("savings-26".into());
            self.switching = Some(form);
        }
        if dev.opens(Open::WalletRename) {
            self.settings.rename = Some(screens::settings::RenameForm {
                id: demo_other.into(),
                name: tr!("Savings").into(),
                color: 1,
                ..Default::default()
            });
        }
        if dev.opens(Open::WalletMore) {
            self.settings.wallet_more = Some(demo_other.into());
        }
        if dev.opens(Open::WalletAdd) && !dev.real_shot {
            self.core.send(Command::AddWallet);
            self.adding = Some(None);
            self.adding_back = Some(tr!("Main").into());
        }
    }

    /// What the settings change elsewhere, over the settings read from the data folder: hidden
    /// amounts, another unit and format with the rate, the language picker, the own-node form,
    /// the node lists.
    pub(super) fn apply_settings_presets(&mut self, dev: &DevLaunch) {
        if dev.opens(Open::Hidden) {
            self.settings.set("hide-amounts", true);
        }
        // `--screen language`: Appearance with the language picker open.
        self.settings.lang_picker = dev.opens(Open::Language);
        // «Fiat rate» on, USD, for the amounts in the currency.
        let fiat = [
            "send-fiat",
            "send-fiat-confirm",
            "send-fiat-stale",
            "receive-fiat",
            "activity-fiat",
            "activity-card-fiat",
            "activity-card-fiat-old",
        ];
        if fiat.iter().any(|p| dev.preset(p)) {
            self.settings.set("fiat-rate", true);
            self.settings.fiat_currency = 0;
        }
        if dev.opens(Open::Units) || dev.opens(Open::AppearanceRate) {
            self.settings.unit = 1;
            self.settings.number_style = 2;
            self.settings.set("fiat-rate", true);
        }
        if dev.opens(Open::OwnNode) {
            self.settings.node = Some(screens::settings::NodeForm {
                address: "192.168.1.10:19999".into(),
                ..Default::default()
            });
        }
        self.settings.nodes = [
            ("nodes", screens::settings::NodesTab::Core),
            ("nodes-dapi", screens::settings::NodesTab::Platform),
            ("sync-nodes", screens::settings::NodesTab::Core),
        ]
        .into_iter()
        .find(|(name, _)| dev.preset(name))
        .map(|(_, tab)| tab);
    }

    /// `--open`: the vault opens with `EVOLITE_SHOT_PASSWORD` from the environment (never an
    /// argument, which other programs can read).
    pub(super) fn unlock_for_shot(&mut self) {
        if self.dev.real_shot
            && let Some(password) = std::env::var_os("EVOLITE_SHOT_PASSWORD")
        {
            self.core.send(Command::Unlock {
                password: evolite_api::Password::new(password.to_string_lossy().into_owned()),
            });
            self.dev.shot_unlock = true;
        }
    }
}

/// `--screen send-lookalike`: the demo address book's «Workshop rent»
/// (`yNk2Hc8pWq4mR7vT3sLb9XeJ6uZa5Df1Gh`) with characters 9–11 changed.
pub(crate) const LOOKALIKE: &str = "yNk2Hc8pQQQmR7vT3sLb9XeJ6uZa5Df1Gh";

/// The demo's Evo Coffee: the token the send presets open (`evolite-demo`, `tokens.rs`).
const DEMO_TOKEN: &str = "7Hq2Wd9kLm4Np8Rs3Tv6Xy1Zb5Cf2Gh7Jk9Mn4Pq8Rs";

/// The frames of the Core form (the designer's 4–10): on the advanced
/// level, «Create from Core (not private)» chosen, as the person gets there now (UC-5).
/// `create-identity-pool` is the default, from the pool.
const CORE_FRAMES: [&str; 8] = [
    "create-identity",
    "create-identity-nameless",
    "create-identity-confirm",
    "create-identity-short",
    "create-identity-unchecked",
    "create-identity-many-coins",
    "creating",
    "create-identity-core",
];

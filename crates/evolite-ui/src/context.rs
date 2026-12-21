//! What a screen gets for one frame: the last snapshot from the core, the time, a place for
//! commands to the core and a way to switch screens. Screens never talk to the core directly.

use crate::screens::Screen;
use crate::theme::Breakpoint;
use chrono::{DateTime, Local};
use evolite_api::{Command, Duffs, Snapshot, Source, Wallet};

/// The Send screen filled in by another screen: from where, to whom, and how much when known.
pub struct Pay {
    pub source: Source,
    pub to: String,
    pub amount: Option<Duffs>,
    /// UC-5: a payment to several made again — every recipient and amount.
    pub rows: Vec<(String, Duffs)>,
}

pub struct Ctx<'a> {
    pub snap: &'a Snapshot,
    pub now: DateTime<Local>,
    /// The window's width class this frame (responsive spec): what screens go by for one
    /// column or two; the app's frame for the rail and the margins.
    pub bp: Breakpoint,
    commands: &'a mut Vec<Command>,
    go: &'a mut Option<Screen>,
    /// The Send screen asked for with a source and a recipient filled in.
    pay: Option<Pay>,
    /// The Identity screen asked for with "Top up the identity" open.
    top_up: bool,
    /// П2: «Add a name» asked from Contacts.
    add_name: bool,
    add_contact: Option<String>,
    /// The keys screen asked for with «Add the missing keys» open.
    add_missing_keys: bool,
    /// The identities whose missing keys' warning got «Not now» (the wallet's
    /// settings, set by `App` each frame), and the one that got it this frame.
    keys_not_now: crate::prefs::NotNow,
    keys_not_now_chosen: Option<(String, std::collections::BTreeSet<String>)>,
    /// The Identity screen asked for with a claim's contest card open (N5): the
    /// identity that claimed and the label.
    contest: Option<(String, String)>,
    /// W7 «All history ›»: History opened with this in its search.
    history_query: Option<String>,
    /// Stage 2 (frame 14): «Check and top up» on Send — the review of a funding of the
    /// Platform address for this amount, over the screen.
    fund: Option<evolite_api::Duffs>,
    /// Something about the wallets of this computer the app does across frames.
    wallets: Option<WalletRequest>,
    /// Where «Cancel», «‹ {place}», Esc and the mouse's «back» on a returning screen
    /// lead — the screen it was entered from, or Overview when there is none to go back to.
    /// Set by `App` each frame.
    pub back: Screen,
    /// [`Self::go_back`] was asked this frame.
    go_back: bool,
    /// The «Advanced» mode on (…0046): set by `App` each frame.
    advanced: bool,
    /// «Show the Workshop» on (W0): set by `App` each frame.
    workshop: bool,
    /// The wallet's fee choice for a Core payment, set by `App` each frame.
    fee: evolite_api::fee_choice::FeeChoice,
    /// A new fee choice made this frame, for `App` to keep with the wallet.
    fee_chosen: Option<evolite_api::fee_choice::FeeChoice>,
    /// The open wallet has DASH locked on Core for an unfinished operation (an
    /// identity, its top-up, a funding of the Platform address, a shielding), as the core says — also while the sync has not read it yet, when [`Self::snap`] holds it
    /// back ([`crate::text::without_unknown_locks`]). Only the deletion's warning reads it: a
    /// needless warning there costs little, a missing one money. Set by `App` each frame.
    pub unfinished_lock: bool,
}

/// what a screen asks of the wallets that takes more than one command.
#[derive(Clone, Debug, PartialEq)]
pub enum WalletRequest {
    /// "Add wallet" → this onboarding (none: the welcome screen's choice), once the core
    /// has made room for the new wallet.
    Add(Option<crate::screens::onboarding::Flow>),
    /// "Manage wallets": Settings → Wallets.
    Manage,
    /// "Forgot the password?" for a wallet that is not open: it is opened (its unlock screen)
    /// with the deletion asking no password. Settings deletes another wallet in place, by its
    /// own password (R-28).
    ForgotOther(String),
    /// Another wallet chosen (the menu, Settings): "Open "…"" asks its password over the
    /// screen (Figma 29).
    Open(String),
}

/// The network this app runs on: the one it was launched on, known before any
/// wallet is open. The screens' one way to it: every check of a typed address takes it.
pub fn network() -> evolite_api::Network {
    evolite_core::network::current()
}

impl<'a> Ctx<'a> {
    /// [`network`], for a screen that has the context at hand.
    pub fn network(&self) -> evolite_api::Network {
        network()
    }

    pub fn new(
        snap: &'a Snapshot,
        commands: &'a mut Vec<Command>,
        go: &'a mut Option<Screen>,
    ) -> Self {
        Self {
            snap,
            now: Local::now(),
            bp: Breakpoint::default(),
            commands,
            go,
            pay: None,
            top_up: false,
            add_name: false,
            add_contact: None,
            add_missing_keys: false,
            keys_not_now: Default::default(),
            keys_not_now_chosen: None,
            contest: None,
            history_query: None,
            fund: None,
            wallets: None,
            back: Screen::Overview,
            go_back: false,
            advanced: false,
            workshop: false,
            fee: Default::default(),
            fee_chosen: None,
            unfinished_lock: false,
        }
    }

    /// The wallet's fee choice (R-12).
    pub fn fee(&self) -> evolite_api::fee_choice::FeeChoice {
        self.fee
    }

    /// `App` says it once a frame, from the wallet's settings.
    pub fn set_fee(&mut self, fee: evolite_api::fee_choice::FeeChoice) {
        self.fee = fee;
    }

    /// The Send form chose another fee; `App` keeps it with the wallet.
    pub fn choose_fee(&mut self, fee: evolite_api::fee_choice::FeeChoice) {
        self.fee = fee;
        self.fee_chosen = Some(fee);
    }

    /// What [`Self::choose_fee`] asked for this frame.
    pub fn take_fee_chosen(&mut self) -> Option<evolite_api::fee_choice::FeeChoice> {
        self.fee_chosen.take()
    }

    /// Whether «Mode» is Advanced (…0046): the one question a screen asks
    /// before it shows what only that mode shows. Simple by default.
    pub fn advanced(&self) -> bool {
        self.advanced
    }

    /// `App` says it once a frame, from the app's settings.
    pub fn show_advanced(&mut self, on: bool) {
        self.advanced = on;
    }

    /// Whether «Show the Workshop» is on (W0, AC-A1): its menu item and screens.
    /// Its own switch, not [`Self::advanced`]; off by default.
    pub fn workshop(&self) -> bool {
        self.workshop
    }

    /// `App` says it once a frame, from the app's settings.
    pub fn show_workshop(&mut self, on: bool) {
        self.workshop = on;
    }

    /// Back to [`Self::back`]; `App` checks the place is still there, else Overview.
    pub fn go_back(&mut self) {
        self.go_back = true;
    }

    /// Whether [`Self::go_back`] was asked this frame.
    pub fn take_go_back(&mut self) -> bool {
        std::mem::take(&mut self.go_back)
    }

    pub fn wallets(&mut self, request: WalletRequest) {
        self.wallets = Some(request);
    }

    /// What [`Self::wallets`] asked for this frame.
    pub fn take_wallets(&mut self) -> Option<WalletRequest> {
        self.wallets.take()
    }

    /// The wallet the screens show. Screens with the sidebar only open with one.
    pub fn wallet(&self) -> &'a Wallet {
        self.snap
            .wallet
            .as_ref()
            .expect("wallet screens open only with a wallet")
    }

    /// The identity chosen this frame, if one was (the forms opened with it are
    /// its own).
    pub fn choosing(&self) -> Option<String> {
        self.commands.iter().rev().find_map(|c| match c {
            Command::ChooseIdentity { id } => Some(id.clone()),
            _ => None,
        })
    }

    /// Sent to the core after the frame.
    pub fn send(&mut self, command: Command) {
        self.commands.push(command);
    }

    pub fn go(&mut self, screen: Screen) {
        *self.go = Some(screen);
    }

    /// Opens the Send screen paying from `source` to `to` (empty: the person types it), e.g.
    /// "Withdraw to Core" — credits to the wallet's own Core address.
    pub fn pay(&mut self, source: Source, to: String) {
        self.pay = Some(Pay {
            source,
            to,
            amount: None,
            rows: Vec::new(),
        });
        self.go(Screen::Send);
    }

    /// W7 «All history ›»: History, searching for `query` (a model's name).
    pub fn show_history(&mut self, query: String) {
        self.history_query = Some(query);
        self.go(Screen::Activity);
    }

    /// What [`Self::show_history`] asked for this frame.
    pub fn take_history_query(&mut self) -> Option<String> {
        self.history_query.take()
    }

    /// [`Self::pay`] with the amount too: "Send again" from an operation's card.
    pub fn pay_again(&mut self, source: Source, to: String, amount: Duffs) {
        self.pay = Some(Pay {
            source,
            to,
            amount: Some(amount),
            rows: Vec::new(),
        });
        self.go(Screen::Send);
    }

    /// UC-5: «Send again» of a payment to several, from Core.
    pub fn pay_again_many(&mut self, rows: Vec<(String, Duffs)>) {
        self.pay = Some(Pay {
            source: Source::Core,
            to: String::new(),
            amount: None,
            rows,
        });
        self.go(Screen::Send);
    }

    /// What [`Self::pay`] asked for this frame.
    pub fn take_pay(&mut self) -> Option<Pay> {
        self.pay.take()
    }

    /// Opens Identity with "Top up the identity" on it (as "Top up the identity" on Overview does).
    pub fn top_up(&mut self) {
        self.top_up = true;
        self.go(Screen::Identity);
    }

    /// Whether [`Self::top_up`] was asked this frame.
    pub fn take_top_up(&mut self) -> bool {
        std::mem::take(&mut self.top_up)
    }

    /// П2 (UC-2.1): «Add a name» from Contacts' block — the identity's screen with its
    /// «Add a name» open.
    pub fn add_name(&mut self) {
        self.add_name = true;
        self.go(Screen::Identity);
    }

    /// Use the same confirmation, source of payment and readiness checks as Contacts.
    pub fn add_contact(&mut self, name: String) {
        self.add_contact = Some(name);
        self.go(Screen::Contacts);
    }

    pub fn take_add_contact(&mut self) -> Option<String> {
        self.add_contact.take()
    }

    /// Whether [`Self::add_name`] was asked this frame.
    pub fn take_add_name(&mut self) -> bool {
        std::mem::take(&mut self.add_name)
    }

    /// Opens the identity's keys with «Add the missing keys» (the warning's
    /// button on Contacts and Identity).
    pub fn add_missing_keys(&mut self) {
        self.add_missing_keys = true;
        self.go(Screen::IdentityKeys);
    }

    /// Whether [`Self::add_missing_keys`] was asked this frame.
    pub fn take_add_missing_keys(&mut self) -> bool {
        std::mem::take(&mut self.add_missing_keys)
    }

    /// `App` says it once a frame, from the wallet's settings.
    pub fn set_keys_not_now(&mut self, not_now: crate::prefs::NotNow) {
        self.keys_not_now = not_now;
    }

    /// Whether identity `id`'s missing keys' warning got «Not now».
    pub fn keys_not_now(&self, id: &str, missing: &std::collections::BTreeSet<String>) -> bool {
        crate::prefs::not_now_covers(&self.keys_not_now, id, missing)
    }

    /// «Not now» on identity `id`'s warning: hidden from this frame, kept by `App`.
    pub fn choose_keys_not_now(&mut self, id: &str, missing: std::collections::BTreeSet<String>) {
        let said = [(id.to_owned(), missing.clone())].into();
        crate::prefs::join_not_now(&mut self.keys_not_now, &said);
        self.keys_not_now_chosen = Some((id.to_owned(), missing));
    }

    /// What [`Self::choose_keys_not_now`] asked for this frame.
    pub fn take_keys_not_now(&mut self) -> Option<(String, std::collections::BTreeSet<String>)> {
        self.keys_not_now_chosen.take()
    }

    /// Opens Identity with the contest card of `identity`'s claim on `label`: one way
    /// in for every entry (AC-T21) — the names, Overview's notice, History, the result's
    /// notification and «Add a name». Another identity claimed it: the wallet acts as that one.
    pub fn open_contest(&mut self, identity: &str, label: &str) {
        self.contest = Some((identity.to_owned(), label.to_owned()));
        self.go(Screen::Identity);
    }

    /// What [`Self::open_contest`] asked for this frame.
    pub fn take_contest(&mut self) -> Option<(String, String)> {
        self.contest.take()
    }

    /// Opens «Check the top-up» (22b) of a funding of the Platform address that gets at least
    /// `amount` (stage 2, frame 14).
    pub fn fund_address(&mut self, amount: evolite_api::Duffs) {
        self.fund = Some(amount);
    }

    /// What [`Self::fund_address`] asked for this frame.
    pub fn take_fund(&mut self) -> Option<evolite_api::Duffs> {
        self.fund.take()
    }
}

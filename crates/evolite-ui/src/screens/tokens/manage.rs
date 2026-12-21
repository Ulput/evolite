//! The token page and its «Management» (T-3; the designer's M1, M1g, M2…M7): what the
//! shown identity may do with a token it manages, and one window per action. Only the actions
//! its rules allow are drawn (R-15); one it takes only with a group says «needs the group's
//! signatures» with no button (T-3.9); the ones that cannot be undone ask for «I understand»
//! (R-23).

use super::{TokensState, sender, shown_name, state};
use crate::components::{
    Assets, ButtonKind, FieldKind, Part, button, button_enabled, button_row, button_row_spend,
    checkbox, danger_txt, divider, field_label, kv_row, muted_para, muted_txt, password_asked,
    segmented, semibold_txt, text_field, txt,
};
use crate::context::Ctx;
use crate::theme::{Weight, mono, sans};
use egui::Ui;
use evolite_api::tokens::{
    FrozenAnswer, FrozenCheck, IssuerAction, IssuerOp, NamesProblem, Right, SettingChange,
    SettingField, SettingView, Taker, TokenName, TokenPage, TokenRow, names_problem,
};
use evolite_api::{Command, CoreError, ResolvedName, Spend};

mod issuer_window;
pub(super) use issuer_window::issuer_dialog;

/// The token page: which token, and «Check identity» typed for the frozen list.
pub struct PageState {
    pub token_id: String,
    pub check: String,
    asked: bool,
    /// The core's failed reads of the page already taken.
    failures_seen: u32,
    /// A read asked again and not answered yet: «Reading…», not the failure.
    reading: bool,
    /// When the page tries again by itself.
    retry_at: Option<std::time::Instant>,
    /// The failures counted when the page was opened: the tries again count from there.
    opened_at: u32,
    /// «Check» (QA): what was sent and is not answered yet, the last answer, and a
    /// «Check» on an empty field.
    checking: Option<String>,
    answer: Option<FrozenCheck>,
    check_empty: bool,
}

/// After which failed read the page tries again by itself, and in how many seconds:
/// later each time, then only on «Try again».
const AUTO_RETRY_SECS: [u64; 3] = [5, 15, 45];

impl PageState {
    /// Opened, its page not asked of the core yet.
    pub fn fresh(&self) -> bool {
        !self.asked
    }

    pub fn new(token_id: &str) -> Self {
        PageState {
            token_id: token_id.to_owned(),
            check: String::new(),
            asked: false,
            failures_seen: 0,
            reading: false,
            retry_at: None,
            opened_at: 0,
            checking: None,
            answer: None,
            check_empty: false,
        }
    }

    /// What the core says of the page's reads: `failed` is how many failed in a row,
    /// if the last did. A new failure ends «Reading…» and sets the next try, later each time.
    /// True when it is time to ask again.
    fn on_reads(&mut self, failed: Option<u32>, now: std::time::Instant) -> bool {
        if let Some(times) = failed
            && times > self.failures_seen
        {
            self.failures_seen = times;
            self.reading = false;
            self.retry_at = AUTO_RETRY_SECS
                .get(times.saturating_sub(self.opened_at).saturating_sub(1) as usize)
                .map(|s| now + std::time::Duration::from_secs(*s));
        }
        if self.retry_at.is_some_and(|at| now >= at) {
            self.try_again();
            return true;
        }
        false
    }

    /// Opened, its read asked: the failures the core counted before belong to an earlier
    /// visit (review, Should): only one after this counts, and until then it reads.
    fn opened(&mut self, failed: Option<u32>) {
        self.failures_seen = failed.unwrap_or(0);
        self.opened_at = self.failures_seen;
        self.reading = true;
        self.retry_at = None;
    }

    /// The page is asked again, now.
    fn try_again(&mut self) {
        self.retry_at = None;
        self.reading = true;
    }

    /// The last read failed and none is under way: the page says so.
    fn failed(&self) -> bool {
        self.failures_seen > 0 && !self.reading
    }

    /// «Check» pressed (QA): the identity to ask about, or none for an empty field,
    /// which gets a hint instead of a read.
    fn check_asked(&mut self) -> Option<String> {
        let asked = self.check.trim().to_owned();
        self.answer = None;
        self.check_empty = asked.is_empty();
        self.checking = (!asked.is_empty()).then(|| asked.clone());
        self.checking.clone()
    }

    /// The field changed: what was said of the text before goes.
    fn check_typed(&mut self) {
        self.check_empty = false;
        self.answer = None;
        self.checking = None;
    }

    /// What the line under the field says now, given the page's answer, if any. A failed read
    /// drops the question: the page says it failed.
    fn check_said(&mut self, answered: Option<&FrozenCheck>) -> Option<CheckSaid> {
        if let (Some(asked), Some(answered)) = (&self.checking, answered)
            && *asked == answered.asked
        {
            self.answer = Some(answered.clone());
            self.checking = None;
        }
        if self.failed() {
            self.checking = None;
        }
        if self.check_empty {
            Some(CheckSaid::Empty)
        } else if self.checking.is_some() {
            Some(CheckSaid::Checking)
        } else {
            self.answer.clone().map(CheckSaid::Answer)
        }
    }
}

/// The line under «Check» (QA).
#[derive(Clone, PartialEq, Eq, Debug)]
enum CheckSaid {
    Empty,
    Checking,
    Answer(FrozenCheck),
}

fn check_line(
    said: Option<CheckSaid>,
    p: &crate::theme::Palette,
) -> Option<(String, egui::Color32)> {
    let own = |s: &str| crate::i18n::own(s);
    Some(match said? {
        CheckSaid::Empty => (
            tr!("Type an @name or an identity id to check.").to_owned(),
            p.muted,
        ),
        CheckSaid::Checking => (tr!("Checking…").to_owned(), p.muted),
        CheckSaid::Answer(FrozenCheck { asked, answer }) => match answer {
            FrozenAnswer::Frozen => (
                format!(tr!("{} is frozen for this token."), own(&asked)),
                p.danger,
            ),
            FrozenAnswer::NotFrozen => (
                format!(tr!("{} is not frozen for this token."), own(&asked)),
                p.text,
            ),
            FrozenAnswer::NoSuchName => (
                format!(tr!("No identity has the name {}."), own(&asked)),
                p.danger,
            ),
            FrozenAnswer::NotAnIdentity => (
                format!(tr!("{} is not an @name or an identity id."), own(&asked)),
                p.danger,
            ),
        },
    })
}

/// Which issuer window is open.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum IssuerWindow {
    Mint,
    Burn,
    Freeze,
    Unfreeze(String),
    Destroy(String),
    Pause,
    Resume,
    Price,
    Setting(SettingField, SettingEdit),
}

/// What part of a setting is changed.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum SettingEdit {
    Value,
    Makers,
    Admins,
}

/// Only a checked identity can enter an operation. Keep the exact input too, so even
/// an edit that leaves the same DPNS label invalidates the review.
struct Recipient {
    input: String,
    check: RecipientCheck,
}

enum RecipientCheck {
    Unchecked,
    Checking,
    Checked { name: Option<String>, id: String },
    Failed(CoreError),
}

/// The core may still reply after the wallet locks or switches. Keep only
/// in-flight counts keyed by a per-map randomized hash, never the names or IDs.
/// A checked recipient still requires the exact input in the active form.
#[derive(Default)]
pub(super) struct NameLookups(std::collections::HashMap<u64, NameLookup>);

impl NameLookups {
    fn key(&self, name: &str) -> u64 {
        use std::hash::BuildHasher;
        self.0.hasher().hash_one(name)
    }

    fn get(&self, name: &str) -> Option<&NameLookup> {
        self.0.get(&self.key(name))
    }

    fn reserve_issuer(&mut self, name: &str) {
        self.0.insert(self.key(name), NameLookup::new(true));
    }

    fn sent(&mut self, name: &str) {
        self.prune();
        let key = self.key(name);
        let lookup = self.0.entry(key).or_insert_with(|| NameLookup::new(false));
        lookup.sent += 1;
        lookup.last_sent = std::time::Instant::now();
    }

    fn prune(&mut self) {
        self.0.retain(|_, lookup| !lookup.expired());
    }

    pub(super) fn forget_issuer(&mut self) {
        self.prune();
        for lookup in self.0.values_mut() {
            lookup.issuer = false;
        }
    }

    pub(super) fn issuer_answer(
        &mut self,
        name: &str,
        result: &Result<ResolvedName, CoreError>,
    ) -> bool {
        let key = self.key(name);
        let Some(lookup) = self.0.get_mut(&key) else {
            return false;
        };
        if !lookup.finished(result) {
            return false;
        }
        let unique = lookup.issuer && lookup.sent == 1 && !lookup.expired();
        self.0.remove(&key);
        unique
    }
}

/// The core echoes only the name. A lookup can give one preliminary NotSynced,
/// then a final answer (also NotSynced if the wait for sync timed out). If
/// several screens asked at once, none of their answers proves which ask it was.
struct NameLookup {
    issuer: bool,
    sent: usize,
    replies: usize,
    final_replies: usize,
    last_sent: std::time::Instant,
}

impl NameLookup {
    fn new(issuer: bool) -> Self {
        Self {
            issuer,
            sent: 0,
            replies: 0,
            final_replies: 0,
            last_sent: std::time::Instant::now(),
        }
    }

    fn syncing(&self) -> bool {
        self.issuer && self.replies > self.final_replies
    }

    fn expired(&self) -> bool {
        // The core bounds the gate, name and profile reads at 600 + 60 + 20 s.
        // Don't permanently block a retry if only a sync notice arrived.
        self.last_sent.elapsed() >= std::time::Duration::from_secs(12 * 60)
    }

    fn finished(&mut self, result: &Result<ResolvedName, CoreError>) -> bool {
        self.replies += 1;
        if !matches!(result, Err(CoreError::NotSynced)) {
            self.final_replies += 1;
        }
        self.final_replies == self.sent || self.replies == 2 * self.sent
    }
}

impl TokensState {
    /// Count all outgoing lookups that could answer an issuer's @name, including
    /// ones already in flight when the window opens. Never retain completed names.
    pub(crate) fn on_resolving(&mut self, name: &str) {
        if !name.starts_with('@') {
            return;
        }
        self.name_lookups.sent(name);
    }

    fn check_issuer_recipient(&mut self) -> Option<Command> {
        let form = self.issuer.as_mut()?;
        if self.name_lookups.get(form.who.trim()).is_some() {
            return None;
        }
        let command = form.check_recipient()?;
        if let Command::ResolveName { name } = &command {
            self.name_lookups.reserve_issuer(name);
        }
        Some(command)
    }
}

/// A typed identity is Base58 of exactly 32 bytes. Count the leading zero bytes
/// separately: a length or alphabet check alone also accepts 31 and 33 bytes.
fn identity_id(text: &str) -> bool {
    const DIGITS: &[u8] = b"123456789ABCDEFGHJKLMNPQRSTUVWXYZabcdefghijkmnopqrstuvwxyz";
    if !(32..=44).contains(&text.len()) {
        return false;
    }
    let digits = text.trim_start_matches('1');
    let zeros = text.len() - digits.len();
    let mut bytes = [0u8; 32];
    for digit in digits.bytes() {
        let Some(value) = DIGITS.iter().position(|&d| d == digit) else {
            return false;
        };
        let mut carry = value as u16;
        for byte in &mut bytes {
            carry += u16::from(*byte) * 58;
            *byte = carry as u8;
            carry >>= 8;
        }
        if carry != 0 {
            return false;
        }
    }
    zeros == bytes.iter().rev().take_while(|&&b| b == 0).count()
}

/// One issuer window: what is typed, the tick, the password and the core's answer.
pub struct IssuerForm {
    pub token_id: String,
    pub window: IssuerWindow,
    pub amount: String,
    /// Mint: to another identity (else to oneself).
    pub to_other: bool,
    pub who: String,
    recipient: Option<Recipient>,
    pub understood: bool,
    /// Price: 0 not sold, 1 one price, 2 tiers; the tiers as typed («from count», «price each»).
    pub price_kind: usize,
    pub tiers: Vec<(String, String)>,
    /// A setting's new value: a choice of who (0 nobody, 1 the owner, 2 an identity) or on/off.
    pub choice: usize,
    /// The names as typed, a language each; the first `names_from` are the token's own (their
    /// language fixed), the rest added here. Taken from the page once it is read.
    pub names: Vec<TokenName>,
    pub names_from: usize,
    pub names_read: bool,
    /// Its spend: the password, sent once, its own answer only.
    pub flow: crate::components::spend_flow::SpendFlow<()>,
    pub result: Option<Result<(), CoreError>>,
}

impl IssuerForm {
    pub fn new(token_id: &str, window: IssuerWindow) -> Self {
        IssuerForm {
            token_id: token_id.to_owned(),
            window,
            amount: String::new(),
            to_other: false,
            who: String::new(),
            recipient: None,
            understood: false,
            price_kind: 1,
            tiers: vec![(String::new(), String::new())],
            choice: 1,
            names: Vec::new(),
            names_from: 0,
            names_read: false,
            flow: Default::default(),
            result: None,
        }
    }

    /// Only a chosen identity needs a check. An empty destination setting explicitly
    /// removes the destination, unlike a nonempty one that could not be checked.
    fn recipient_input(&self, page: &TokenPage) -> Option<&str> {
        let active = match self.window {
            IssuerWindow::Mint => page.choose_destination && self.to_other,
            IssuerWindow::Freeze => true,
            IssuerWindow::Setting(SettingField::NewTokensTo, SettingEdit::Value) => {
                !self.who.is_empty()
            }
            IssuerWindow::Setting(_, SettingEdit::Makers | SettingEdit::Admins) => self.choice == 2,
            _ => false,
        };
        active.then_some(self.who.as_str())
    }

    fn sync_recipient(&mut self, page: &TokenPage) -> bool {
        let input = self.recipient_input(page);
        if input == self.recipient.as_ref().map(|r| r.input.as_str()) {
            return false;
        }
        self.recipient = input.map(|input| Recipient {
            input: input.to_owned(),
            check: RecipientCheck::Unchecked,
        });
        self.flow.password.forget();
        self.understood = false;
        true
    }

    fn check_recipient(&mut self) -> Option<Command> {
        let recipient = self.recipient.as_mut()?;
        let to = recipient.input.trim();
        recipient.check = if to.starts_with('@') {
            if let Err(e) = evolite_core::dpns::label(to) {
                RecipientCheck::Failed(e)
            } else {
                recipient.check = RecipientCheck::Checking;
                return Some(Command::ResolveName { name: to.into() });
            }
        } else if identity_id(to) {
            RecipientCheck::Checked {
                name: None,
                id: to.into(),
            }
        } else {
            RecipientCheck::Failed(CoreError::BadAddress)
        };
        None
    }

    pub(super) fn on_resolved(&mut self, name: &str, result: &Result<ResolvedName, CoreError>) {
        let Some(recipient) = &mut self.recipient else {
            return;
        };
        if !matches!(recipient.check, RecipientCheck::Checking)
            || recipient.input != self.who
            || recipient.input.trim() != name
        {
            return;
        }
        recipient.check = match result {
            Ok(found)
                if evolite_core::dpns::label(name)
                    .is_ok_and(|label| label.eq_ignore_ascii_case(&found.name))
                    && !found.identity_id.is_empty()
                    && !found.identity_id.starts_with('@') =>
            {
                RecipientCheck::Checked {
                    name: Some(found.name.clone()),
                    id: found.identity_id.clone(),
                }
            }
            Ok(_) => RecipientCheck::Failed(CoreError::NameNotFound),
            Err(e) => RecipientCheck::Failed(e.clone()),
        };
    }

    fn checked_id(&self) -> Option<&str> {
        let recipient = self.recipient.as_ref()?;
        match &recipient.check {
            RecipientCheck::Checked { id, .. } if recipient.input == self.who => Some(id),
            _ => None,
        }
    }

    /// A who-window opens on the taker as it is now: «I understand» shows only once «nobody»
    /// is chosen (the designer's M7). A group is not offered here: the contract owner.
    pub fn choose_taker(&mut self, taker: &Taker) {
        match taker {
            Taker::NoOne => self.choice = 0,
            Taker::Identity(id) => {
                self.choice = 2;
                self.who = id.clone();
            }
            Taker::ContractOwner | Taker::MainGroup | Taker::Group(_) => self.choice = 1,
        }
    }

    /// `Done { what: IssuerAction }`: only an answer this window waits for.
    pub fn on_answer(&mut self, ask: Option<u64>, result: &Result<(), CoreError>) {
        if !self.flow.on_done(ask, result) {
            return;
        }
        let _ = self.flow.take_result();
        self.result = Some(result.clone());
    }
}

/// «Contract owner: @x — that is you», «Managed by the group …» and the like.
fn taker_text(t: &Taker, page: &TokenPage) -> String {
    match t {
        Taker::NoOne => tr!("nobody").into(),
        Taker::ContractOwner if page.owner_is_me => tr!("the contract owner — you").into(),
        Taker::ContractOwner => tr!("the contract owner").into(),
        Taker::Identity(id) => crate::i18n::own(&crate::text::whole(id)),
        Taker::MainGroup => tr!("the main group").into(),
        Taker::Group(n) => format!(tr!("group {}"), n),
    }
}

fn action_label(a: IssuerAction) -> &'static str {
    match a {
        IssuerAction::Mint => tr!("Mint"),
        IssuerAction::Burn => tr!("Burn"),
        IssuerAction::Freeze => tr!("Freeze"),
        IssuerAction::Unfreeze => tr!("Unfreeze"),
        IssuerAction::DestroyFrozen => tr!("Destroy frozen funds"),
        IssuerAction::Pause => tr!("Pause"),
        IssuerAction::Price => tr!("Price"),
    }
}

/// A who-field's title, as M7 names it: «Who may mint», not «Who may: Mint».
fn who_title(a: IssuerAction) -> &'static str {
    match a {
        IssuerAction::Mint => tr!("Who may mint"),
        IssuerAction::Burn => tr!("Who may burn"),
        IssuerAction::Freeze => tr!("Who may freeze"),
        IssuerAction::Unfreeze => tr!("Who may unfreeze"),
        IssuerAction::DestroyFrozen => tr!("Who may destroy frozen funds"),
        IssuerAction::Pause => tr!("Who may pause"),
        IssuerAction::Price => tr!("Who may set the price"),
    }
}

fn field_label_of(f: SettingField) -> String {
    match f {
        SettingField::Names => tr!("Names").into(),
        SettingField::MaxSupply => tr!("Supply limit").into(),
        SettingField::NewTokensTo => tr!("Where new tokens go").into(),
        SettingField::ChooseDestination => tr!("The minter chooses where they go").into(),
        SettingField::TradeMode => tr!("Trading").into(),
        SettingField::Who(a) => who_title(a).into(),
    }
}

/// The window's button: «Sign and …» with the action's verb (the designer's table).
fn sign_label(window: &IssuerWindow) -> &'static str {
    match window {
        IssuerWindow::Mint => tr!("Sign and mint"),
        IssuerWindow::Burn => tr!("Sign and burn"),
        IssuerWindow::Freeze => tr!("Sign and freeze"),
        IssuerWindow::Unfreeze(_) => tr!("Sign and unfreeze"),
        IssuerWindow::Destroy(_) => tr!("Sign and destroy"),
        IssuerWindow::Pause => tr!("Sign and stop"),
        IssuerWindow::Resume => tr!("Sign and resume"),
        IssuerWindow::Price | IssuerWindow::Setting(..) => tr!("Sign and save"),
    }
}

/// What a settings change makes the setting, in the row's words.
fn change_text(change: &SettingChange, page: &TokenPage, decimals: u8) -> String {
    let on = |b: bool| if b { tr!("On") } else { tr!("Off") }.to_string();
    match change {
        SettingChange::MaxSupply(max) => {
            max.map_or_else(|| tr!("none").to_string(), |m| state::written(m, decimals))
        }
        SettingChange::NewTokensTo(to) => to.as_ref().map_or_else(
            || tr!("none").to_string(),
            |id| crate::i18n::own(&crate::text::whole(id)),
        ),
        SettingChange::ChooseDestination(b) | SettingChange::TradeMode(b) => on(*b),
        SettingChange::Names(names) => names_text(names),
        SettingChange::Makers(_, who) | SettingChange::Admins(_, who) => taker_text(who, page),
    }
}

/// The names as typed: trimmed, a row left empty dropped; `None` while Platform would refuse
/// them (said under the rows).
fn names_typed(form: &IssuerForm) -> Option<Vec<TokenName>> {
    let names: Vec<TokenName> = form
        .names
        .iter()
        .map(|n| TokenName {
            lang: n.lang.trim().to_owned(),
            one: n.one.trim().to_owned(),
            many: n.many.trim().to_owned(),
            capitalize: n.capitalize,
        })
        .filter(|n| !(n.lang.is_empty() && n.one.is_empty() && n.many.is_empty()))
        .collect();
    names_problem(&names).is_none().then_some(names)
}

/// The same names, in any order.
fn same_names(a: &[TokenName], b: &[TokenName]) -> bool {
    let sorted = |v: &[TokenName]| {
        let mut v = v.to_vec();
        v.sort_by(|x, y| x.lang.cmp(&y.lang));
        v
    };
    sorted(a) == sorted(b)
}

/// The names in a line: «en Coffee / Coffees, ru Кофе / Кофе».
fn names_text(names: &[TokenName]) -> String {
    names
        .iter()
        .map(|n| format!("{} {} / {}", n.lang, n.one, n.many))
        .collect::<Vec<_>>()
        .join(", ")
}

/// Why the names typed cannot be written, as the line under them says it.
fn names_problem_text(problem: &NamesProblem) -> String {
    let own = |s: &str| crate::i18n::own(s);
    match problem {
        NamesProblem::NoEnglish => tr!("An English name is needed: Platform requires one.").into(),
        NamesProblem::Language(l) => {
            format!(tr!("“{}” is not a language code Platform takes."), own(l))
        }
        NamesProblem::Twice(l) => format!(tr!("The language {} is there twice."), own(l)),
        NamesProblem::Length(n) => format!(tr!("“{}” is not 3 to 25 bytes long."), own(n)),
        NamesProblem::Spaces(n) => format!(tr!("“{}” has a space: a name has none."), own(n)),
    }
}

/// What a setting is now, as its row says it (M7).
fn setting_value(s: &SettingView, page: &TokenPage, name: &str, decimals: u8) -> String {
    match s.field {
        SettingField::Names => crate::i18n::own(name),
        SettingField::MaxSupply => page
            .max_supply
            .map_or_else(|| tr!("none").to_string(), |m| state::written(m, decimals)),
        SettingField::NewTokensTo => page.new_tokens_to.as_ref().map_or_else(
            || tr!("none").to_string(),
            |id| crate::i18n::own(&crate::text::whole(id)),
        ),
        SettingField::ChooseDestination => if page.choose_destination {
            tr!("On")
        } else {
            tr!("Off")
        }
        .to_string(),
        SettingField::TradeMode => if page.tradeable {
            tr!("On")
        } else {
            tr!("Off")
        }
        .to_string(),
        SettingField::Who(_) => taker_text(&s.makers, page),
    }
}

/// A line under a setting's name: a muted text, or a muted text action when this identity may
/// change what it says. True when clicked.
fn setting_line(ui: &mut Ui, a: &mut Assets, text: &str, action: bool) -> bool {
    if action {
        crate::components::text_action(ui, a, "edit", text).clicked()
    } else {
        ui.label(muted_txt(&a.p, text, 12.0));
        false
    }
}

/// The «Group» line of an action taken only with a group (M1g).
fn group_line(needed: u32, of: u32) -> String {
    format!(
        tr!("This needs signatures from the group: {} of {}"),
        needed, of
    )
}

/// The token page (M1), a screen entered from Tokens: «‹ Tokens» above its name, numbers,
/// «Management», frozen balances, settings. The issuer's windows (M2…M7) open over it.
pub fn page_screen(ui: &mut Ui, a: &mut Assets, cx: &mut Ctx, tokens: &mut TokensState) {
    ui.spacing_mut().item_spacing.y = 16.0;
    let Some(pst) = &mut tokens.page else {
        cx.go(crate::screens::Screen::Tokens);
        return;
    };
    // A read that failed says so and is tried again, not «Reading…» for ever.
    let failed_reads = cx
        .wallet()
        .tokens
        .page_failed
        .as_ref()
        .filter(|f| f.token_id == pst.token_id)
        .map(|f| f.times);
    if !pst.asked {
        pst.asked = true;
        pst.opened(failed_reads);
        cx.send(Command::ReadTokenPage {
            token_id: pst.token_id.clone(),
            check: None,
        });
    }
    let now = std::time::Instant::now();
    if pst.on_reads(failed_reads, now) {
        cx.send(Command::ReadTokenPage {
            token_id: pst.token_id.clone(),
            check: None,
        });
    }
    let failed = pst.failed();
    let retry_in = pst
        .retry_at
        .map(|at| at.saturating_duration_since(now).as_secs() + 1);
    let mut try_again = false;
    let Some(row): Option<TokenRow> = cx
        .wallet()
        .tokens
        .rows
        .iter()
        .find(|r| r.info.token_id == pst.token_id)
        .cloned()
    else {
        tokens.page = None;
        cx.go(crate::screens::Screen::Tokens);
        return;
    };
    let page = cx
        .wallet()
        .tokens
        .page
        .clone()
        .filter(|pg| pg.token_id == pst.token_id);
    let mut open = None;
    let mut check = None;
    let title = state::name_in_text(&row.info);
    ui.scope(|ui| {
        ui.spacing_mut().item_spacing.y = 0.0;
        if crate::components::back_link(ui, a, crate::screens::place_name(cx.back)).clicked() {
            cx.go_back();
        }
        crate::components::page_header(ui, a, &title, None, |_, _| {});
    });
    ui.scope(|ui| {
        ui.spacing_mut().item_spacing.y = 10.0;
        let Some(page) = &page else {
            try_again = page_unread(ui, a, failed, retry_in);
            return;
        };
        page_body(ui, a, cx, pst, page, &row, (&mut open, &mut check));
    });
    if try_again {
        pst.try_again();
        cx.send(Command::ReadTokenPage {
            token_id: pst.token_id.clone(),
            check: None,
        });
    }
    if let Some(check) = check {
        cx.send(Command::ReadTokenPage {
            token_id: pst.token_id.clone(),
            check: Some(check),
        });
    }
    if let Some(window) = open {
        let mut form = IssuerForm::new(&pst.token_id, window);
        if let (IssuerWindow::Setting(field, edit), Some(pg)) = (&form.window, &page)
            && let Some(s) = pg.settings.iter().find(|s| s.field == *field)
        {
            match edit {
                SettingEdit::Makers => form.choose_taker(&s.makers),
                SettingEdit::Admins => form.choose_taker(&s.admins),
                SettingEdit::Value => {}
            }
        }
        tokens.issuer = Some(form);
    }
    if tokens.issuer.is_some() {
        issuer_dialog(ui, a, cx, tokens);
    }
}

/// The page not read yet: «Reading the token's rules…», or that the read failed, when it tries
/// again and «Try again»; whether «Try again» was clicked.
fn page_unread(ui: &mut Ui, a: &mut Assets, failed: bool, retry_in: Option<u64>) -> bool {
    let p = a.p;
    if !failed {
        ui.label(muted_txt(&p, tr!("Reading the token's rules…"), 13.0));
        return false;
    }
    ui.label(danger_txt(
        &p,
        tr!("The token's rules could not be read from the network."),
        13.0,
    ));
    if let Some(secs) = retry_in {
        ui.label(muted_txt(
            &p,
            &format!(tr!("Trying again in {} s"), secs),
            12.0,
        ));
        ui.ctx()
            .request_repaint_after(std::time::Duration::from_millis(500));
    }
    button(ui, a, tr!("Try again"), ButtonKind::Secondary, None).clicked()
}

/// The page as read: its numbers, and for an identity that manages the token «Management»,
/// frozen balances and settings. A click puts the window to open in `open`, a «Check» the
/// identity to ask about in `check`.
fn page_body(
    ui: &mut Ui,
    a: &mut Assets,
    cx: &Ctx,
    pst: &mut PageState,
    page: &TokenPage,
    row: &TokenRow,
    (open, check): (&mut Option<IssuerWindow>, &mut Option<String>),
) {
    page_numbers(ui, a, cx, page, row);
    if !page.manages() {
        return;
    }
    management(ui, a, page, open);
    frozen_balances(ui, a, pst, page, (open, check));
    settings_list(ui, a, page, row, open);
}

/// The contract owner, «In circulation», «Limit», «You have» and «State».
fn page_numbers(ui: &mut Ui, a: &mut Assets, cx: &Ctx, page: &TokenPage, row: &TokenRow) {
    let p = a.p;
    let decimals = row.info.decimals;
    let value = mono(13.0, Weight::Medium);
    let owner = if page.owner_is_me {
        format!(
            tr!("Contract owner: {} — that is you. Only what the token’s rules allow you is here."),
            crate::i18n::own(&shown_name(cx.wallet()))
        )
    } else {
        format!(
            tr!("Contract owner: {}"),
            crate::i18n::own(&crate::text::whole(&page.owner))
        )
    };
    ui.add(muted_para(&p, &owner, 13.0));
    kv_row(
        ui,
        &p,
        tr!("In circulation"),
        &state::written(page.supply, decimals),
        value.clone(),
    );
    kv_row(
        ui,
        &p,
        tr!("Limit"),
        &page
            .max_supply
            .map_or_else(|| tr!("none").to_string(), |m| state::written(m, decimals)),
        value.clone(),
    );
    kv_row(
        ui,
        &p,
        tr!("You have"),
        &row.balance
            .map_or("—".into(), |b| state::held_amount(b, decimals)),
        value.clone(),
    );
    kv_row(
        ui,
        &p,
        tr!("State"),
        if page.paused {
            tr!("paused")
        } else {
            tr!("transfers run")
        },
        sans(13.0, Weight::Medium),
    );
}

/// «Management» (M1, M1g): the buttons of the actions taken alone, why there is no «Mint», and
/// the actions only a group takes, said with no button.
fn management(ui: &mut Ui, a: &mut Assets, page: &TokenPage, open: &mut Option<IssuerWindow>) {
    let p = a.p;
    divider(ui, &p);
    ui.label(semibold_txt(&p, tr!("Management"), 15.0));
    alone_buttons(ui, a, page, open);
    if page.right(IssuerAction::Mint) == Right::Alone && !mint_goes_somewhere(page) {
        ui.add(muted_para(
            &p,
            tr!("Minting is impossible: the token’s rule does not say whom new tokens go to."),
            12.0,
        ));
    }
    group_lines(ui, &p, page);
}

/// The actions taken alone: one row of buttons (M1).
fn alone_buttons(ui: &mut Ui, a: &mut Assets, page: &TokenPage, open: &mut Option<IssuerWindow>) {
    ui.horizontal_wrapped(|ui| {
        for (action, right) in &page.actions {
            match right {
                Right::Alone => {
                    let mut buttons = vec![];
                    match action {
                        IssuerAction::Pause if page.paused => {
                            buttons.push((tr!("Resume"), IssuerWindow::Resume))
                        }
                        IssuerAction::Pause => buttons.push((tr!("Pause"), IssuerWindow::Pause)),
                        IssuerAction::Mint if mint_goes_somewhere(page) => {
                            buttons.push((tr!("Mint"), IssuerWindow::Mint))
                        }
                        IssuerAction::Mint => {}
                        IssuerAction::Burn => buttons.push((tr!("Burn"), IssuerWindow::Burn)),
                        IssuerAction::Freeze => buttons.push((tr!("Freeze"), IssuerWindow::Freeze)),
                        IssuerAction::Price => buttons.push((tr!("Price"), IssuerWindow::Price)),
                        // Unfreeze and destroy: in the frozen balances' rows.
                        IssuerAction::Unfreeze | IssuerAction::DestroyFrozen => {}
                    }
                    for (label, window) in buttons {
                        if button(ui, a, label, ButtonKind::Secondary, None).clicked() {
                            *open = Some(window);
                        }
                    }
                }
                Right::Group { .. } | Right::No => {}
            }
        }
    });
}

/// The ones only a group takes (M1g): said, no button; and that evolite cannot sign them yet.
fn group_lines(ui: &mut Ui, p: &crate::theme::Palette, page: &TokenPage) {
    for (action, right) in &page.actions {
        if let Right::Group { needed, of } = right {
            // One sentence, its action a place the template translates: put in reading
            // order once (translated first and joined, the action's words came out
            // reversed in Arabic, and a joined template was not translated at all).
            ui.add(muted_para(
                p,
                &format!(
                    tr!("{} · This needs signatures from the group: {} of {}"),
                    action_label(*action),
                    needed,
                    of
                ),
                12.0,
            ));
        }
    }
    if page
        .actions
        .iter()
        .any(|(_, r)| matches!(r, Right::Group { .. }))
    {
        ui.add(muted_para(
            p,
            tr!("evolite cannot sign group actions yet. Here you see who manages the token and how many signatures are needed."),
            12.0,
        ));
    }
}

/// Frozen balances (Q2): the known ones, proved, a row each with «Unfreeze» and «Destroy» where
/// this identity may, then «Check» for others and its answer.
fn frozen_balances(
    ui: &mut Ui,
    a: &mut Assets,
    pst: &mut PageState,
    page: &TokenPage,
    (open, check): (&mut Option<IssuerWindow>, &mut Option<String>),
) {
    let p = a.p;
    let unfreeze = page.right(IssuerAction::Unfreeze) == Right::Alone;
    let destroy = page.right(IssuerAction::DestroyFrozen) == Right::Alone;
    if page.right(IssuerAction::Freeze) != Right::No || unfreeze || destroy {
        divider(ui, &p);
        ui.label(semibold_txt(&p, tr!("Frozen balances"), 13.0));
        for who in &page.frozen {
            frozen_row(ui, a, who, (unfreeze, destroy), open);
        }
        ui.add(muted_para(
            &p,
            tr!("Shown are those this wallet knows of; check others by “Check”."),
            12.0,
        ));
        check_field(ui, a, pst, check);
        // QA: the answer to «Check», under the field.
        if let Some((line, color)) = check_line(pst.check_said(page.checked.as_ref()), &p) {
            ui.label(txt(&line, 12.0, Weight::Medium, color));
        }
    }
}

/// One frozen balance: a lock, the identity, and «Unfreeze» / «Destroy» at the end of the row.
fn frozen_row(
    ui: &mut Ui,
    a: &mut Assets,
    who: &str,
    (unfreeze, destroy): (bool, bool),
    open: &mut Option<IssuerWindow>,
) {
    let p = a.p;
    egui::Frame::new()
        .stroke(egui::Stroke::new(1.0, p.line))
        .corner_radius(egui::CornerRadius::same(12))
        .inner_margin(egui::Margin::symmetric(14, 8))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.add(a.icons.icon("lock", p.muted, &p, 16.0));
                ui.label(txt(
                    &crate::i18n::own(&crate::text::whole(who)),
                    13.0,
                    Weight::Medium,
                    p.text,
                ));
                // The buttons at the end of the row, in reading order.
                let gap = ui.spacing().item_spacing.x;
                let mut w = 0.0;
                if unfreeze {
                    w += crate::components::button_width(ui, tr!("Unfreeze")) + gap;
                }
                if destroy {
                    w += crate::components::button_width(ui, tr!("Destroy")) + gap;
                }
                ui.add_space((ui.available_width() - w).max(0.0));
                if unfreeze && button(ui, a, tr!("Unfreeze"), ButtonKind::Secondary, None).clicked()
                {
                    *open = Some(IssuerWindow::Unfreeze(who.to_owned()));
                }
                if destroy
                    && button(ui, a, tr!("Destroy"), ButtonKind::DangerOutline, None).clicked()
                {
                    *open = Some(IssuerWindow::Destroy(who.to_owned()));
                }
            });
        });
}

/// The field and «Check» on one line (the designer's); «Check» puts the identity to ask
/// about in `check`.
fn check_field(ui: &mut Ui, a: &mut Assets, pst: &mut PageState, check: &mut Option<String>) {
    let p = a.p;
    let check_w = crate::components::button_width(ui, tr!("Check"));
    ui.horizontal(|ui| {
        let gap = ui.spacing().item_spacing.x;
        ui.scope(|ui| {
            ui.set_max_width((ui.available_width() - check_w - gap).max(120.0));
            // Its name for the reader: no label above it.
            crate::a11y::name_next_field(ui, tr!("Check an identity"));
            if text_field(
                ui,
                &p,
                "token-check",
                &mut pst.check,
                "@name",
                FieldKind::Text,
                |_| {},
            )
            .changed()
            {
                pst.check_typed();
            }
        });
        if button(ui, a, tr!("Check"), ButtonKind::Secondary, None).clicked() {
            *check = pst.check_asked();
        }
    });
}

/// Settings (M7): one framed list, a row each, the locked ones with a lock.
fn settings_list(
    ui: &mut Ui,
    a: &mut Assets,
    page: &TokenPage,
    row: &TokenRow,
    open: &mut Option<IssuerWindow>,
) {
    let p = a.p;
    let decimals = row.info.decimals;
    divider(ui, &p);
    ui.label(semibold_txt(&p, tr!("Settings"), 13.0));
    egui::Frame::new()
        .stroke(egui::Stroke::new(1.0, p.line))
        .corner_radius(egui::CornerRadius::same(12))
        .inner_margin(egui::Margin::symmetric(14, 10))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            for (i, s) in page.settings.iter().enumerate() {
                if i > 0 {
                    divider(ui, &p);
                }
                setting_row(ui, a, page, s, (state::name(&row.info), decimals), open);
            }
        });
}

/// One setting (M7): its name and who may change it on the left, what it is now on the right —
/// a button that opens its window where this identity may change it, a lock where nobody ever
/// can. Who may change it, and who decides that (the architect's Q4), are lines under the name,
/// text actions where this identity may change them.
fn setting_row(
    ui: &mut Ui,
    a: &mut Assets,
    page: &TokenPage,
    s: &SettingView,
    (name, decimals): (&str, u8),
    open: &mut Option<IssuerWindow>,
) {
    let p = a.p;
    let who_field = matches!(s.field, SettingField::Who(_));
    let value = setting_value(s, page, name, decimals);
    // The value opens its window: a Who field's value is who takes the action — its makers.
    let value_window = if who_field {
        (s.change_who == Right::Alone).then_some(SettingEdit::Makers)
    } else {
        (s.change == Right::Alone).then_some(SettingEdit::Value)
    };
    let label = if s.never || value.is_empty() {
        String::new()
    } else {
        value.clone()
    };
    // The right side's width, so the left one leaves room for it: the value, or «Change».
    let right_w = if !label.is_empty() {
        crate::components::button_width(ui, &label)
    } else if value_window.is_some() && !s.never {
        crate::components::button_width(ui, tr!("Change"))
    } else {
        0.0
    };
    ui.horizontal_top(|ui| {
        let gap = ui.spacing().item_spacing.x;
        let left = (ui.available_width() - right_w - gap).max(120.0);
        ui.vertical(|ui| {
            ui.set_width(left);
            ui.spacing_mut().item_spacing.y = 4.0;
            ui.label(semibold_txt(&p, &field_label_of(s.field), 13.0));
            if s.never {
                ui.label(muted_txt(
                    &p,
                    tr!("Can never change: “nobody” was chosen at creation"),
                    12.0,
                ));
                if !value.is_empty() {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 6.0;
                        ui.add(a.icons.icon("lock", p.muted, &p, 14.0));
                        ui.label(txt(&value, 12.0, Weight::Medium, p.muted));
                    });
                }
                return;
            }
            let may_who = s.change_who == Right::Alone;
            if !who_field {
                let who = format!(tr!("Who can change this: {}"), taker_text(&s.makers, page));
                if setting_line(ui, a, &who, may_who) {
                    *open = Some(IssuerWindow::Setting(s.field, SettingEdit::Makers));
                }
            }
            let admins = format!(tr!("Who decides who can: {}"), taker_text(&s.admins, page));
            if setting_line(ui, a, &admins, may_who) {
                *open = Some(IssuerWindow::Setting(s.field, SettingEdit::Admins));
            }
            if let Right::Group { needed, of } = s.change {
                ui.label(muted_txt(&p, &group_line(needed, of), 12.0));
            }
        });
        if !label.is_empty() {
            match value_window {
                Some(edit) => {
                    if button(ui, a, &label, ButtonKind::Secondary, None).clicked() {
                        *open = Some(IssuerWindow::Setting(s.field, edit));
                    }
                }
                None => {
                    ui.label(txt(&label, 13.0, Weight::Medium, p.text));
                }
            }
        } else if let Some(edit) = value_window.filter(|_| !s.never)
            && button(ui, a, tr!("Change"), ButtonKind::Secondary, None).clicked()
        {
            *open = Some(IssuerWindow::Setting(s.field, edit));
        }
    });
}

/// Whether this identity's mint has somewhere to go (the architect's): Platform mints to
/// the identity named in the mint, else to the rule's `NewTokensDestinationIdentity`, never to
/// the signer by itself. With no choice allowed and no destination there is no mint at all.
pub(super) fn mint_goes_somewhere(page: &TokenPage) -> bool {
    page.choose_destination || page.new_tokens_to.is_some()
}

/// A price per whole token, in duffs, as credits per smallest unit (1 duff = 1000 credits):
/// only one that divides exactly, so the price kept is the price typed (Should 2).
pub(super) fn per_unit_of(duffs: i64, decimals: u8) -> Option<u64> {
    let credits = u64::try_from(duffs).ok()?.checked_mul(1_000)?;
    let unit = 10u64.checked_pow(u32::from(decimals))?;
    (credits % unit == 0 && credits >= unit).then(|| credits / unit)
}

/// The price per whole token, in duffs, of `per_unit` credits per smallest unit.
pub(super) fn price_of(per_unit: u64, decimals: u8) -> i64 {
    let whole = u128::from(per_unit) * 10u128.pow(u32::from(decimals)) / 1_000;
    i64::try_from(whole).unwrap_or(i64::MAX)
}

/// The smallest step of a price per whole token, in duffs, with `decimals`.
pub(super) fn price_step(decimals: u8) -> i64 {
    price_of(1, decimals).max(1)
}

/// What the window asks for, built from what was typed; `None`: not ready. `me`: the shown
/// identity, where «Yourself» mints to.
fn op_of(form: &IssuerForm, decimals: u8, page: &TokenPage, me: Option<&str>) -> Option<IssuerOp> {
    op_typed(form, decimals, page, me).filter(|op| !unchanged(page, op))
}

/// A settings change to what is set already (the architect's): Platform would take the fee
/// for nothing, so there is no operation, and the window says «It is set this way already».
fn unchanged(page: &TokenPage, op: &IssuerOp) -> bool {
    let IssuerOp::Setting(change) = op else {
        return false;
    };
    let view = |f: SettingField| page.settings.iter().find(|s| s.field == f);
    match change {
        SettingChange::MaxSupply(max) => *max == page.max_supply,
        SettingChange::NewTokensTo(to) => *to == page.new_tokens_to,
        SettingChange::ChooseDestination(on) => *on == page.choose_destination,
        SettingChange::TradeMode(on) => *on == page.tradeable,
        SettingChange::Makers(f, who) => view(*f).is_some_and(|s| s.makers == *who),
        SettingChange::Admins(f, who) => view(*f).is_some_and(|s| s.admins == *who),
        SettingChange::Names(names) => same_names(names, &page.names),
    }
}

/// What was typed, whatever is set now.
fn op_typed(
    form: &IssuerForm,
    decimals: u8,
    page: &TokenPage,
    me: Option<&str>,
) -> Option<IssuerOp> {
    let amount = || state::typed(&form.amount, decimals).ok().filter(|a| *a > 0);
    let who = || form.checked_id().map(str::to_owned);
    Some(match &form.window {
        IssuerWindow::Mint => {
            let amount = amount()?;
            // Over the supply limit there is no mint; the line under it says why.
            if page
                .max_supply
                .is_some_and(|max| page.supply.saturating_add(amount) > max)
            {
                return None;
            }
            // «Yourself» names this identity; with no choice, the rule's destination.
            let to = if page.choose_destination {
                Some(if form.to_other {
                    who()?
                } else {
                    me?.to_owned()
                })
            } else if page.new_tokens_to.is_some() {
                None
            } else {
                return None;
            };
            IssuerOp::Mint { to, amount }
        }
        IssuerWindow::Burn => IssuerOp::Burn { amount: amount()? },
        IssuerWindow::Freeze => IssuerOp::Freeze { who: who()? },
        IssuerWindow::Unfreeze(w) => IssuerOp::Unfreeze { who: w.clone() },
        IssuerWindow::Destroy(w) => IssuerOp::DestroyFrozen { who: w.clone() },
        IssuerWindow::Pause => IssuerOp::Pause,
        IssuerWindow::Resume => IssuerOp::Resume,
        IssuerWindow::Price => IssuerOp::Price(match form.price_kind {
            0 => None,
            _ => {
                let mut tiers = Vec::new();
                for (from, price) in &form.tiers {
                    let from = if form.price_kind == 1 {
                        1
                    } else {
                        state::typed(from, decimals).ok()?
                    };
                    let price = crate::format::parse_amount(price).filter(|d| *d > 0)?;
                    // A price per whole token, kept per smallest unit in credits: exactly.
                    tiers.push((from, per_unit_of(price, decimals)?));
                    if form.price_kind == 1 {
                        break;
                    }
                }
                tiers.sort();
                Some(tiers)
            }
        }),
        IssuerWindow::Setting(field, edit) => IssuerOp::Setting(match (field, edit) {
            (SettingField::MaxSupply, SettingEdit::Value) => {
                SettingChange::MaxSupply(if form.amount.trim().is_empty() {
                    None
                } else {
                    let max = amount()?;
                    if max < page.supply {
                        return None;
                    }
                    Some(max)
                })
            }
            (SettingField::NewTokensTo, SettingEdit::Value) => {
                SettingChange::NewTokensTo(if form.who.is_empty() {
                    None
                } else {
                    Some(who()?)
                })
            }
            (SettingField::ChooseDestination, SettingEdit::Value) => {
                SettingChange::ChooseDestination(form.choice == 1)
            }
            (SettingField::TradeMode, SettingEdit::Value) => {
                SettingChange::TradeMode(form.choice == 1)
            }
            (SettingField::Names, SettingEdit::Value) => SettingChange::Names(names_typed(form)?),
            (field, SettingEdit::Makers | SettingEdit::Admins) => {
                let taker = match form.choice {
                    0 => Taker::NoOne,
                    1 => Taker::ContractOwner,
                    _ => Taker::Identity(who()?),
                };
                if *edit == SettingEdit::Makers {
                    SettingChange::Makers(*field, taker)
                } else {
                    SettingChange::Admins(*field, taker)
                }
            }
            _ => return None,
        }),
    })
}

/// The window's title.
fn window_title(w: &IssuerWindow, token: &str) -> String {
    let token = state::in_text(token);
    match w {
        IssuerWindow::Mint => format!(tr!("Mint {}"), token),
        IssuerWindow::Burn => format!(tr!("Burn {}"), token),
        IssuerWindow::Freeze => format!(tr!("Freeze a balance of {}"), token),
        IssuerWindow::Unfreeze(_) => format!(tr!("Unfreeze a balance of {}"), token),
        IssuerWindow::Destroy(_) => tr!("Destroy frozen funds").into(),
        IssuerWindow::Pause => format!(tr!("Pause {}"), token),
        IssuerWindow::Resume => format!(tr!("Resume {}"), token),
        IssuerWindow::Price => format!(tr!("Price of {}"), token),
        IssuerWindow::Setting(..) => format!(tr!("Settings of {}"), token),
    }
}

/// The names window's rows: a language each — its code (typed for one added here), the forms for
/// one and for many, «Remove» but for English — then «Add a language».
fn names_rows(ui: &mut Ui, a: &mut Assets, form: &mut IssuerForm) {
    let p = a.p;
    let fixed = form.names_from;
    let mut remove = None;
    let gap = ui.spacing().item_spacing.x;
    let remove_w = crate::components::button_width(ui, tr!("Remove"));
    for (i, n) in form.names.iter_mut().enumerate() {
        ui.horizontal(|ui| {
            let lang_w = 70.0;
            let form_w = ((ui.available_width() - lang_w - remove_w - 3.0 * gap) / 2.0).max(80.0);
            ui.scope(|ui| {
                // As wide in every row, so the names stand in columns.
                ui.set_min_width(lang_w);
                ui.set_max_width(lang_w);
                if i < fixed {
                    ui.label(txt(&n.lang, 13.0, Weight::Medium, p.text));
                } else {
                    crate::a11y::name_next_field(ui, tr!("Language"));
                    text_field(
                        ui,
                        &p,
                        &format!("token-name-lang-{i}"),
                        &mut n.lang,
                        "de",
                        FieldKind::Text,
                        |_| {},
                    );
                }
            });
            ui.scope(|ui| {
                ui.set_max_width(form_w);
                crate::a11y::name_next_field(ui, tr!("One"));
                text_field(
                    ui,
                    &p,
                    &format!("token-name-one-{i}"),
                    &mut n.one,
                    tr!("One"),
                    FieldKind::Text,
                    |_| {},
                );
            });
            ui.scope(|ui| {
                ui.set_max_width(form_w);
                crate::a11y::name_next_field(ui, tr!("Many"));
                text_field(
                    ui,
                    &p,
                    &format!("token-name-many-{i}"),
                    &mut n.many,
                    tr!("Many"),
                    FieldKind::Text,
                    |_| {},
                );
            });
            if n.lang != "en" && button(ui, a, tr!("Remove"), ButtonKind::Ghost, None).clicked() {
                remove = Some(i);
            }
        });
    }
    if let Some(i) = remove {
        form.names.remove(i);
        if i < form.names_from {
            form.names_from -= 1;
        }
    }
    if button(ui, a, tr!("Add a language"), ButtonKind::Ghost, None).clicked() {
        form.names.push(TokenName {
            lang: String::new(),
            one: String::new(),
            many: String::new(),
            capitalize: true,
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DEST: &str = "US517G5965aydkZ46HS38QLi7UQiSojurfbQfKCELFx";
    const OTHER: &str = "cGfHiC6Kgg3FpFZvgwGcswsCRtp4aBP2fzuXRQPizuN";

    fn resolved(name: &str, id: &str) -> Result<ResolvedName, CoreError> {
        Ok(ResolvedName {
            name: name.into(),
            identity_id: id.into(),
            display: None,
            profile: None,
            contact: None,
        })
    }

    fn page(choose: bool, to: Option<&str>, supply: u64, max: Option<u64>) -> TokenPage {
        TokenPage {
            token_id: "T".into(),
            supply,
            max_supply: max,
            owner: "Owner".into(),
            owner_is_me: true,
            actions: vec![(IssuerAction::Mint, Right::Alone)],
            paused: false,
            choose_destination: choose,
            new_tokens_to: to.map(Into::into),
            frozen: vec![],
            checked: None,
            tradeable: false,
            names: vec![],
            settings: vec![],
            read_ms: 0,
        }
    }

    /// Names: the typed rows as Platform takes them, an empty row dropped; none while Platform
    /// would refuse them, and none while they are the token's own.
    #[test]
    fn names_typed_are_an_operation_only_when_new_and_fit() {
        let name = |lang: &str, one: &str, many: &str| TokenName {
            lang: lang.into(),
            one: one.into(),
            many: many.into(),
            capitalize: true,
        };
        let mut p = page(true, None, 0, None);
        p.names = vec![name("en", "Coffee", "Coffees")];
        let mut form = IssuerForm::new(
            "T",
            IssuerWindow::Setting(SettingField::Names, SettingEdit::Value),
        );
        form.names = p.names.clone();
        assert!(op_of(&form, 2, &p, None).is_none(), "the token's own");
        form.names.push(name(" ru ", " Кофе ", "Кофе"));
        form.names.push(name("", "", ""));
        match op_of(&form, 2, &p, None) {
            Some(IssuerOp::Setting(SettingChange::Names(n))) => {
                assert_eq!(
                    n,
                    vec![name("en", "Coffee", "Coffees"), name("ru", "Кофе", "Кофе")]
                )
            }
            other => panic!("{other:?}"),
        }
        form.names[0].one = "Evo Coffee".into();
        assert!(op_of(&form, 2, &p, None).is_none(), "a space");
        form.names.remove(0);
        assert!(op_of(&form, 2, &p, None).is_none(), "no English");
    }

    /// The architect's: a change to what is set already is no operation — in the values
    /// and in who may change them; a real change is one.
    #[test]
    fn an_unchanged_setting_is_no_operation() {
        let mut p = page(true, Some(DEST), 0, Some(10_000));
        p.settings = vec![SettingView {
            field: SettingField::MaxSupply,
            makers: Taker::ContractOwner,
            admins: Taker::ContractOwner,
            change: Right::Alone,
            change_who: Right::Alone,
            never: false,
            to_no_one_allowed: true,
        }];
        let setting = |field, edit, f: &dyn Fn(&mut IssuerForm)| {
            let mut form = IssuerForm::new("T", IssuerWindow::Setting(field, edit));
            f(&mut form);
            if form.sync_recipient(&p) {
                assert!(form.check_recipient().is_none());
                assert_eq!(form.checked_id(), Some(form.who.as_str()));
            }
            op_of(&form, 2, &p, None)
        };
        let v = SettingEdit::Value;
        // The limit: 100.00 is set.
        assert!(setting(SettingField::MaxSupply, v, &|f| f.amount = "100".into()).is_none());
        assert!(setting(SettingField::MaxSupply, v, &|f| f.amount = "200".into()).is_some());
        // Where new tokens go: DEST is set.
        assert!(setting(SettingField::NewTokensTo, v, &|f| f.who = DEST.into()).is_none());
        assert!(setting(SettingField::NewTokensTo, v, &|f| f.who = OTHER.into()).is_some());
        // The minter chooses: on now.
        assert!(setting(SettingField::ChooseDestination, v, &|f| f.choice = 1).is_none());
        assert!(setting(SettingField::ChooseDestination, v, &|f| f.choice = 0).is_some());
        // Trading: off now.
        assert!(setting(SettingField::TradeMode, v, &|f| f.choice = 0).is_none());
        assert!(setting(SettingField::TradeMode, v, &|f| f.choice = 1).is_some());
        // Who may change the limit: the contract owner now.
        let makers = SettingEdit::Makers;
        assert!(setting(SettingField::MaxSupply, makers, &|f| f.choice = 1).is_none());
        assert!(setting(SettingField::MaxSupply, makers, &|f| f.choice = 0).is_some());
        let admins = SettingEdit::Admins;
        assert!(setting(SettingField::MaxSupply, admins, &|f| f.choice = 1).is_none());
        assert!(
            setting(SettingField::MaxSupply, admins, &|f| {
                f.choice = 2;
                f.who = OTHER.into();
            })
            .is_some()
        );
    }

    fn mint(amount: &str, to_other: bool) -> IssuerForm {
        let mut form = IssuerForm::new("T", IssuerWindow::Mint);
        form.amount = amount.into();
        form.to_other = to_other;
        form.who = "@bob".into();
        form
    }

    /// «Yourself» names this identity; no choice — the rule's destination; neither —
    /// no mint and no button.
    #[test]
    fn a_mint_names_where_it_goes() {
        let me = Some("Me111");
        let to = |op: Option<IssuerOp>| match op {
            Some(IssuerOp::Mint { to, .. }) => Some(to),
            _ => None,
        };
        let free = page(true, None, 0, None);
        assert_eq!(
            to(op_of(&mint("1", false), 2, &free, me)),
            Some(Some("Me111".into()))
        );
        let mut other = mint("1", true);
        assert_eq!(to(op_of(&other, 2, &free, me)), None);
        other.sync_recipient(&free);
        assert!(
            matches!(other.check_recipient(), Some(Command::ResolveName { name }) if name == "@bob")
        );
        assert_eq!(to(op_of(&other, 2, &free, me)), None);
        other.on_resolved("@bob", &resolved("bob", DEST));
        assert_eq!(to(op_of(&other, 2, &free, me)), Some(Some(DEST.into())));
        other.to_other = false;
        other.sync_recipient(&free);
        assert_eq!(to(op_of(&other, 2, &free, me)), Some(Some("Me111".into())));
        other.to_other = true;
        other.sync_recipient(&free);
        assert_eq!(to(op_of(&other, 2, &free, me)), None);
        let ruled = page(false, Some("Dest"), 0, None);
        assert_eq!(to(op_of(&mint("1", false), 2, &ruled, me)), Some(None));
        let nowhere = page(false, None, 0, None);
        assert_eq!(to(op_of(&mint("1", false), 2, &nowhere, me)), None);
        assert!(!mint_goes_somewhere(&nowhere));
        assert!(mint_goes_somewhere(&free) && mint_goes_somewhere(&ruled));
    }

    /// The limit 100.00, 90.00 out — 10.00 is a mint, 20.00 is none.
    #[test]
    fn a_mint_over_the_limit_is_no_operation() {
        let limited = page(true, None, 9_000, Some(10_000));
        assert!(op_of(&mint("10", false), 2, &limited, Some("Me")).is_some());
        assert!(op_of(&mint("20", false), 2, &limited, Some("Me")).is_none());
    }

    /// The designer's M7: a who-window opens on the taker as it is now.
    #[test]
    fn a_who_window_opens_on_who_it_is_now() {
        let mut form = IssuerForm::new(
            "T",
            IssuerWindow::Setting(SettingField::MaxSupply, SettingEdit::Makers),
        );
        form.choose_taker(&Taker::NoOne);
        assert_eq!(form.choice, 0);
        form.choose_taker(&Taker::ContractOwner);
        assert_eq!(form.choice, 1);
        form.choose_taker(&Taker::Identity(DEST.into()));
        assert_eq!((form.choice, form.who.as_str()), (2, DEST));
        form.sync_recipient(&page(true, None, 0, None));
        assert!(form.check_recipient().is_none());
        assert!(
            op_of(&form, 2, &page(true, None, 0, None), None).is_some_and(|op| !op.needs_tick()),
            "no tick but for «nobody»"
        );
    }

    /// The issuer queues a command, then App::send_commands records the dispatch.
    fn dispatch_check(tokens: &mut TokensState) -> Option<String> {
        let Command::ResolveName { name } = tokens.check_issuer_recipient()? else {
            panic!("expected a name check");
        };
        tokens.on_resolving(&name);
        Some(name)
    }

    #[test]
    fn an_answer_shared_with_another_screen_never_selects_an_identity() {
        let p = page(true, None, 0, None);
        let mut tokens = TokensState::default();
        let mut form = mint("1", true);
        form.sync_recipient(&p);
        tokens.issuer = Some(form);
        // A lookup from another screen is still in flight when the issuer opens.
        tokens.on_resolving("@bob");
        tokens.on_resolved("@bob", &Err(CoreError::NotSynced));
        assert!(dispatch_check(&mut tokens).is_none());
        tokens.on_resolved("@bob", &resolved("bob", OTHER));
        assert_eq!(tokens.issuer.as_ref().unwrap().checked_id(), None);
        // A second screen also asks while our own check is pending. Neither
        // answer can safely be attributed to this window, regardless of order.
        assert!(dispatch_check(&mut tokens).is_some());
        tokens.on_resolving("@bob");
        for id in [OTHER, DEST] {
            tokens.on_resolved("@bob", &resolved("bob", id));
            let form = tokens.issuer.as_ref().unwrap();
            assert_eq!(form.checked_id(), None);
            assert_eq!(op_of(form, 2, &p, None), None);
        }
        tokens.on_resolving("@bob");
        tokens.on_resolved("@bob", &resolved("bob", OTHER));
        assert_eq!(tokens.issuer.as_ref().unwrap().checked_id(), None);
        assert!(dispatch_check(&mut tokens).is_some());
        tokens.on_resolved("@bob", &resolved("bob", DEST));
        assert_eq!(tokens.issuer.as_ref().unwrap().checked_id(), Some(DEST));
    }

    #[test]
    fn a_name_check_survives_the_sync_notice_but_not_a_final_refusal() {
        let p = page(true, None, 0, None);
        let mut tokens = TokensState::default();
        let mut form = mint("1", true);
        form.sync_recipient(&p);
        tokens.issuer = Some(form);
        let op = |t: &TokensState| op_of(t.issuer.as_ref().unwrap(), 2, &p, None);

        for refusal in [CoreError::NameNotFound, CoreError::NotSynced] {
            assert!(dispatch_check(&mut tokens).is_some());
            tokens.on_resolved("@bob", &Err(CoreError::NotSynced));
            assert!(dispatch_check(&mut tokens).is_none());
            assert_eq!(op(&tokens), None);
            tokens.on_resolved("@bob", &Err(refusal));
            tokens.on_resolved("@bob", &resolved("bob", OTHER));
            assert_eq!(op(&tokens), None);
        }
        assert!(dispatch_check(&mut tokens).is_some());
        tokens.on_resolved("@bob", &Err(CoreError::NotSynced));
        tokens.on_resolved("@bob", &resolved("bob", DEST));
        assert_eq!(
            op(&tokens),
            Some(IssuerOp::Mint {
                to: Some(DEST.into()),
                amount: 100
            })
        );
    }

    #[test]
    fn forgetting_a_wallet_discards_the_form_and_waits_out_its_lookup() {
        use crate::screen_state::{ScreenState, Why};
        let p = page(true, None, 0, None);
        let open = || {
            let mut form = mint("1", true);
            form.sync_recipient(&p);
            Some(form)
        };
        for why in [Why::Lock, Why::IdentitySwitch, Why::WalletSwitch] {
            for syncing in [false, true] {
                let mut tokens = TokensState {
                    issuer: open(),
                    ..Default::default()
                };
                assert!(dispatch_check(&mut tokens).is_some());
                if syncing {
                    tokens.on_resolved("@bob", &Err(CoreError::NotSynced));
                }
                let old = tokens.issuer.as_mut().unwrap();
                old.flow.password.type_in("synthetic");
                old.understood = true;
                tokens.forget(why);
                assert!(tokens.issuer.is_none());
                assert!(!tokens.name_lookups.get("@bob").unwrap().issuer);
                tokens.issuer = open();
                assert!(dispatch_check(&mut tokens).is_none());
                tokens.on_resolved("@bob", &resolved("bob", OTHER));
                let form = tokens.issuer.as_ref().unwrap();
                assert!(!form.flow.password.ready(true));
                assert!(!form.understood);
                assert_eq!(form.checked_id(), None);
                assert_eq!(op_of(form, 2, &p, None), None);
                assert!(dispatch_check(&mut tokens).is_some());
                assert_eq!(tokens.issuer.as_ref().unwrap().checked_id(), None);
                tokens.on_resolved("@bob", &resolved("bob", DEST));
                let form = tokens.issuer.as_ref().unwrap();
                assert_eq!(form.checked_id(), Some(DEST));
                assert_eq!(
                    op_of(form, 2, &p, None),
                    Some(IssuerOp::Mint {
                        to: Some(DEST.into()),
                        amount: 100,
                    })
                );
            }
        }
    }

    #[test]
    fn reopening_after_a_sync_notice_does_not_inherit_the_old_answer() {
        let p = page(true, None, 0, None);
        let open = || {
            let mut form = mint("1", true);
            form.sync_recipient(&p);
            Some(form)
        };
        let mut tokens = TokensState {
            issuer: open(),
            ..Default::default()
        };
        assert!(dispatch_check(&mut tokens).is_some());
        tokens.on_resolved("@bob", &Err(CoreError::NotSynced));
        tokens.issuer = open();
        assert!(dispatch_check(&mut tokens).is_none());
        tokens.on_resolved("@bob", &resolved("bob", OTHER));
        let form = tokens.issuer.as_ref().unwrap();
        assert_eq!(form.checked_id(), None);
        assert_eq!(op_of(form, 2, &p, None), None);
        assert!(dispatch_check(&mut tokens).is_some());
        tokens.on_resolved("@bob", &resolved("bob", DEST));
        assert_eq!(tokens.issuer.as_ref().unwrap().checked_id(), Some(DEST));
    }

    #[test]
    fn returning_to_a_name_waits_out_the_old_lookup_before_a_fresh_check() {
        let p = page(true, None, 0, None);
        let mut tokens = TokensState {
            issuer: Some(mint("1", true)),
            ..Default::default()
        };
        let edit = |tokens: &mut TokensState, input: &str| {
            let form = tokens.issuer.as_mut().unwrap();
            form.who = input.into();
            form.sync_recipient(&p);
        };
        edit(&mut tokens, "@bob");
        assert!(dispatch_check(&mut tokens).is_some());
        tokens.on_resolved("@bob", &Err(CoreError::NotSynced));
        edit(&mut tokens, "@alice");
        assert!(dispatch_check(&mut tokens).is_some());
        edit(&mut tokens, "@bob");
        assert!(dispatch_check(&mut tokens).is_none());
        tokens.on_resolved("@bob", &resolved("bob", OTHER));
        tokens.on_resolved("@alice", &resolved("alice", OTHER));
        assert_eq!(tokens.issuer.as_ref().unwrap().checked_id(), None);
        assert!(dispatch_check(&mut tokens).is_some());
        tokens.on_resolved("@bob", &resolved("bob", DEST));
        assert_eq!(tokens.issuer.as_ref().unwrap().checked_id(), Some(DEST));
    }

    #[test]
    fn a_freeze_accepts_only_the_answer_for_the_current_input() {
        let p = page(true, None, 0, None);
        let mut form = IssuerForm::new("T", IssuerWindow::Freeze);
        form.who = "@alice".into();
        form.sync_recipient(&p);
        assert!(form.check_recipient().is_some());
        form.who = " @Bob.dash ".into();
        form.on_resolved("@alice", &resolved("alice", OTHER));
        assert!(op_of(&form, 2, &p, None).is_none());
        form.sync_recipient(&p);
        assert!(
            matches!(form.check_recipient(), Some(Command::ResolveName { name }) if name == "@Bob.dash")
        );
        form.on_resolved("@alice", &resolved("alice", OTHER));
        assert!(op_of(&form, 2, &p, None).is_none());
        form.on_resolved("@Bob.dash", &resolved("bob", DEST));
        form.on_resolved("@Bob.dash", &resolved("bob", OTHER));
        assert_eq!(
            op_of(&form, 2, &p, None),
            Some(IssuerOp::Freeze { who: DEST.into() })
        );
        form.who = "@alice".into();
        assert!(op_of(&form, 2, &p, None).is_none());
        form.sync_recipient(&p);
        form.on_resolved("@alice", &resolved("alice", OTHER));
        assert!(op_of(&form, 2, &p, None).is_none());
    }

    #[test]
    fn an_unchecked_destination_never_clears_the_setting() {
        let p = page(true, Some(DEST), 0, None);
        let mut form = IssuerForm::new(
            "T",
            IssuerWindow::Setting(SettingField::NewTokensTo, SettingEdit::Value),
        );
        let operation = |form: &IssuerForm| op_of(form, 2, &p, None);
        assert_eq!(
            operation(&form),
            Some(IssuerOp::Setting(SettingChange::NewTokensTo(None)))
        );
        for invalid in [
            "alice",
            "@a",
            " ",
            &DEST[1..],
            &"z".repeat(44),
            &"1".repeat(43),
            &"O".repeat(44),
        ] {
            form.who = invalid.into();
            form.sync_recipient(&p);
            assert!(form.check_recipient().is_none());
            assert_eq!(operation(&form), None, "{invalid}");
        }
        form.who = "@bob".into();
        form.sync_recipient(&p);
        assert!(form.check_recipient().is_some());
        assert_eq!(operation(&form), None);
        form.on_resolved("@bob", &Err(CoreError::NameNotFound));
        assert_eq!(operation(&form), None);
        assert!(form.check_recipient().is_some());
        form.on_resolved("@bob", &resolved("bob", DEST));
        assert_eq!(form.checked_id(), Some(DEST));
        assert_eq!(operation(&form), None, "already set");
        form.who = OTHER.into();
        form.sync_recipient(&p);
        assert_eq!(operation(&form), None);
        assert!(form.check_recipient().is_none());
        assert_eq!(
            operation(&form),
            Some(IssuerOp::Setting(SettingChange::NewTokensTo(Some(
                OTHER.into()
            ))))
        );
    }

    #[test]
    fn a_rule_is_handed_to_the_checked_identity() {
        let p = page(true, None, 0, None);
        let field = SettingField::MaxSupply;
        let taker = Taker::Identity(DEST.into());
        for (edit, change) in [
            (
                SettingEdit::Makers,
                SettingChange::Makers(field, taker.clone()),
            ),
            (SettingEdit::Admins, SettingChange::Admins(field, taker)),
        ] {
            let mut form = IssuerForm::new("T", IssuerWindow::Setting(field, edit));
            form.choice = 2;
            form.who = "@bob".into();
            form.sync_recipient(&p);
            assert!(form.check_recipient().is_some());
            assert!(op_of(&form, 2, &p, None).is_none());
            form.on_resolved("@bob", &resolved("bob", DEST));
            assert_eq!(op_of(&form, 2, &p, None), Some(IssuerOp::Setting(change)));
            form.choice = 1;
            form.sync_recipient(&p);
            form.choice = 2;
            form.sync_recipient(&p);
            assert!(op_of(&form, 2, &p, None).is_none());
        }
    }

    /// 2 Decimals, 0.0001 DASH a token — 100 000 credits a unit; 8 decimals, the
    /// same price — no operation, and the step said is 0.001 DASH.
    #[test]
    fn a_price_is_kept_exactly_or_not_at_all() {
        let mut form = IssuerForm::new("T", IssuerWindow::Price);
        form.price_kind = 1;
        form.tiers = vec![(String::new(), "0.0001".into())];
        let p = page(true, None, 0, None);
        match op_of(&form, 2, &p, None) {
            Some(IssuerOp::Price(Some(tiers))) => assert_eq!(tiers, vec![(1, 100_000)]),
            other => panic!("{other:?}"),
        }
        assert!(op_of(&form, 8, &p, None).is_none());
        assert_eq!(per_unit_of(10_000, 2), Some(100_000));
        assert_eq!(per_unit_of(10_000, 8), None);
        assert_eq!(price_step(8), 100_000, "0.001 DASH");
        assert_eq!(price_of(100_000, 2), 10_000, "worked back: 0.0001 DASH");
        assert_eq!(price_step(2), 1, "any duff");
    }

    /// A failed read ends «Reading…»: the page says so and tries again by itself after
    /// 5, 15 and 45 s, then only on «Try again». A failure already taken changes nothing.
    #[test]
    fn a_page_that_cannot_be_read_says_so_and_tries_again_later_each_time() {
        use std::time::{Duration, Instant};
        let mut pst = super::PageState::new("T");
        let t0 = Instant::now();
        assert!(!pst.on_reads(None, t0));
        assert!(!pst.failed(), "reading");
        assert!(!pst.on_reads(Some(1), t0), "not at once");
        assert!(pst.failed());
        assert_eq!(pst.retry_at, Some(t0 + Duration::from_secs(5)));
        assert!(!pst.on_reads(Some(1), t0 + Duration::from_secs(4)));
        assert!(
            pst.on_reads(Some(1), t0 + Duration::from_secs(5)),
            "after 5 s"
        );
        assert!(!pst.failed(), "reading again");
        let t1 = t0 + Duration::from_secs(8);
        assert!(!pst.on_reads(Some(2), t1));
        assert!(pst.failed());
        assert_eq!(pst.retry_at, Some(t1 + Duration::from_secs(15)), "later");
        pst.try_again();
        assert!(!pst.failed(), "«Try again»: reading");
        assert!(!pst.on_reads(Some(3), t1));
        assert_eq!(pst.retry_at, Some(t1 + Duration::from_secs(45)));
        pst.try_again();
        assert!(!pst.on_reads(Some(4), t1));
        assert!(pst.failed());
        assert_eq!(pst.retry_at, None, "then only on «Try again»");
    }

    /// Should: reopened after three failures, the page reads, and does not
    /// say «could not be read» nor wait 45 s for a failure of the earlier visit; a new one counts.
    #[test]
    fn a_page_reopened_after_failures_reads_again() {
        use std::time::{Duration, Instant};
        let mut pst = super::PageState::new("T");
        let t0 = Instant::now();
        pst.opened(Some(3));
        assert!(!pst.on_reads(Some(3), t0));
        assert!(!pst.failed(), "reading");
        assert_eq!(pst.retry_at, None, "no 45 s wait");
        assert!(!pst.on_reads(Some(4), t0));
        assert!(pst.failed(), "a failure after opening");
        assert_eq!(
            pst.retry_at,
            Some(t0 + Duration::from_secs(5)),
            "the first since opening: 5 s"
        );
        let mut fresh = super::PageState::new("U");
        fresh.opened(None);
        assert!(!fresh.on_reads(Some(1), t0));
        assert_eq!(fresh.retry_at, Some(t0 + Duration::from_secs(5)));
    }

    /// QA: an empty «Check» asks nothing and says so; the answer to what was sent is
    /// kept until the field changes; one for other text is not taken; a failed read drops the
    /// question.
    #[test]
    fn check_asks_only_for_text_and_keeps_its_answer() {
        let answer = |asked: &str, answer| FrozenCheck {
            asked: asked.into(),
            answer,
        };
        let mut pst = super::PageState::new("T");
        pst.check = "  ".into();
        assert_eq!(pst.check_asked(), None);
        assert_eq!(pst.check_said(None), Some(CheckSaid::Empty));
        pst.check = " @kestrel ".into();
        pst.check_typed();
        assert_eq!(pst.check_said(None), None);
        assert_eq!(pst.check_asked().as_deref(), Some("@kestrel"));
        assert_eq!(pst.check_said(None), Some(CheckSaid::Checking));
        let other = answer("@other", FrozenAnswer::Frozen);
        assert_eq!(pst.check_said(Some(&other)), Some(CheckSaid::Checking));
        let mine = answer("@kestrel", FrozenAnswer::NotFrozen);
        assert_eq!(
            pst.check_said(Some(&mine)),
            Some(CheckSaid::Answer(mine.clone()))
        );
        assert_eq!(pst.check_said(None), Some(CheckSaid::Answer(mine)));
        pst.check_typed();
        assert_eq!(pst.check_said(None), None);
        assert!(pst.check_asked().is_some());
        pst.failures_seen = 1;
        assert_eq!(pst.check_said(None), None, "the failure is said instead");
    }
}

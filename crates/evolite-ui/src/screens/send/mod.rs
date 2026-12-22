//! 03 · Send: the form on the left (source, recipient, amount, fee) and the summary on
//! the right. Balances and fees come from the core; a name is resolved by the core (DPNS);
//! "Check and send" shows the payment once more (the full address) before the core
//! signs it, then the network's answer.

mod coins;
mod confirm;
pub(super) mod core_address;
mod currency;
mod fee;
mod form;
pub(crate) mod many;
mod mixed;
mod note;
mod recipient;
mod source;

use confirm::*;
use form::*;
use mixed::*;
pub use note::*;
use recipient::*;
use source::*;

use super::txt;
use crate::components::{
    Assets, ButtonKind, CardColumn, FieldKind, button, button_enabled, card, divider, field_label,
    from_columns, kv_row, notice, option_card_dim_in, option_card_in, option_card_width,
    page_header, pill, text_field,
};
use crate::context::Ctx;
use crate::text::name_problem;
use crate::theme::{Weight, mono, sans};
use egui::{Align, Layout, Margin, Stroke, Ui, vec2};
use evolite_api::{
    Activity, ActivityKind, Command, ContactState, CoreError, Duffs, ResolvedName, SavedAddress,
    SentPayment, Source, Spend, Timestamp, Wallet,
};
use zeroize::Zeroize;

pub struct SendForm {
    /// The source chosen, as its place in the list on screen ([`sources`]).
    pub source: usize,
    /// A source asked for by its kind: the list depends on the wallet (: «Mixed» after
    /// Core only with mixed coins), so it is found there on the next frame.
    pub want: Option<Source>,
    pub recipient: String,
    pub amount: String,
    /// The example amount in `amount` until the person changes it (`format::fill_suggested`).
    pub suggested: Option<i64>,
    /// "Max" put the amount there and the person has not changed it since: it follows the
    /// source (and its fee) chosen after it, instead of staying the last source's (№6).
    pub max: bool,
    /// The name last sent to the core for resolving, and its answer.
    pub asked: String,
    pub resolution: Option<Result<ResolvedName, CoreError>>,
    /// When [`Self::asked`] went to the core: a long silence is said in words.
    pub asked_at: Option<std::time::Instant>,
    /// The payment shown for a last look before signing.
    pub confirming: bool,
    /// Payments signed and with the network; each answer comes as `Event::Sent`. The form is free
    /// meanwhile: a payment on its way is in the history as "Being sent".
    pub waiting: u32,
    /// The number of the last payment handed to the core: its answer ([`Event::Sent`]) is told
    /// from an earlier one's by it (ids only grow, also across a form replaced).
    pub last_payment: u64,
    /// Payment numbers survive a wallet switch. Replies up to this number
    /// belong to earlier wallets, even after this form is replaced again.
    pub(crate) previous_wallet_last_payment: Option<u64>,
    /// A signed identity-to-name payment; an unknown outcome closes the old payment form.
    pub(crate) signed_identity_payment: Option<u64>,
    /// The last payment whose own answer has come: after it an earlier one's changes nothing.
    pub last_answered: u64,
    pub(crate) outstanding_credit: std::collections::BTreeMap<u64, (String, Duffs, Option<String>)>,
    pub(crate) credit_message_owner: Option<u64>,
    pub(crate) settled_credit: Option<(u64, String, evolite_api::Settled)>,
    /// The amount as typed for the last payment signed: cleared from the form at once, put back
    /// if the core refuses it.
    pub signed: String,
    /// The recipient of the last payment signed: its answer clears "To" while it still holds
    /// it (№7), and says which kind of payment the answer is about.
    pub sent_to: String,
    /// The name being typed for the recipient's address, to keep it in the address book.
    pub naming: Option<String>,
    /// The address book's answer to the last save or removal, when it refused.
    pub book_error: Option<CoreError>,
    pub result: Option<Result<SentPayment, CoreError>>,
    /// "Password for every payment": typed in the confirmation, wiped once answered or closed
    /// (: kept for a correction when the core says it is wrong).
    pub password: crate::secret::Secret<String>,
    /// FR-7: what the payment in the last look sends, when that asks the tick (more
    /// than the threshold, on mainnet); the tick, for that amount as it is.
    pub large: Option<Duffs>,
    pub large_ticked: bool,
    /// The recipient `large` was for: another one takes the tick off (review).
    pub large_to: String,
    /// «Custom» as typed (R-9).
    pub fee_custom: String,
    /// The last look stays open on the core's answer for this password: when it was
    /// sent, so a slow answer stops holding the dialog after [`SIGNING_HOLD`].
    pub signing: Option<std::time::Instant>,
    /// The core said this password is wrong: said at the field, until it changes.
    pub password_wrong: bool,
    /// That answer has come: the password field takes the focus again, once.
    pub refocus_password: bool,
    /// A refusal has just come with the dialog closed: its line is brought into view, once.
    pub reveal_result: bool,
    /// "Add to contacts" from here went to the core, no answer yet; then its answer.
    pub contact_result: Option<Result<(), CoreError>>,
    pub(crate) reviewed_contact: Option<evolite_api::ContactTerms>,
    /// "Password for every payment" for that request: it spends credits too.
    /// «Add to contacts»: its password, sent once, its own answer only.
    pub contact_flow: crate::components::spend_flow::SpendFlow<Option<evolite_api::ContactTerms>>,
    /// The recipient whose Core address the core was asked for (the last look before
    /// signing), and its answer: the address the payment will go to.
    pub previewed: String,
    pub preview: Option<Result<String, CoreError>>,
    /// What the current rendered route actually asks for before showing its recipient.
    #[cfg(all(test, demo_core, feature = "dev-tools"))]
    pub(crate) word_route: Option<(Source, bool)>,
    /// «Coins»: the coins chosen for a payment from Core, and the dialog.
    pub coins: coins::CoinPick,
    /// «Mixed»: the core's plan for the amount typed, and the excess agreed to.
    pub mixed: mixed::MixedPay,
    /// "Note · only for you": kept with the payment on this computer, never sent.
    pub note: String,
    /// The last change was cut to what a note holds: N4 shows until the next change.
    pub note_cut: bool,
    /// The note of the last payment signed: cleared from the form with the amount, put back
    /// if the core refuses the payment (AC-A3).
    pub signed_note: String,
    /// «Max» was on for the last payment signed: off while its answer comes (nothing fills the
    /// amount from a balance it is leaving), back on if the core refuses.
    pub signed_max: bool,
    /// The QR button's menu and its scan.
    pub scanner: crate::qr_scan::Scanner,
    /// The line under «To» after a QR or a pasted `dash:` link, and the «To» it is about:
    /// gone once «To» holds anything else.
    pub qr: Option<crate::components::QrNote>,
    pub qr_about: String,
    /// The note a `dash:` link brought (`label`, else `message`, FR-7): put in «Note», and while
    /// the note is still it, «Check the payment» says it is from the link.
    pub link_note: Option<String>,
    /// The amount a `dash:` link brought, the same way: the next code takes it away unless
    /// the person changed it.
    pub link_amount: Option<Duffs>,
    /// The amount is typed in the currency of «Fiat rate»: kept for the session,
    /// through a lock too (behaviour 2–3).
    pub in_currency: bool,
    /// What the field holds in the currency, and the amount in DASH it was last in step with.
    pub fiat: String,
    pub fiat_for: String,
    /// The amount was typed in the currency: the amount in DASH follows the rate until the
    /// last look (R-3).
    pub fiat_typed: bool,
    /// The names suggested under «To» once it starts with «@», and their rows for
    /// this frame.
    pub names: crate::components::name_suggest::NameSuggest,
    pub name_rows: Vec<crate::components::name_suggest::Row>,
    /// «To»'s widget id as last drawn: whether it has the focus.
    pub to_field: Option<egui::Id>,
    /// A payment to several — its rows in place of «To» and «Amount».
    pub many: Option<many::Many>,
}

impl SendForm {
    /// An empty form, for a real wallet.
    pub fn empty() -> Self {
        Self {
            recipient: String::new(),
            amount: String::new(),
            suggested: None,
            ..Self::default()
        }
    }

    /// A form paying from `source` to `to`: "Withdraw to Core" (credits to the wallet's own Core
    /// address), "Transfer" (credits, the recipient to type).
    pub fn paying(source: Source, to: String) -> Self {
        Self {
            want: Some(source),
            recipient: to,
            ..Self::empty()
        }
    }

    /// Pay from `source`, wherever it stands in the list: on the next frame.
    pub fn pick(&mut self, source: Source) {
        self.want = Some(source);
        self.result = None;
    }

    /// `next` in place of this form. Payments still with the network stay counted: the form
    /// goes on saying that their answer is coming (and about which kind of payment).
    pub fn replace(&mut self, mut next: SendForm) {
        // Keep the ask and signed pair, never the closed confirmation or its password.
        if self.contact_flow.waiting() {
            next.reviewed_contact = None;
            self.contact_flow.password.forget();
            std::mem::swap(&mut self.contact_flow, &mut next.contact_flow);
        }
        let waiting = self.waiting;
        let last_payment = self.last_payment;
        let last_answered = self.last_answered;
        let sent_to = std::mem::take(&mut self.sent_to);
        let in_currency = self.in_currency;
        *self = SendForm {
            waiting,
            last_payment,
            previous_wallet_last_payment: self.previous_wallet_last_payment,
            last_answered,
            credit_message_owner: self.credit_message_owner,
            outstanding_credit: std::mem::take(&mut self.outstanding_credit),
            sent_to,
            in_currency,
            ..next
        };
    }

    /// The wallet locked: what was typed and shown goes with it (№7) — the recipient,
    /// the amount, the last answer; a payment waiting for its last look is not signed after the
    /// next unlock with what was on screen before. One already with the network keeps waiting
    /// for its answer.
    pub fn on_lock(&mut self) {
        self.password.zeroize();
        self.signed.zeroize();
        // The note is the person's too: not left in memory after a lock (AC-T6).
        self.note.zeroize();
        self.signed_note.zeroize();
        if let Some(note) = &mut self.link_note {
            note.zeroize();
        }
        self.outstanding_credit.clear();
        self.credit_message_owner = None;
        self.contact_flow.forget();
        self.replace(SendForm::empty());
    }

    pub fn on_contact_done(&mut self, ask: Option<u64>, result: &Result<(), CoreError>) {
        // While waiting only the original form retains its reviewed pair. A replacement
        // cannot review another request until this one has received its own answer.
        let original = self.reviewed_contact.is_some()
            && self.contact_flow.signed() == Some(&self.reviewed_contact);
        if !self.contact_flow.on_done(ask, result) {
            return;
        }
        if !original {
            // The old confirmation was already closed. Contacts owns the public
            // wait for its signed identity even when the answer is unclear.
            self.contact_flow.forget();
            return;
        }
        let _ = self.contact_flow.take_result();
        // The shared pair timer owns this notice, including its expiry. The
        // recipient in this form may no longer be the one that was submitted.
        self.contact_result = match result {
            Err(CoreError::PrivateContact(evolite_api::PrivateContactError::PublicPending)) => None,
            _ => Some(result.clone()),
        };
        if result.is_ok()
            || matches!(
                result,
                Err(CoreError::PrivateContact(
                    evolite_api::PrivateContactError::Changed
                ))
            )
        {
            // Asked again: the answer now says where the name stands among the contacts.
            self.asked.clear();
        }
    }

    fn track_credit(&mut self, to: String, amount: Duffs, payer: Option<String>) {
        let payment = (to, amount, payer);
        self.credit_message_owner = self
            .outstanding_credit
            .iter()
            .find(|(_, older)| *older == &payment)
            .map(|(id, _)| *id);
        self.outstanding_credit.insert(self.last_payment, payment);
    }

    pub fn on_settled(&mut self, id: u64, outcome: evolite_api::Settled) {
        if outcome == evolite_api::Settled::NotKnown {
            return;
        }
        if let Some((to, _, _)) = self.outstanding_credit.remove(&id) {
            self.settled_credit = Some((id, to, outcome));
            if self.credit_message_owner == Some(id) {
                self.result = None;
            }
            self.reveal_result = true;
        }
    }

    pub fn on_sent(&mut self, id: u64, result: &Result<SentPayment, CoreError>) {
        if id > self.last_payment
            || self
                .previous_wallet_last_payment
                .is_some_and(|last| id <= last)
        {
            return;
        }
        if id == self.last_payment {
            self.credit_message_owner = match result {
                Err(CoreError::Unclear) => Some(id),
                Err(CoreError::PaymentOnItsWay) => self.credit_message_owner,
                _ => None,
            };
        }
        if !matches!(result, Err(CoreError::Unclear)) {
            self.outstanding_credit.remove(&id);
        }
        // A later verdict belongs to the closed confirmation. Preserve the new draft.
        if self.signed_identity_payment == Some(id) && self.last_answered == id {
            self.result = Some(result.clone());
            self.reveal_result = result.is_err();
            return;
        }
        self.waiting = self.waiting.saturating_sub(1);
        // What the form holds (the amount, the note, the recipient) is the last payment's.
        let last = id == self.last_payment;
        // An earlier payment's answer, after the last one's: that line and that form stay.
        if !last && self.last_answered == self.last_payment {
            return;
        }
        if last {
            self.last_answered = id;
        }
        // The last look was held open for this answer.
        let held = last && self.signing.take().is_some();
        // The rows of a payment to several go once it went, stay if refused.
        if last && self.many.as_ref().is_some_and(|m| m.signed) {
            if result.is_ok() {
                self.many = None;
                self.coins.reset();
                self.signed_note.zeroize();
            } else {
                if let Some(many) = self.many.as_mut() {
                    many.signed = false;
                }
                if self.note.is_empty() {
                    self.note = std::mem::take(&mut self.signed_note);
                }
            }
        }
        if last {
            let unknown_payment = self.signed_identity_payment == Some(id)
                && matches!(result, Err(CoreError::Unclear | CoreError::PaymentOnItsWay));
            let finished_form = result.is_ok() || unknown_payment;
            if unknown_payment {
                self.confirming = false;
                self.password.zeroize();
            }
            // Not sent: the form has it again (AC-A3); sent: the core keeps the note with it.
            if !finished_form && self.amount.is_empty() {
                self.amount = std::mem::take(&mut self.signed);
                self.max = self.signed_max;
            }
            self.signed_max = false;
            if !finished_form && self.note.is_empty() {
                self.note = std::mem::take(&mut self.signed_note);
            } else {
                self.signed_note.zeroize();
            }
            // Gone: "To" is cleared for the next payment, unless the person already typed another.
            if finished_form && self.recipient.trim() == self.sent_to.trim() {
                self.recipient.clear();
                self.naming = None;
                self.book_error = None;
                self.max = false;
                self.signed.clear();
                self.link_amount = None;
                self.link_note = None;
            }
            // The chosen coins were this payment's (R-9).
            if result.is_ok() {
                self.coins.reset();
                // the excess agreed to.
                self.mixed.reset();
            }
        } else if result.is_err() && self.max {
            // An earlier payment's refusal gives nothing back to send a second time.
            // «Max» would fill the amount again; an amount typed since is the person's.
            self.max = false;
            self.amount.clear();
        }
        // The core built another excess than the one agreed (P2b), or one too large
        // (P4). Nothing was sent: the last look again, with the core's new plan.
        if last && let Err(CoreError::MixedExcess { excess, suggested }) = result {
            self.mixed.changed = suggested.is_none().then_some(*excess);
            self.mixed.revealed = None;
            self.mixed.agreed = None;
            self.mixed.ask_again();
            self.confirming = true;
            self.signing = None;
            self.result = None;
            return;
        }
        if held && matches!(result, Err(CoreError::WrongPassword)) {
            // Nothing was sent: the dialog stays, the error at its field, the password to correct.
            self.password_wrong = true;
            self.refocus_password = true;
            self.result = None;
            return;
        }
        if held {
            self.confirming = false;
            self.password.zeroize();
        }
        // One line for the answers, and the last payment's own is what it says. An earlier
        // payment's «sent» does not take the place of a refusal already there.
        if !last && result.is_ok() && matches!(self.result, Some(Err(_))) {
            return;
        }
        // Under the buttons, which may be below the window's edge at 1024×768.
        // The observer can deliver its verdict before the original timeout reaches the UI.
        if self
            .settled_credit
            .as_ref()
            .is_some_and(|(owner, _, _)| Some(*owner) == self.credit_message_owner)
        {
            self.result = None;
            self.reveal_result = true;
        } else {
            self.reveal_result = result.is_err();
            self.result = Some(result.clone());
        }
    }

    pub fn on_book_done(&mut self, result: &Result<(), CoreError>) {
        match result {
            Ok(()) => {
                self.naming = None;
                self.book_error = None;
            }
            Err(e) => self.book_error = Some(e.clone()),
        }
    }

    /// [`Self::follow_max`] of `source`, if its balance is read: «Max» of a balance not read yet
    /// would fill in a guess.
    fn follow_source(&mut self, source: &SourceView) {
        if source.read {
            self.follow_max(source.duffs, source.max_fee, source.withdrawal);
        }
    }

    /// "Max" taken and not changed since: the amount is what the balance chosen now can send
    /// (`balance`, `fee`, `withdrawal` of the source on screen).
    fn follow_max(&mut self, balance: Duffs, fee: Duffs, withdrawal: Option<Withdrawal>) {
        if self.max {
            self.amount = crate::format::input_text(max_amount(balance, fee, withdrawal));
            self.suggested = None;
        }
    }

    /// The note field changed to `typed`: cleaned and cut to what a note holds (140 characters
    /// as a person sees them, 1024 bytes); a cut says so until the next change (AC-D1, Q-D5).
    pub fn type_note(&mut self, typed: &str) {
        let (fit, cut) = evolite_core::note_text::fit(typed);
        self.note = fit;
        self.note_cut = cut;
    }

    /// The line under «To» about what «To» holds now.
    fn say_qr(&mut self, note: crate::components::QrNote) {
        self.qr = Some(note);
        self.qr_about = self.recipient.clone();
    }

    /// A new recipient from a code: what the last link brought is not this one's. What the
    /// person changed since is theirs and stays.
    fn forget_what_the_link_brought(&mut self) {
        if let Some(was) = self.link_amount.take()
            && !self.max
            && crate::format::parse_amount(&self.amount) == Some(was)
        {
            self.amount.clear();
            self.suggested = None;
        }
        if let Some(mut was) = self.link_note.take() {
            if was.trim() == self.note.trim() {
                self.note.zeroize();
                self.note_cut = false;
            }
            was.zeroize();
        }
    }

    /// A `dash:` link in «To», from a QR or pasted (FR-6, FR-7): the recipient (`@name` for
    /// `user=`), the amount, the note from `label`/`message`; what was in the fields is replaced.
    /// A link refused whole fills in nothing and says so. `false`: `text` is not a link.
    pub fn take_link(&mut self, text: &str) -> bool {
        use crate::components::QrNote;
        match crate::payment_uri::parse(text) {
            None => false,
            Some(Err(_)) => {
                self.say_qr(QrNote::Error(tr!(
                    "This Dash link can't be used: nothing from it was filled in"
                )));
                true
            }
            Some(Ok(link)) => {
                self.recipient = link.recipient();
                self.forget_what_the_link_brought();
                if let Some(amount) = link.amount {
                    self.amount = crate::format::input_text(amount);
                    self.suggested = None;
                    self.max = false;
                    self.link_amount = Some(amount);
                }
                if let Some(note) = &link.note {
                    self.type_note(note);
                    self.link_note = Some(self.note.clone());
                }
                let what = match (link.user.is_some(), link.amount.is_some()) {
                    (false, false) => tr!("address"),
                    (false, true) => tr!("address and amount"),
                    (true, false) => tr!("name"),
                    (true, true) => tr!("name and amount"),
                };
                self.say_qr(QrNote::Filled(what));
                self.result = None;
                true
            }
        }
    }

    /// What a scan brought to «To»: a link as [`Self::take_link`], an address or `@name` as if
    /// typed; anything else says why and leaves what was typed. A scan ending during the last
    /// look is dropped: the payment being checked does not change under the person's eyes.
    pub fn take_scan(&mut self, scanned: &crate::qr_scan::Scanned) {
        use crate::components::QrNote;
        use crate::qr_scan::{Kind, Scanned};
        if self.confirming {
            return;
        }
        match scanned {
            Scanned::Found {
                text,
                kind: Kind::Uri,
            } => {
                self.take_link(text);
            }
            Scanned::Found {
                text,
                kind: kind @ (Kind::Address | Kind::Name),
            } => {
                self.recipient = text.clone();
                self.forget_what_the_link_brought();
                self.say_qr(QrNote::Filled(if *kind == Kind::Name {
                    tr!("name")
                } else {
                    tr!("address")
                }));
                self.result = None;
            }
            Scanned::Found {
                kind: Kind::AppLink,
                ..
            } => {
                self.say_qr(QrNote::Error(tr!(
                    "This is an app link: open it on the “Apps” screen"
                )));
            }
            other => {
                if let Some(why) = crate::components::qr_error(other) {
                    self.say_qr(QrNote::Error(why));
                }
            }
        }
    }

    /// Whether the note the last look shows is still the one the link brought.
    fn note_from_link(&self) -> bool {
        self.link_note
            .as_deref()
            .is_some_and(|n| Some(n.trim()) == self.note_shown().as_deref())
    }

    /// The note to send with the payment: trimmed, none when empty.
    fn note_to_send(&self) -> Option<String> {
        Some(self.note.trim().to_owned()).filter(|n| !n.is_empty())
    }

    /// The note the last look shows: the one sent, while its answer is awaited.
    fn note_shown(&self) -> Option<String> {
        if self.signing.is_some() {
            Some(self.signed_note.trim().to_owned()).filter(|n| !n.is_empty())
        } else {
            self.note_to_send()
        }
    }

    /// The core's plan for a payment from «Mixed».
    pub fn on_mixed_preview(
        &mut self,
        ask: u64,
        result: &Result<evolite_api::MixedQuote, CoreError>,
    ) {
        self.mixed.on_preview(ask, result);
    }

    /// Where a payment goes, asked for the last look or while an address is typed.
    pub fn on_preview(&mut self, to: &str, result: &Result<String, CoreError>) {
        if to == self.previewed {
            self.preview = Some(result.clone());
        }
        // Each recipient of a payment to several, by the text asked.
        if let Some(many) = self.many.as_mut()
            && many.rows.iter().any(|r| r.to.trim() == to)
        {
            many.previews.insert(to.to_owned(), result.clone());
        }
    }
}

/// The first payment can still settle, including when the core has refused a repeat.
fn payment_may_settle(e: &CoreError) -> bool {
    matches!(e, CoreError::Unclear | CoreError::UnclearWhich)
        || matches!(e, CoreError::NotAvailable(why) if why == evolite_core::EARLIER_PAYMENT_PENDING)
}

/// What the core knows about this payment.
fn send_error(e: &CoreError) -> String {
    match e {
        e if payment_may_settle(e) => crate::text::error_text(e),
        CoreError::NotAvailable(why) => format!(tr!("{why}. The payment went nowhere."), why = why),
        CoreError::BadAddress => match evolite_core::network::current() {
            evolite_api::Network::Testnet => {
                tr!("This is not a Dash testnet address: check it.").into()
            }
            evolite_api::Network::Mainnet => {
                tr!("This is not a Dash mainnet address: check it.").into()
            }
        },
        CoreError::BadAmount => tr!("The amount must be more than zero.").into(),
        CoreError::NotEnough => tr!("Not enough for the amount and the fee.").into(),
        CoreError::WrongPassword => tr!("Wrong password — the payment is not signed.").into(),
        CoreError::NotSynced => {
            tr!("Wait for the sync to finish: the wallet does not know all its coins yet.").into()
        }
        other => crate::text::failed(tr!("Not sent"), other),
    }
}

impl Default for SendForm {
    /// The example from Figma.
    fn default() -> Self {
        Self {
            source: 0,
            want: None,
            recipient: "@alice".into(),
            amount: crate::format::input_text(25_000_000),
            suggested: Some(25_000_000),
            max: false,
            asked: String::new(),
            resolution: None,
            asked_at: None,
            confirming: false,
            waiting: 0,
            last_payment: 0,
            previous_wallet_last_payment: None,
            signed_identity_payment: None,
            last_answered: 0,
            outstanding_credit: Default::default(),
            credit_message_owner: None,
            settled_credit: None,
            signed: String::new(),
            sent_to: String::new(),
            naming: None,
            book_error: None,
            result: None,
            password: crate::secret::Secret::empty(),
            large: None,
            large_ticked: false,
            large_to: String::new(),
            fee_custom: String::new(),
            signing: None,
            password_wrong: false,
            refocus_password: false,
            reveal_result: false,
            contact_result: None,
            reviewed_contact: None,
            contact_flow: Default::default(),
            previewed: String::new(),
            preview: None,
            #[cfg(all(test, demo_core, feature = "dev-tools"))]
            word_route: None,
            coins: Default::default(),
            mixed: Default::default(),
            note: String::new(),
            note_cut: false,
            signed_note: String::new(),
            signed_max: false,
            scanner: Default::default(),
            qr: None,
            qr_about: String::new(),
            link_note: None,
            link_amount: None,
            in_currency: false,
            fiat: String::new(),
            fiat_for: String::new(),
            fiat_typed: false,
            names: Default::default(),
            name_rows: Vec::new(),
            to_field: None,
            many: None,
        }
    }
}

pub fn send(
    ui: &mut Ui,
    a: &mut Assets,
    cx: &mut Ctx,
    form: &mut SendForm,
    contacts: &mut super::contacts::ContactsState,
) {
    // "A password for every payment": the core keeps it for the wallet.
    let ask_password = crate::components::password_asked(cx.snap);
    // A refusal has just come: its line under the buttons is brought into view, once.
    let reveal = std::mem::take(&mut form.reveal_result);
    crate::format::fill_suggested(&mut form.amount, &mut form.suggested);
    form.sync_currency(currency::Rate::now(cx.now.timestamp()).as_ref());
    ui.spacing_mut().item_spacing.y = 24.0;
    // R-7: «‹ {place}» 4 above the title — where «Cancel», Esc and the mouse's «back»
    // lead too.
    ui.scope(|ui| {
        ui.spacing_mut().item_spacing.y = 0.0;
        if crate::components::back_link(ui, a, super::place_name(cx.back)).clicked() {
            cx.go_back();
        }
        page_header(ui, a, tr!("Send"), None, |_, _| {});
    });
    // The address book did not read and was set aside.
    crate::screens::set_aside::banners(ui, a, cx, &[evolite_api::LocalFile::AddressBook]);

    // A picture dropped on the window, then what a scan brought: «To» gets it.
    if !form.confirming
        && let Some(picture) = crate::qr_scan::dropped(ui.ctx())
    {
        form.scanner.start(ui.ctx(), picture);
    }
    if let Some(scanned) = form.scanner.poll() {
        form.take_scan(&scanned);
    }
    if !form.confirming && crate::qr_scan::dragging_picture(ui.ctx()) {
        crate::components::drop_overlay(ui.ctx(), a, ui.max_rect());
    }

    // The names suggested for «@…»: the network asked after a pause, while «To»
    // has the focus; without «@» it is an address or the address book's.
    let typing_name = form.recipient.trim_start().starts_with('@')
        && form
            .to_field
            .is_some_and(|id| ui.memory(|m| m.has_focus(id)));
    let typed_name = if typing_name {
        form.recipient.clone()
    } else {
        String::new()
    };
    form.names
        .follow(ui.ctx(), &typed_name, &mut |c| cx.send(c));
    form.name_rows = if typing_name {
        let w = cx.wallet();
        crate::components::name_suggest::rank(
            &typed_name,
            crate::components::name_suggest::Place::Send,
            &w.contacts,
            &w.identities,
            form.names.network(),
        )
    } else {
        Vec::new()
    };

    // A name goes to the core once per change; the answer comes back as an event.
    let typed = form.recipient.trim().to_string();
    // Д11: from 3 characters, as «Add a contact» and the checks of a name — no DPNS name is
    // shorter, and «@a» asked the network for nothing.
    if typed.starts_with('@')
        && evolite_core::dpns::search_key(&typed)
            .is_some_and(|k| k.len() >= evolite_core::dpns::SEARCH_FROM)
        && typed != form.asked
    {
        cx.send(Command::ResolveName {
            name: typed.clone(),
        });
        form.asked = typed.clone();
        form.resolution = None;
        form.asked_at = Some(std::time::Instant::now());
    }

    // The fee from Core is of the coins the amount takes: "Max" spends them all.
    let for_fee = if form.max {
        Duffs::MAX
    } else {
        crate::format::parse_amount(&form.amount).unwrap_or(0)
    };
    let mut all = sources(cx.wallet(), &typed, for_fee);
    // The Platform address is Advanced only (R-5 says its money on the Overview).
    if !cx.advanced() {
        all.retain(|s| s.source != Source::PlatformAddress);
        form.source = form.source.min(all.len().saturating_sub(1));
    }
    // (R-7): the Core fee at the wallet's rate, everywhere it shows.
    fee::rate_core(&mut all, fee::rate(cx, form, &typed), &cx.wallet().fees);
    // «Mixed»: the fee of the core's plan for this very amount.
    let typed_amount = crate::format::parse_amount(&form.amount).unwrap_or(0);
    apply_quote(
        &mut all,
        form.mixed
            .quote_for(&typed, typed_amount)
            .and_then(|q| q.as_ref().ok()),
    );
    let mut view = FormView::of(cx, form, &all, typed, ask_password, reveal);
    view.check_contact_request(ui, contacts);
    // «+ Recipient» from Core with the advanced features on; the rows' totals.
    view.many_allowed = many::allowed(cx, view.source.source) && !view.fund_own;
    if !view.many_allowed && form.many.is_some() && form.waiting == 0 {
        // Another source, or the features off: one recipient again, the first row's.
        while form.many.is_some() {
            form.remove_row(1);
        }
    }
    view.many = many::view(cx, form, view.source);
    if let Some(takes_collateral) = view.many.as_ref().map(|mv| mv.takes_collateral) {
        view.collateral_hint = (view.source.source == Source::Core && !view.fund_own)
            .then(|| coins::form_hint(form, &view.fees, takes_collateral))
            .flatten();
    }
    let mut asked = Asked::default();

    // Side by side when the form keeps at least 420 px, otherwise the summary goes below.
    let summary_w = 320.0;
    let side = ui.available_width() - summary_w - 24.0 >= 420.0;
    let form_w = if side {
        ui.available_width() - summary_w - 24.0
    } else {
        ui.available_width()
    };
    let summary_inner = if side {
        summary_w - 50.0
    } else {
        form_w - 50.0
    };

    egui::ScrollArea::vertical()
        .auto_shrink(false)
        .show(ui, |ui| {
            if side {
                ui.with_layout(Layout::left_to_right(Align::Min), |ui| {
                    ui.spacing_mut().item_spacing.x = 24.0;
                    ui.vertical(|ui| form_card(ui, a, form, &view, form_w, &mut asked));
                    ui.vertical(|ui| summary_card(ui, &a.p, &view, summary_inner));
                });
            } else {
                ui.spacing_mut().item_spacing.y = 24.0;
                form_card(ui, a, form, &view, form_w, &mut asked);
                summary_card(ui, &a.p, &view, summary_inner);
            }
        });
    for command in asked.commands {
        cx.send(command);
    }
    if let Some(fee) = asked.fee {
        cx.choose_fee(fee);
    }
    if let Some(amount) = asked.fund {
        cx.fund_address(amount);
    }
    if let Some(name) = asked.add_contact {
        cx.add_contact(name);
    }
    if asked.open_contacts {
        cx.go(super::Screen::Contacts);
    }
    // «Cancel» goes back to where Send was entered from (`App` clears the form).
    if asked.back {
        cx.go_back();
    }

    // While its answer is awaited the amount has left the form for the payment.
    let signed = form
        .signing
        .and_then(|_| crate::format::parse_amount(&form.signed).filter(|d| *d > 0));
    confirm_or_many(ui, a, cx, form, &view, signed, ask_password);
    coins::coins_dialog(ui, a, form, &view, cx.wallet());
}

/// The last look of one payment or a payment to several, once checked; a payment that spends
/// a collateral chosen on purpose asks for the password (R-4).
fn confirm_or_many(
    ui: &mut Ui,
    a: &mut Assets,
    cx: &mut Ctx,
    form: &mut SendForm,
    view: &FormView<'_>,
    signed: Option<Duffs>,
    ask_password: bool,
) {
    let takes_collateral = view.many.as_ref().map_or_else(
        || {
            view.coin_plan
                .as_ref()
                .is_some_and(|plan| plan.as_ref().is_ok_and(|plan| plan.takes_collateral))
        },
        |many| many.takes_collateral,
    );
    let ask_password =
        ask_password || form.asks_collateral_password(view.source.source, takes_collateral);
    if let Some(mv) = &view.many {
        if form.confirming {
            many::confirm(ui, a, cx, form, mv, ask_password);
        }
        many::paste_dialog(ui, a, form, cx.snap.demo);
    } else if form.confirming
        && let Some(amount) = view.amount.or(signed)
    {
        confirm(
            ui,
            a,
            cx,
            form,
            (amount, view.rate.as_ref(), view.coin_plan),
            ask_password,
        );
    }
}

impl crate::screen_state::ScreenState for SendForm {
    #[cfg(all(test, demo_core, feature = "dev-tools"))]
    fn flows(&mut self) -> Vec<&mut dyn crate::components::spend_flow::AnyFlow> {
        vec![&mut self.contact_flow]
    }

    fn forget(&mut self, why: crate::screen_state::Why) {
        match why {
            crate::screen_state::Why::IdentitySwitch => {
                self.reviewed_contact = None;
                self.contact_result = None;
                self.contact_flow.forget();
            }
            crate::screen_state::Why::Lock => self.on_lock(),
            crate::screen_state::Why::WalletSwitch => {
                self.on_lock();
                // The old core can still send replies on the shared channel.
                self.previous_wallet_last_payment = Some(self.last_payment);
                self.waiting = 0;
                self.last_answered = 0;
                self.sent_to.zeroize();
            }
        }
    }
}

#[cfg(test)]
mod tests;

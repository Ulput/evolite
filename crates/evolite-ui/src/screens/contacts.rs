//! 19 · Contacts: DashPay requests and contacts of the identity, with their profiles. A request
//! from someone is answered with "Accept" (ours back: the contact is made) or hidden; a
//! contact opens its profile (22) or the Send screen. "Add a contact" (20) finds a name and
//! sends our request. Everything is asked of the core; nothing is written here.

use super::txt;
use crate::components::{
    Assets, ButtonKind, Dialog, DialogFooter, FieldKind, Part, Pressed, avatar, button,
    button_enabled, button_row, card, danger_txt, field_label, inner, kv_mono, kv_row, muted_txt,
    notice, page_header, semibold_txt, text_field,
};
use crate::context::Ctx;
use crate::format::{Precision, amount_as};
use crate::text::{self, name_problem, plural};
use crate::theme::{Weight, mono, sans};
use chrono::{DateTime, Local};
use egui::{Align, Layout, Margin, Sense, Ui, vec2};
use evolite_api::{
    Activity, ActivityKind, Command, Contact, ContactState, CoreError, Duffs, Profile,
    ResolvedName, Spend, Wallet,
};

mod private;
use evolite_api::{ContactTerms, ContactsChannel, PrivateContactError};
use private::Place;
mod add;
use add::{AddFooter, add_footer, add_summary, name_answer, name_field};

mod profile;
use profile::{profile_dates, profile_footer, profile_header, profile_notices, profile_payments};

mod page;
use page::{
    contact_dialogs, header_buttons, how_it_works, intro, matching, no_contacts_card,
    nothing_found, search_query,
};

mod row;
use row::{Lists, list, one_line_fits};

const HOW: [(&str, &str, &str); 3] = [
    (
        "contacts",
        tr!("Contact request"),
        tr!(
            "Visible to everyone, forever: who, to whom and when. Inside is a key for paying you, encrypted for the recipient. The identity's credits pay for it."
        ),
    ),
    (
        "send",
        tr!("Payments to the contact"),
        tr!(
            "Each payment goes to a new address from the contact's key: the request does not link the payments. Blockchain analysis may still link them."
        ),
    ),
    (
        "identity",
        tr!("Profile"),
        tr!("The name, “About” and avatar are public; evolite shows them next to the @name."),
    ),
];

#[derive(Default)]
pub struct ContactsState {
    /// П4: the search over requests and contacts, from 9 of them (З-2).
    pub search: String,
    /// The identity the search was typed for: another one clears it (A4.4).
    pub search_for: Option<String>,
    /// The frame the screen was last drawn in: a frame without it (the screen left) clears the
    /// search (R-4.4).
    pub search_seen: u64,
    /// "Add a contact" is open.
    pub adding: Option<AddContact>,
    /// The identity whose profile is open (22).
    pub profile: Option<String>,
    /// "Hide" went to the core, no answer yet (not a spend: no number).
    pub hiding: bool,
    pub result: Option<Result<(), CoreError>>,
    /// "Send" on a contact: the Send screen opens with this recipient.
    pub pay: Option<String>,
    /// One correlated spend, using the wallet password policy for both payers.
    pub flow: crate::components::spend_flow::SpendFlow<Option<ContactTerms>>,
    refusals: private::Refusals,
    reviewed: Option<ContactTerms>,
    refreshing_terms: bool,
    /// "Accept" on a request: the identity whose request waits in "Accept the request" (what
    /// the answer makes public, and the password when asked).
    pub accepting: Option<String>,
    already_answered: Option<ContactTerms>,
    replies_blocked: bool,
    /// "Contact privacy" is open (PRIV-1).
    pub privacy: bool,
    /// "Contact privacy" closed: its link takes the focus back.
    privacy_closed: bool,
    /// The credits and identity when "not enough credits" was first shown: it goes once they change.
    refused_with: Option<(Duffs, Option<String>)>,
    /// This frame: whether the wallet asks for its password for every spend.
    ask: bool,
    /// «My QR» is open (FR-8).
    pub my_qr: bool,
    /// П2 (R-2.2): DashPay's keys are missing — requests and «Accept» cannot work.
    pub keys_missing: bool,
    /// П2: how many times «Check again» asked the core to read the identity's keys.
    pub reads_asked: u32,
    /// П2: the identity whose keys «Check again» asked for, until the core answers
    /// ([`Self::on_keys_read`]): its row says «checking…», not the failure it is retrying.
    pub read_asked: Option<String>,
    /// What the shown identity owes, this frame (R-9, R-11).
    owed: Option<evolite_api::Resend>,
    /// R-9: «Send the request again» from a contact's card.
    pub resend: Option<crate::screens::identity::resend::ResendWindow>,
}

#[derive(Default)]
pub struct AddContact {
    pub name: String,
    /// The name last sent to the core, and its answer.
    pub asked: String,
    pub resolution: Option<Result<ResolvedName, CoreError>>,
    /// «QR» in the name field, and what it said until the name is typed again.
    pub scanner: crate::qr_scan::Scanner,
    pub qr_error: Option<&'static str>,
    /// When [`Self::asked`] went to the core: a long silence is said in words.
    pub asked_at: Option<std::time::Instant>,
    /// The names suggested under the field, their rows for this frame, and the
    /// field's widget id as last drawn.
    pub names: crate::components::name_suggest::NameSuggest,
    pub name_rows: Vec<crate::components::name_suggest::Row>,
    pub field: Option<egui::Id>,
}

impl ContactsState {
    /// П2: the core answered a read of the identity's keys: the row says what it found
    /// again («could not check» if this one failed too).
    pub fn on_keys_read(&mut self) {
        self.read_asked = None;
    }

    /// The core's answer to `Spend::ResendRequests`, if it is this screen's window's (`ask`).
    pub fn on_resent(&mut self, ask: Option<u64>, result: &Result<(), CoreError>) -> bool {
        self.resend
            .as_mut()
            .is_some_and(|window| window.on_done(ask, result))
    }

    /// "Not enough credits" stays until the identity has more or another identity is
    /// worked as. `credits`: `None` while the balance is not read yet.
    fn forget_not_enough_after_top_up(&mut self, credits: Option<Duffs>, identity: Option<&str>) {
        if !matches!(self.result, Some(Err(CoreError::NotEnough))) {
            self.refused_with = None;
            return;
        }
        let Some(credits) = credits else {
            return;
        };
        match &self.refused_with {
            None => self.refused_with = Some((credits, identity.map(str::to_owned))),
            Some((at, who)) if credits > *at || who.as_deref() != identity => {
                self.result = None;
                self.refused_with = None;
            }
            Some(_) => {}
        }
    }

    pub(crate) fn track_public_request(&mut self, command: &Command) {
        if let Command::Spend {
            ask,
            op: Spend::AddContact { terms, .. } | Spend::AcceptContact { terms },
            ..
        } = command
        {
            self.refusals.submitted(*ask, terms);
        }
    }

    pub(crate) fn public_request_status(
        &mut self,
        ui: &Ui,
        owner: &str,
        peer: &str,
    ) -> (bool, Option<PrivateContactError>) {
        (
            self.refusals.waiting(owner, peer),
            self.refusals.for_pair(ui, owner, peer),
        )
    }

    #[cfg(all(test, demo_core, feature = "dev-tools"))]
    pub(crate) fn set_contact_time(&mut self, now: std::time::Instant) {
        self.refusals.clock = Some(now);
    }

    pub fn on_already_answered(&mut self, ask: Option<u64>, result: &Result<(), CoreError>) {
        let _ = self.refusals.finish(ask);
        // The row may already have disappeared. Always settle the matching ask.
        if self.flow.on_done(ask, result)
            && let Some((Some(terms), Ok(()))) = self.flow.take_result()
            && self.accepting.as_ref() == Some(&terms.peer)
        {
            self.already_answered = Some(terms);
            self.accepting = None;
            self.result = None;
        }
    }

    /// Both screens share the pair's wait. Only the matching flow owns the
    /// dialog result and its password.
    pub fn on_done(&mut self, ask: Option<u64>, result: &Result<(), CoreError>) {
        // Settle shared state even when Send owns this ask or the form was closed.
        let submitted = self.refusals.finish(ask);
        // A public write can hold its payer regardless of which screen sent it.
        // Only a registered credit spend with this exact number qualifies.
        if let (Some(terms), Err(CoreError::Unclear)) = (&submitted, result) {
            self.refusals.public_unclear(terms.clone());
        }
        let result = if self.flow.on_done(ask, result) {
            // A wrong password is said under its field.
            let Some((terms, result)) = self.flow.take_result() else {
                return;
            };
            if !self.flow.can_act() {
                // An unclear answer belongs to its original confirmation. An
                // incoming row can disappear before its numbered answer arrives.
                let open = terms.as_ref().is_some_and(|t| {
                    if t.incoming_private.is_some() {
                        self.accepting.as_ref() == Some(&t.peer)
                    } else {
                        self.adding.is_some()
                    }
                });
                if !open {
                    self.close_confirmation();
                }
                return;
            }
            if let (Some(terms), Err(CoreError::PrivateContact(error))) = (terms, &result) {
                self.refreshing_terms = *error == PrivateContactError::Changed;
                if self.refreshing_terms
                    && terms.incoming_private.is_none()
                    && let Some(adding) = &mut self.adding
                {
                    adding.asked.clear();
                    adding.resolution = None;
                }
                self.refusals.record(terms, *error);
            }
            result
        } else if ask.is_none() && self.hiding {
            self.hiding = false;
            result.clone()
        } else {
            if let (
                Some(terms),
                Err(CoreError::PrivateContact(PrivateContactError::PublicPending)),
            ) = (submitted, result)
            {
                self.refusals
                    .record(terms, PrivateContactError::PublicPending);
            }
            return;
        };
        let result = &result;
        if result.is_ok() {
            self.adding = None;
            self.accepting = None;
        }
        self.result = Some(result.clone());
        // A new answer is measured from the balance it comes at.
        self.refused_with = None;
    }

    /// Only ambiguous answers remain in the open confirmation after take_result.
    fn held_reason(&self) -> Option<String> {
        self.flow.result()?.as_ref().err().map(text::error_text)
    }

    /// Closing a confirmation releases its answer, never an outstanding ask
    /// or the shared wait for a public write that may still land.
    fn close_confirmation(&mut self) {
        self.reviewed = None;
        if self.flow.waiting() {
            self.flow.password.forget();
        } else {
            self.flow.forget();
        }
    }

    pub fn on_snapshot(&mut self, snapshot: &evolite_api::Snapshot) {
        let Some(wallet) = &snapshot.wallet else {
            return;
        };
        self.refreshing_terms = false;
        self.refusals.update(wallet, &snapshot.private_contacts);
        if let Some(adding) = &mut self.adding
            && let Some(Ok(found)) = &mut adding.resolution
            && let Some(contact) = wallet
                .contacts
                .iter()
                .find(|c| c.identity_id == found.identity_id)
        {
            found.contact = Some(contact.state);
        }
    }

    /// A request, an answer or "Hide" went to the core, no answer yet.
    pub fn waiting(&self) -> bool {
        self.flow.waiting() || self.hiding
    }

    /// The wallet locked: a password typed for a request goes, and the dialogs close —
    /// «Contact privacy» too, so it does not open again after unlocking, nor its link take the
    /// focus on the next visit.
    pub fn on_lock(&mut self) {
        self.flow.forget();
        // «Send the request again» closes, its password wiped.
        self.resend = None;
        self.hiding = false;
        self.accepting = None;
        self.already_answered = None;
        self.reviewed = None;
        self.refreshing_terms = false;
        self.refusals = Default::default();
        self.adding = None;
        self.result = None;
        self.privacy = false;
        self.privacy_closed = false;
    }

    /// The core's names for the suggestions.
    pub fn on_suggestions(
        &mut self,
        seq: u64,
        result: &Result<Vec<evolite_api::NameSuggestion>, CoreError>,
    ) {
        if let Some(adding) = &mut self.adding {
            adding.names.on_answer(seq, result);
        }
    }

    pub fn on_resolved(&mut self, name: &str, result: &Result<ResolvedName, CoreError>) {
        if let Some(adding) = &mut self.adding
            && adding.asked == name
        {
            adding.resolution = Some(result.clone());
        }
    }
}

/// Who "Send" pays: the @name, or the whole identity id for a contact without a name (the
/// short id on screen is not an address the core can pay).
fn pay_to(contact: &Contact) -> String {
    match &contact.name {
        Some(name) => format!("@{name}"),
        None => contact.identity_id.clone(),
    }
}

/// "Alice Chen", or the @name when the profile has no name.
pub fn shown_name(contact: &Contact) -> String {
    contact
        .profile
        .display
        .clone()
        .unwrap_or_else(|| contact.handle())
}

/// The line under a contact's name: who they are to us.
pub(crate) fn about_line(c: &Contact, now: DateTime<Local>) -> String {
    let display = c.profile.display.as_deref();
    match c.state {
        ContactState::Incoming => match display {
            Some(d) => format!(tr!("{d} · wants to add you to contacts"), d = d),
            None => tr!("wants to add you to contacts").into(),
        },
        ContactState::Outgoing => format!(
            tr!("your request is sent · you can pay once {} answers"),
            display.map_or_else(|| c.handle(), str::to_owned)
        ),
        ContactState::Established => {
            let payments = if c.payments == 0 {
                tr!("no payments yet").to_string()
            } else {
                plural(c.payments, tr!("payment"), tr!("payments"))
            };
            // (R-5.1): the date both had a request, the later one; none known — no date.
            let since = c
                .record
                .mutual()
                .map(|at| format!(tr!("contact with {}"), text::date_day(at, now)));
            [display.map(str::to_owned), since, Some(payments)]
                .into_iter()
                .flatten()
                .collect::<Vec<_>>()
                .join(" · ")
        }
    }
}

/// The line under a contact's name as drawn, at most `room` wide: whole, or cut at a word with
/// "…" (in reading order, so in Arabic the left end goes:).
pub(crate) fn about_shown(
    ctx: &egui::Context,
    about: &str,
    font: egui::FontId,
    room: f32,
) -> String {
    crate::i18n::t_fitted(about, |shown| {
        let width = ctx.fonts_mut(|f| {
            f.layout_no_wrap(shown.to_owned(), font.clone(), egui::Color32::PLACEHOLDER)
                .size()
                .x
        });
        width <= room
    })
}

/// П2 (R-2.2): DashPay cannot send or answer a request from `id` here — its pair does
/// not work here (K7), or the identity has no key of this wallet to sign with (R-1.2, 1). Only
/// once whose the keys are is known: «not known» is not «missing».
pub fn keys_missing(id: &evolite_api::Identity) -> bool {
    // П2: only the keys read in this run; kept from before, nothing is turned off.
    id.read
        && evolite_api::key_plan::ready(&id.keys)
            .is_some_and(|r| !r.ours || crate::screens::identity::needs_dashpay(id))
}

/// П2: the row as shown — «checking…» while «Check again» waits for its answer (`asked`),
/// the read not in yet.
pub fn keys_row_shown(id: &evolite_api::Identity, asked: bool) -> KeysRow {
    match keys_row(id) {
        KeysRow::CouldNotCheck if asked => KeysRow::Checking,
        row => row,
    }
}

/// П2: what the «DashPay keys» row says — from the keys read in this run only ('s
/// `Identity::read`): kept from before, «checking…» (no «no», no «Add keys»); the reads of this
/// run failed, «could not check» with «Check again».
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum KeysRow {
    Checking,
    CouldNotCheck,
    Yes,
    No,
}

pub fn keys_row(id: &evolite_api::Identity) -> KeysRow {
    if !id.read {
        return if id.read_failed {
            KeysRow::CouldNotCheck
        } else {
            KeysRow::Checking
        };
    }
    match evolite_api::key_plan::ready(&id.keys) {
        None => KeysRow::Checking,
        Some(ready) if keys_ready(id, &ready) => KeysRow::Yes,
        Some(_) => KeysRow::No,
    }
}

/// П2 (R-2.1): the «DashPay keys» row says «yes» — none of R-1.2's states 1–3 (a key
/// of this wallet, the sign-in key, a DECRYPTION key) and DashPay works here.
fn keys_ready(id: &evolite_api::Identity, ready: &evolite_api::IdentityReady) -> bool {
    ready.ours && ready.sign_in && ready.dashpay && !crate::screens::identity::needs_dashpay(id)
}

/// П2: one row of the block — what, its state word, and its action on the right.
fn need_row(
    ui: &mut Ui,
    p: &crate::theme::Palette,
    what: &str,
    (state, ink): (&str, egui::Color32),
    action: Option<&mut dyn FnMut(&mut Ui)>,
) {
    ui.horizontal(|ui| {
        ui.set_min_height(34.0);
        ui.label(txt(what, 13.0, Weight::Medium, p.text));
        ui.label(muted_txt(p, "·", 13.0));
        ui.label(txt(state, 13.0, Weight::Regular, ink));
        if let Some(action) = action {
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| action(ui));
        }
    });
}

/// П2 (UC-2.1): «What DashPay contacts need · @x» and «N of 3» — the identity, its
/// name, DashPay's keys, each missing one with its way: «Add a name», «Add keys · ≈ fee» (one
/// update, /298's path: UC-2.2), or why it cannot be done here (R-2.3), or the credits
/// it needs with «Top up» (R-2.4). Nothing when all is there (UC-2.3, no «Not now»: R-2.5), and
/// nothing before the keys are read (§8d: no «no» before it is known).
fn needs_block(
    ui: &mut Ui,
    a: &mut Assets,
    cx: &mut Ctx,
    id: &evolite_api::Identity,
    (reads_asked, read_asked): (&mut u32, &mut Option<String>),
) {
    use evolite_api::key_plan;
    let named = id.name().is_some();
    let row = keys_row_shown(id, read_asked.as_deref() == Some(id.id.as_str()));
    let keys_ok = row == KeysRow::Yes;
    // П2: a name there and the keys only being checked — nothing to say yet.
    if named && matches!(row, KeysRow::Yes | KeysRow::Checking) {
        return;
    }
    let p = a.p;
    let wallet = cx.wallet();
    let add = key_plan::keys_to_add(&id.keys);
    let fee = key_plan::fee(&add, &wallet.fees);
    let plan = key_plan::plan(&id.keys, &add, &[]);
    let short = wallet.balances.credits_checked && fee > wallet.balances.credits;
    let me = crate::screens::identity::identity_named(id);
    let done = 1 + usize::from(named) + usize::from(keys_ok);
    let (mut add_name, mut add_keys, mut top_up, mut read_again) = (false, false, false, false);
    card(&p, Margin::same(20)).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.spacing_mut().item_spacing.y = 6.0;
        ui.horizontal(|ui| {
            ui.label(semibold_txt(
                &p,
                &format!(tr!("What DashPay contacts need · {}"), me),
                14.0,
            ));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.label(txt(
                    &format!(tr!("{} of 3"), done),
                    13.0,
                    Weight::Medium,
                    p.muted,
                ));
            });
        });
        let yes = (tr!("yes"), p.muted);
        let no = (tr!("no"), p.danger);
        need_row(ui, &p, tr!("Identity"), yes, None);
        let mut name_action = |ui: &mut Ui| {
            add_name = button(ui, a, tr!("Add a name"), ButtonKind::Secondary, None).clicked();
        };
        if named {
            need_row(ui, &p, tr!("Name"), yes, None);
        } else {
            need_row(ui, &p, tr!("Name"), no, Some(&mut name_action));
        }
        if !named {
            ui.add(crate::components::muted_para(
                &p,
                tr!("Without a name you are found only by id"),
                12.0,
            ));
        }
        match row {
            KeysRow::Yes => need_row(ui, &p, tr!("DashPay keys"), yes, None),
            // П2: kept from before — not «no» on keys that may have changed since.
            KeysRow::Checking => need_row(
                ui,
                &p,
                tr!("DashPay keys"),
                (tr!("checking…"), p.muted),
                None,
            ),
            KeysRow::CouldNotCheck => {
                let mut again = |ui: &mut Ui| {
                    read_again =
                        button(ui, a, tr!("Check again"), ButtonKind::Secondary, None).clicked();
                };
                need_row(
                    ui,
                    &p,
                    tr!("DashPay keys"),
                    (tr!("could not check"), p.danger),
                    Some(&mut again),
                );
            }
            KeysRow::No => {
                let mut add = |ui: &mut Ui| {
                    if plan.is_ok() {
                        let label = format!(tr!("Add keys · ≈ {}"), crate::format::amount(fee));
                        add_keys =
                            button_enabled(ui, a, &label, ButtonKind::Secondary, None, !short)
                                .clicked();
                    }
                };
                need_row(ui, &p, tr!("DashPay keys"), no, Some(&mut add));
            }
        }
        if row == KeysRow::No {
            match &plan {
                // R-2.3: another wallet's main key — the explanation, not the button.
                Err(refusal) => {
                    ui.add(
                        crate::components::muted_para(
                            &p,
                            &evolite_core::key_refusal::words(refusal),
                            12.0,
                        )
                        .line_height(16.0),
                    );
                }
                Ok(_) if short => {
                    ui.horizontal(|ui| {
                        ui.label(danger_txt(
                            &p,
                            &format!(tr!("≈ {} of credits needed"), crate::format::amount(fee)),
                            12.0,
                        ));
                        top_up = button(ui, a, tr!("Top up"), ButtonKind::Ghost, None).clicked();
                    });
                }
                Ok(_) => {}
            }
        }
    });
    if add_name {
        cx.add_name();
    }
    if add_keys {
        cx.add_missing_keys();
    }
    if top_up {
        cx.top_up();
    }
    // П2 ('s way): the identity read from Platform again.
    if read_again {
        *reads_asked += 1;
        *read_asked = Some(id.id.clone());
        cx.send(Command::ReadIdentityKeys {
            identity: id.id.clone(),
        });
    }
}

/// A request's date; not known — said so, never another date in its place (§8d).
fn day_or_unknown(at: Option<evolite_api::Timestamp>, now: DateTime<Local>) -> String {
    at.map_or_else(|| tr!("time unknown").into(), |at| text::when(at, now))
}

/// П4 (З-2): from this many requests and contacts together, the search.
pub const SEARCH_FROM: usize = 9;

/// UC-4.2 ('s rule): `@name` from its start, a word of the display name from its start,
/// the id from its start — case aside. The display name is the contact's own words (R-4.2):
/// searching does not change how it is shown.
pub fn contact_matches(c: &Contact, query: &str) -> bool {
    let bare = query.trim().trim_start_matches('@');
    if bare.is_empty() {
        return true;
    }
    let low = bare.to_lowercase();
    c.name
        .as_deref()
        .is_some_and(|n| n.to_lowercase().starts_with(&low))
        || c.profile
            .display
            .as_deref()
            .is_some_and(|d| crate::components::name_suggest::word_start(d, bare).is_some())
        || c.identity_id.starts_with(bare)
}

/// «Name, @name or id», the whole width of the section; Esc or «×» clears it (UC-4.4).
fn search_field(ui: &mut Ui, p: &crate::theme::Palette, width: f32, search: &mut String) {
    let mut clear = false;
    ui.scope(|ui| {
        ui.set_width(width);
        let filled = !search.is_empty();
        // No label above it (the frame has the hint only): the hint is its name for a screen
        // reader too.
        crate::a11y::name_next_field(ui, tr!("Name, @name or id"));
        let field = text_field(
            ui,
            p,
            "contacts-search",
            search,
            tr!("Name, @name or id"),
            FieldKind::Text,
            |ui| {
                if filled {
                    let x = ui.add(egui::Button::new("×").frame(false));
                    crate::components::named(
                        &x,
                        egui::WidgetType::Button,
                        true,
                        tr!("Clear the search"),
                    );
                    clear |= x.clicked();
                }
            },
        );
        clear |= field.has_focus() && ui.input(|i| i.key_pressed(egui::Key::Escape));
    });
    if clear {
        search.clear();
    }
}

/// The small label and value on the right of a row.
fn when_line(c: &Contact, now: DateTime<Local>) -> (&'static str, String) {
    match (c.state, c.last_payment) {
        // П5 (UC-5.2): the date of each side's request, both for a contact (the later).
        (ContactState::Incoming, _) => (tr!("received"), day_or_unknown(c.record.they_added, now)),
        (ContactState::Outgoing, _) => {
            (tr!("request sent"), day_or_unknown(c.record.you_added, now))
        }
        (ContactState::Established, Some(last)) => (tr!("last payment"), text::when(last, now)),
        (ContactState::Established, None) => {
            (tr!("in contacts"), day_or_unknown(c.record.mutual(), now))
        }
    }
}

pub fn contacts(ui: &mut Ui, a: &mut Assets, cx: &mut Ctx, state: &mut ContactsState) {
    // No identity — its empty state, not «Add a contact» and «My QR» that cannot act.
    ui.spacing_mut().item_spacing.y = 22.0;
    if super::no_identity::page(
        ui,
        a,
        cx,
        tr!("Contacts"),
        super::no_identity::Needs::Contacts,
    ) {
        return;
    }
    let p = a.p;
    state.ask = crate::components::password_asked(cx.snap);
    let wallet = cx.wallet();
    state.owed = wallet.resend.clone();
    state.replies_blocked = cx.snap.private_contacts.channel == ContactsChannel::Private
        && cx.snap.private_contacts.unresolved;
    let shown_identity = wallet.identity.as_ref().map(|i| i.id.clone());
    let now = cx.now;
    let mut asked: Vec<Command> = Vec::new();
    ui.spacing_mut().item_spacing.y = 22.0;
    page_header(ui, a, tr!("Contacts"), None, |ui, a| {
        header_buttons(ui, a, wallet, state);
    });
    // The files of this screen that did not read and were set aside.
    crate::screens::set_aside::banners(
        ui,
        a,
        cx,
        &[
            evolite_api::LocalFile::ContactAddresses,
            evolite_api::LocalFile::ContactResend,
        ],
    );

    let all_requests: Vec<&Contact> = wallet
        .contacts
        .iter()
        .filter(|c| c.state == ContactState::Incoming)
        .collect();
    let all_known: Vec<&Contact> = wallet
        .contacts
        .iter()
        .filter(|c| c.state != ContactState::Incoming)
        .collect();
    let (searchable, query) = search_query(ui, state, wallet, all_requests.len() + all_known.len());
    let searching = searchable && !query.is_empty();
    let requests = matching(&all_requests, searching, &query);
    let known = matching(&all_known, searching, &query);
    // A section's count: «2 of 14» while searching (UC-4.2).
    let counted = |shown: usize, of: usize| {
        if searching {
            format!(tr!("{} of {}"), shown, of)
        } else {
            of.to_string()
        }
    };

    egui::ScrollArea::vertical()
        .auto_shrink(false)
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 16.0;
            let total = ui.available_width();
            intro(ui, a, cx, wallet, state);
            if searchable {
                search_field(ui, &p, total, &mut state.search);
            }
            // UC-4.3: nothing found — said, with the way to the name on the network.
            if searching && requests.is_empty() && known.is_empty() {
                nothing_found(ui, a, state, &query);
            }

            // One look for both lists — narrow as soon as one row has no room
            // for its id on the name's line.
            let narrow = requests
                .iter()
                .chain(known.iter())
                .any(|c| !one_line_fits(ui.ctx(), c, state.owed.as_ref(), now, inner(total, 0)));
            let lists = Lists { total, narrow, now };
            if !requests.is_empty() {
                ui.label(semibold_txt(
                    &p,
                    &format!(
                        tr!("Requests · {}"),
                        counted(requests.len(), all_requests.len())
                    ),
                    15.0,
                ));
                list(ui, a, lists, &requests, state, &mut asked);
            }
            ui.label(semibold_txt(
                &p,
                &format!(tr!("Contacts · {}"), counted(known.len(), all_known.len())),
                15.0,
            ));
            if known.is_empty() && !searching {
                no_contacts_card(ui, a, total);
            } else if !known.is_empty() {
                list(ui, a, lists, &known, state, &mut asked);
            }

            how_it_works(ui, a, cx.snap.private_contacts.channel);
            privacy_link(ui, a, state);
        });

    contact_dialogs(ui, a, cx, wallet, state, &mut asked);
    for command in asked {
        cx.send(command);
    }
    if let Some(identity) = shown_identity {
        crate::screens::identity::resend::window(ui, a, cx, &mut state.resend, &identity);
    }
}

/// The SDK exposes one permanent refusal flag, without a cause.
fn needs_request(c: &Contact) -> Option<&'static str> {
    (c.state == ContactState::Established && c.channel_broken).then_some(tr!("Needs a new request"))
}

/// R-9: an established contact owed a request from the shown identity.
fn waits_for_us(owed: Option<&evolite_api::Resend>, c: &Contact) -> bool {
    c.state == ContactState::Established
        && crate::screens::identity::resend::waits(owed, &c.identity_id)
}

/// Core payments to and from `handle` (the core names a contact's payments by it), newest first.
fn paid<'a>(activity: &'a [Activity], handle: &'a str) -> impl Iterator<Item = &'a Activity> {
    activity.iter().filter(move |act| match &act.kind {
        // A payment to several counts for each contact among its recipients.
        ActivityKind::Sent { to } => {
            to == handle
                || crate::text::sent_to(act)
                    .iter()
                    .any(|r| r.name.as_deref() == Some(handle))
        }
        ActivityKind::Received { from: Some(from) } => from == handle,
        _ => false,
    })
}

/// [`paid`]'s count, for the History filter's class test.
#[cfg(test)]
pub(crate) fn paid_for_tests(activity: &[Activity], handle: &str) -> usize {
    paid(activity, handle).count()
}

/// 22 · Contact profile: the picture, name, "Bio" and what we know of the contact, with its
/// latest payments.
fn profile_dialog(
    ui: &mut Ui,
    a: &mut Assets,
    c: &Contact,
    // History's lines, and whether the contacts' accounts are still rescanned (П5).
    (activity, rescan): (&[Activity], bool),
    now: DateTime<Local>,
    state: &mut ContactsState,
    asked: &mut Vec<Command>,
) {
    let name = shown_name(c);
    let mut pay = false;
    let mut resend = false;
    let close = Dialog::headed("contact-profile", 464.0, |ui, a| {
        profile_header(ui, a, c, &name, asked)
    })
    .show(ui, a, |ui, a, part| {
        let p = a.p;
        if part == Part::Footer {
            // The footer: always in the window.
            return profile_footer(ui, a, c, &mut pay);
        }
        about_block(ui, a, &c.profile);
        let value = mono(13.0, Weight::Medium);
        profile_dates(ui, a, c, rescan, &value);
        if c.state == ContactState::Established {
            profile_payments(ui, &p, c, activity, now, &value);
        }
        if let Some(at) = c.profile.updated_at {
            kv_row(ui, &p, tr!("Profile updated"), &text::date_long(at), value);
        }
        resend |= profile_notices(ui, a, c, state);
        false
    });
    if pay {
        state.pay = Some(pay_to(c));
    }
    if resend {
        state.resend = Some(crate::screens::identity::resend::ResendWindow::new(Some(
            c.identity_id.clone(),
        )));
    }
    if close {
        state.profile = None;
    }
}

/// "Bio" and its text, when the profile has one.
pub fn about_block(ui: &mut Ui, a: &mut Assets, profile: &Profile) {
    let p = a.p;
    let Some(about) = profile.about.as_deref().filter(|s| !s.trim().is_empty()) else {
        ui.label(muted_txt(&p, tr!("A profile without “About”"), 13.0));
        return;
    };
    ui.vertical(|ui| {
        ui.spacing_mut().item_spacing.y = 6.0;
        ui.label(muted_txt(&p, tr!("Bio"), 12.0));
        ui.add(crate::components::text_para(&p, about, 14.0).line_height(20.0));
    });
}

/// 20 · Add a contact: a name, the profile it leads to, the cost, "Send the request".
fn add_contact(
    ui: &mut Ui,
    a: &mut Assets,
    cx: &mut Ctx,
    wallet: &Wallet,
    state: &mut ContactsState,
    asked: &mut Vec<Command>,
) {
    let held = state.held_reason();
    let Some(adding) = &mut state.adding else {
        return;
    };
    let snap = cx.snap;
    let readiness = &snap.private_contacts;
    let private = readiness.channel == ContactsChannel::Private;
    let public = readiness.channel == ContactsChannel::Public;
    let unsupported = private && !readiness.supported;
    let waiting = state.flow.waiting() || state.hiding;
    let owner = wallet.identity.as_ref().map_or("", |id| id.id.as_str());
    let can_act = state.flow.can_act();
    let frozen = unsupported || !can_act || waiting || readiness.unresolved;
    let mut open_card = None;
    let (typed, found) = add::resolved_peer(ui, adding, wallet, asked, frozen);
    let peer = found.as_ref().map_or("", |n| n.identity_id.as_str());
    let terms = ContactTerms::new(owner, peer, readiness.channel, None);
    let waiting = waiting || state.refusals.waiting(owner, peer);
    let issue = state.refusals.issue(ui, readiness, &terms);
    let frozen = frozen
        || matches!(
            issue,
            Some(PrivateContactError::PairHeld | PrivateContactError::Pending)
        );
    let reviewed = private::review(
        &mut state.reviewed,
        &mut state.flow.password,
        &terms,
        waiting,
    );
    let me = wallet
        .identity
        .as_ref()
        .and_then(|i| i.name())
        .map_or_else(|| "identity".to_string(), |n| format!("@{n}"));
    let fee = wallet.fees.contact_request;
    let result = state.result.clone();
    let ask = crate::components::password_asked(cx.snap);
    // The credits as signed, read before the password borrows the flow.
    let credits = state.flow.credits(crate::components::Credits::of(wallet));
    let password = &mut state.flow.password;
    let mut send = false;
    let mut found_ready = false;
    let shell = crate::components::Dialog::titled(
        "add-contact",
        if private && !unsupported {
            "key"
        } else {
            "contacts"
        },
        tr!("Add a contact"),
        if public {
            464.0
        } else {
            private::width(ui, 500.0)
        },
    )
    .close_disabled(private && waiting)
    .summary();
    let close = shell.show(ui, a, |ui, a, part| {
        let p = a.p;
        // What is agreed to, pinned over the password: the write's fee and who
        // pays it.
        if part == Part::Summary {
            if public {
                add_summary(ui, a, password, fee, &me, credits);
            } else if private && !unsupported {
                private::summary(ui, a, readiness, wallet);
                password.summary_tick(ui, &p);
            }
            return false;
        }
        if part == Part::Footer {
            // The footer: always in the window.
            return add_footer(
                ui,
                a,
                password,
                AddFooter {
                    result: &result,
                    ask,
                    found_ready,
                    waiting,
                    public,
                    unsupported,
                    blocked: !can_act || issue.is_some(),
                },
                &mut send,
            );
        }
        if private && !unsupported {
            crate::components::word_chip(ui, &p, tr!("Private request"), p.text, false);
            let explanation = tr!("Private request: nobody sees who you are or who you add. It is paid from your Private pool.");
            notice(ui, a, "lock", p.muted, explanation);
        }
        ui.add_enabled_ui(!frozen, |ui| {
            if let Some(id) = name_field(ui, a, adding, asked) {
                open_card = Some(id);
            }
        });
        if unsupported {
            return private::issue(ui, a, cx, PrivateContactError::Unsupported, Place::Add, None)
                .close_dialog();
        }
        let ready = name_answer(ui, a, adding, &found, &typed, wallet, asked);
        add::explain_request(ui, a, found.as_ref());
        if public {
            reserve_notice(ui, &p, wallet);
        }
        if private && waiting {
            private::progress(ui, a, false);
        } else if let Some(error) = issue {
            let handle = found.as_ref().map(|n| format!("@{}", n.name));
            return private::issue(ui, a, cx, error, Place::Add, handle.as_deref())
                .close_dialog();
        } else if let Some(reason) = &held {
            crate::components::pending_notice(ui, a, reason);
        }
        // A change during this frame invalidates the previously resolved name.
        found_ready = ready && reviewed && !state.refreshing_terms && !owner.is_empty()
            && typed == adding.name.trim()
            && !wallet.contacts.iter().any(|c| c.identity_id == peer);
        false
    });
    if let Some(id) = open_card {
        state.adding = None;
        state.close_confirmation();
        state.profile = Some(id);
    } else if send && can_act && found_ready && issue.is_none() && !waiting {
        if let Some(command) = state.flow.command(
            Spend::AddContact {
                name: typed,
                terms: terms.clone(),
            },
            ask,
            Some(terms),
        ) {
            cx.send(command);
            state.result = None;
        }
    } else if close && !waiting {
        state.adding = None;
        state.close_confirmation();
    }
}

/// What a QR brings to «Name in DPNS» (UC-5): `@name`, or the name of a `dash:` link's `user`;
/// else why not (`None`: the file dialog was closed, nothing to say).
fn name_from_qr(scanned: &crate::qr_scan::Scanned) -> Result<String, Option<&'static str>> {
    use crate::qr_scan::{Kind, Scanned};
    let no_name = tr!("There is no @name in this QR code");
    match scanned {
        Scanned::Found {
            text,
            kind: Kind::Name,
        } => Ok(text.clone()),
        Scanned::Found {
            text,
            kind: Kind::Uri,
        } => match crate::payment_uri::parse(text) {
            Some(Ok(link)) if link.user.is_some() => Ok(link.recipient()),
            Some(Ok(_)) => Err(Some(no_name)),
            _ => Err(Some(tr!("This is not a Dash address or an app link"))),
        },
        Scanned::Found {
            kind: Kind::Address,
            ..
        } => Err(Some(no_name)),
        Scanned::Found {
            kind: Kind::AppLink,
            ..
        } => Err(Some(tr!(
            "This is an app link: open it on the “Apps” screen"
        ))),
        other => Err(crate::components::qr_error(other)),
    }
}

/// «My QR» (FR-8, Figma `dialog/my-qr`): the identity's name and the address to receive on now
/// as `dash:<address>?user=<name>`, as DashPay shows it; no amount.
fn my_qr(ui: &mut Ui, a: &mut Assets, wallet: &Wallet, open: &mut bool) {
    let Some(name) = wallet.identity.as_ref().and_then(|i| i.name()) else {
        *open = false;
        return;
    };
    let link = crate::payment_uri::my_link(&wallet.core_address, name);
    let title = format!(tr!("My QR · @{}"), name);
    let copy_id = egui::Id::new("my-qr-copy").with(&link);
    let closed = Dialog::titled("my-qr", "scan", &title, 440.0).show(ui, a, |ui, a, part| {
        let p = a.p;
        if part == Part::Footer {
            // The footer: always in the window.
            let mut close = false;
            button_row(ui, |ui| {
                if button(ui, a, tr!("Close"), ButtonKind::Ghost, None).clicked() {
                    close = true;
                }
                let copied = crate::clipboard::just_copied(ui.ctx(), copy_id);
                let label = if copied {
                    tr!("Copied")
                } else {
                    tr!("Copy the link")
                };
                if button(ui, a, label, ButtonKind::Secondary, None).clicked() {
                    crate::clipboard::copy_answered(ui.ctx(), link.clone(), copy_id);
                }
            });
            return close;
        }
        ui.add(
            crate::components::muted_para(&p, tr!("Show this code: DashPay or evolite opens a payment to you. It holds your name and your current receiving address."), 13.0),
        );
        if wallet.core_address.is_empty() {
            super::receive::qr_waiting(ui, &p);
        } else {
            super::receive::qr_card(ui, &p, &link);
        }
        // The link whole, in Mono; in Arabic it keeps its own direction (`own`).
        ui.add(
            crate::components::text_para(&p, &crate::i18n::own(&link), 12.0)
                .font(mono(12.0, Weight::Regular)),
        );
        kv_row(
            ui,
            &p,
            tr!("Work as"),
            &crate::i18n::own(&format!("@{name}")),
            sans(13.0, Weight::SemiBold),
        );
        false
    });
    if closed {
        *open = false;
    }
}

/// Confirm the reply channel, its payer and the wallet password policy.
fn accept_dialog(
    ui: &mut Ui,
    a: &mut Assets,
    cx: &mut Ctx,
    wallet: &Wallet,
    state: &mut ContactsState,
    asked: &mut Vec<Command>,
) {
    let Some(id) = state.accepting.clone() else {
        return;
    };
    let Some(contact) = wallet.contacts.iter().find(|c| c.identity_id == id) else {
        state.accepting = None;
        state.close_confirmation();
        return;
    };
    let snap = cx.snap;
    let readiness = &snap.private_contacts;
    let private = contact.received_privately;
    let public = readiness.channel == ContactsChannel::Public;
    let place = if private {
        Place::Answer
    } else {
        Place::Legacy
    };
    let waiting = state.flow.waiting() || state.hiding;
    let answered = contact.state == ContactState::Established && !waiting;
    if answered {
        state.close_confirmation();
        if private::already_answered(ui, a) {
            state.accepting = None;
            state.result = None;
        }
        return;
    }
    let owner = wallet.identity.as_ref().map_or("", |id| id.id.as_str());
    let held = state.held_reason();
    let terms = ContactTerms::new(owner, &id, readiness.channel, Some(private));
    let waiting = waiting || state.refusals.waiting(owner, &id);
    let issue = state.refusals.issue(ui, readiness, &terms);
    let reviewed = private::review(
        &mut state.reviewed,
        &mut state.flow.password,
        &terms,
        waiting,
    );
    let short = !private && answer_short(known_credits(wallet), wallet.fees.contact_request);
    let blocked = !state.flow.can_act()
        || !reviewed
        || state.refreshing_terms
        || owner.is_empty()
        || issue.is_some()
        || short
        || contact.state != ContactState::Incoming;
    let ask = state.ask;
    let mut accept = false;
    let p = a.p;
    let shell = Dialog::titled(
        "accept-contact",
        "contacts",
        tr!("Accept the request"),
        if public {
            440.0
        } else {
            private::width(ui, 480.0)
        },
    )
    .close_disabled(private && waiting)
    .summary();
    let closed = shell.show(ui, a, |ui, a, part| {
        if part == Part::Summary {
            if private {
                private::summary(ui, a, readiness, wallet);
            } else {
                let fee = amount_as(wallet.fees.contact_request, Precision::About);
                kv_mono(ui, &p, tr!("A write to Platform"), &fee);
                crate::components::credits_after(
                    ui,
                    a,
                    &crate::components::payer_name(wallet),
                    state.flow.credits(crate::components::Credits::of(wallet)),
                    crate::components::Charge::About(wallet.fees.contact_request),
                );
            }
            state.flow.password.summary_tick(ui, &p);
            return false;
        }
        if part == Part::Footer {
            let password = &mut state.flow.password;
            if let Some(Err(e)) = &state.result
                && !matches!(e, CoreError::PrivateContact(reason) if *reason != PrivateContactError::Changed)
                && !password.is_wrong()
            {
                let details = crate::text::error_details(e);
                crate::components::error_notice(ui, a, &contact_error(e), details.as_deref());
            }
            let entered = !blocked && !waiting && password.field(ui, &p, "accept-contact-password", ask);
            if !private {
                let public_answer = tr!(
                    "Your answer makes you contacts: everyone can see it, and it can't be deleted. The addresses for payments between you are hidden."
                );
                public_line(ui, a, public_answer);
            }
            if short {
                crate::components::error_notice(ui, a, &contact_error(&CoreError::NotEnough), None);
            }
            let ready = !waiting && !blocked && password.ready(ask);
            let busy = if private {
                tr!("Sending the answer…")
            } else {
                tr!("Sending…")
            };
            let pressed = DialogFooter::new(tr!("Cancel"), tr!("Accept"))
                .busy(waiting, busy)
                .ready(ready)
                .cancel_enabled(!waiting)
                .entered(entered)
                .show(ui, a);
            accept = pressed == Pressed::Action && ready;
            return pressed == Pressed::Cancel;
        }
        ui.spacing_mut().item_spacing.y = 14.0;
        let words = private::answer_terms(contact, wallet.fees.contact_request);
        ui.add(crate::components::text_para(&p, &words, 14.0));
        if !private {
            reserve_notice(ui, &p, wallet);
        }
        if private && waiting {
            private::progress(ui, a, true);
        } else if let Some(error) = issue {
            let handle = contact.name.as_ref().map(|name| format!("@{name}"));
            return private::issue(ui, a, cx, error, place, handle.as_deref())
                .close_dialog();
        } else if let Some(reason) = &held {
            crate::components::pending_notice(ui, a, reason);
        }
        false
    });
    if accept && !blocked && !waiting {
        if let Some(command) = state.flow.command(
            Spend::AcceptContact {
                terms: terms.clone(),
            },
            ask,
            Some(terms),
        ) {
            asked.push(command);
            state.result = None;
        }
    } else if closed && !waiting {
        state.accepting = None;
        state.close_confirmation();
    }
}

/// The last line before a dialog's buttons when it sends a contact request or an answer: what
/// becomes public for good and what stays hidden (PRIV-1). Always there, not only on an error.
fn public_line(ui: &mut Ui, a: &mut Assets, text: &str) {
    let p = a.p;
    ui.horizontal_top(|ui| {
        ui.spacing_mut().item_spacing.x = 6.0;
        ui.add(a.icons.icon("info", p.muted, &p, 16.0));
        ui.add(crate::components::muted_para(&p, text, 12.0).line_height(17.0));
    });
}

/// The public visibility warning only applies to legacy requests.
const HIDE_HINT: &str =
    tr!("Hides the request on this computer only. On the network it stays, visible to everyone.");

/// "Hide" says what it does on hover and on keyboard focus, and the same words to a screen
/// reader as its description.
fn hide_hint(ui: &Ui, resp: egui::Response, private: bool) -> egui::Response {
    let hint = if private {
        tr!(
            "Anyone can send you a request without your consent. “Hide” removes it from this computer only."
        )
    } else {
        HIDE_HINT
    };
    let words = crate::i18n::t(hint).into_owned();
    let spoken = crate::i18n::spoken(hint);
    ui.ctx()
        .accesskit_node_builder(resp.id, |node| node.set_description(spoken));
    if resp.has_focus() && !resp.hovered() {
        resp.show_tooltip_text(words.clone());
    }
    resp.on_hover_text(words)
}

/// "Learn more about privacy ›" under the explanations: opens "Contact privacy".
fn privacy_link(ui: &mut Ui, a: &mut Assets, state: &mut ContactsState) {
    let p = a.p;
    let label = tr!("Learn more about privacy ›");
    let resp = ui
        .add(egui::Button::new(txt(label, 13.0, Weight::SemiBold, p.accent)).frame(false))
        .on_hover_cursor(egui::CursorIcon::PointingHand);
    crate::components::named(&resp, egui::WidgetType::Button, true, label);
    // The dialog closed: the focus comes back here once the page takes input again (egui drops
    // a focus given to a widget still under last frame's modal layer).
    if state.privacy_closed && ui.memory(|m| m.allows_interaction(ui.layer_id())) {
        state.privacy_closed = false;
        resp.request_focus();
    }
    if resp.clicked() {
        state.privacy = true;
    }
}

/// "Contact privacy": what DashPay makes public and what it keeps hidden, as verified in
/// docs/analysis/dashpay-privacy-2026-11-07.md. «Got it», the cross or Escape close it, and the
/// focus goes back to the link.
fn privacy_dialog(
    ui: &mut Ui,
    a: &mut Assets,
    state: &mut ContactsState,
    channel: ContactsChannel,
) {
    if !state.privacy {
        return;
    }
    const POINTS: [&str; 5] = [
        tr!(
            "Who sent a request to whom, and when, is visible to everyone, forever. A request can't be deleted or withdrawn."
        ),
        tr!(
            "Accepting a request means sending one back, so everyone can see who is in contact with whom. Unanswered requests are visible too."
        ),
        tr!(
            "Anyone can send you a request without your consent. “Hide” removes it from this computer only."
        ),
        tr!(
            "The profile (name, “About”, avatar) and @names are public. The avatar loads from someone else's server, which sees your IP."
        ),
        tr!(
            "The payment keys are encrypted, and each payment goes to a new address: the requests do not link the payments. Blockchain analysis may still link them."
        ),
    ];
    let private = [
        tr!(
            "New requests on this network are private: only you and the person you add see who you are and that you exchanged requests. They are paid from your Private pool."
        ),
        tr!(
            "Old public requests and contacts stay visible to everyone, forever: who, to whom and when. They can't be deleted or withdrawn."
        ),
        POINTS[2],
        POINTS[3],
        POINTS[4],
        tr!(
            "Backup does not include private contact sync data or pending private payments. After restoring, let private sync finish before sending a new request."
        ),
    ];
    let points: &[&str] = match channel {
        ContactsChannel::Private => &private,
        ContactsChannel::Public => &POINTS,
        ContactsChannel::Unknown => &POINTS[2..],
    };
    let closed = Dialog::titled(
        "contacts-privacy",
        "info",
        tr!("Contact privacy"),
        if channel == ContactsChannel::Public {
            520.0
        } else {
            private::width(ui, 560.0)
        },
    )
    .show(ui, a, |ui, a, part| {
        let p = a.p;
        if part == Part::Footer {
            // The footer: always in the window.
            let mut close = false;
            button_row(ui, |ui| {
                if button(ui, a, tr!("Got it"), ButtonKind::Primary, None).clicked() {
                    close = true;
                }
            });
            return close;
        }
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 10.0;
            for &point in points {
                ui.horizontal_top(|ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    ui.label(muted_txt(&p, "•", 14.0));
                    ui.add(crate::components::text_para(&p, point, 14.0).line_height(20.0));
                });
            }
        });
        false
    });
    if closed {
        state.privacy = false;
        state.privacy_closed = true;
    }
}

/// The profile a name leads to: picture, name, "Bio", id.
fn found_box(ui: &mut Ui, a: &mut Assets, found: &ResolvedName, asked: &mut Vec<Command>) {
    let p = a.p;
    let display = found
        .display
        .clone()
        .unwrap_or_else(|| format!("@{}", found.name));
    let profile = found.profile.clone().unwrap_or_default();
    egui::Frame::new()
        .fill(p.raised)
        .corner_radius(12)
        .inner_margin(Margin::same(14))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 8.0;
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 10.0;
                let (face, _) = ui.allocate_exact_size(vec2(36.0, 36.0), Sense::hover());
                avatar(
                    ui,
                    a,
                    face,
                    &found.identity_id,
                    &display,
                    profile.avatar.as_deref(),
                    &mut |cmd| asked.push(cmd),
                );
                ui.label(semibold_txt(&p, &display, 14.0));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let note = if found.profile.is_some() {
                        tr!("profile")
                    } else {
                        tr!("no profile")
                    };
                    ui.label(muted_txt(&p, note, 12.0));
                });
            });
            if let Some(about) = &profile.about {
                ui.add(
                    crate::components::muted_para(&p, &format!("«{about}»"), 12.0)
                        .line_height(17.0),
                );
            }
            ui.add(
                crate::components::muted_para(
                    &p,
                    &format!(
                        tr!("identity {} · @{} verified by a Platform proof"),
                        crate::text::whole(&found.identity_id),
                        found.name
                    ),
                    12.0,
                )
                .line_height(17.0),
            );
        });
}

/// What a dialog says when the identity has less than the network wants before it writes:
/// the price is not the whole of it, and the write is refused below this. Nothing while the balance
/// is not read yet.
fn balance_warning(credits: Option<Duffs>, needed: Duffs) -> Option<String> {
    (credits? < needed).then(|| {
        format!(
            tr!("The network checks a reserve before it writes: with less than ≈ {amount} on the identity it may refuse. Less is charged."),
            amount = crate::format::amount(needed)
        )
    })
}

/// The identity's credits, once read and checked in this run: kept ones claim no lack
fn known_credits(wallet: &Wallet) -> Option<Duffs> {
    (wallet.balances.credits_read && wallet.balances.credits_checked)
        .then_some(wallet.balances.credits)
}

/// The identity's credits, read and checked, do not cover the answer as estimated (
/// AC-T3): «Accept» is refused before the password, with the reason.
fn answer_short(credits: Option<Duffs>, fee: Duffs) -> bool {
    credits.is_some_and(|c| c < fee)
}

/// [`balance_warning`] for whatever sends a contact request or an answer.
pub(super) fn reserve_warning(wallet: &Wallet) -> Option<String> {
    balance_warning(known_credits(wallet), wallet.fees.contact_request_balance)
}

/// [`reserve_warning`] as a line of text.
pub(super) fn reserve_line(ui: &mut Ui, p: &crate::theme::Palette, warning: &str) {
    ui.add(crate::components::muted_para(p, warning, 13.0));
}

/// [`reserve_line`] in a dialog, if the identity has too little.
fn reserve_notice(ui: &mut Ui, p: &crate::theme::Palette, wallet: &Wallet) {
    if let Some(warning) = reserve_warning(wallet) {
        reserve_line(ui, p, &warning);
    }
}

pub(crate) fn payment_problem(c: &Contact) -> Option<String> {
    private::channel_problem(c)
}

pub(crate) fn private_error(error: PrivateContactError) -> String {
    private::issue_text(error, Place::List, None)
}

/// Why a contact action did not happen, in words.
pub fn contact_error(e: &CoreError) -> String {
    match e {
        CoreError::PrivateContact(error) => private_error(*error),
        CoreError::NotAvailable(why) => format!("{why}."),
        CoreError::NotSynced => {
            tr!("Wait for the sync: the masternode lists and the identity are needed.").into()
        }
        CoreError::NotEnough => {
            tr!("The identity does not have enough credits for the write.").into()
        }
        CoreError::NameNotFound => tr!("There is no such name in DPNS.").into(),
        CoreError::BadName => {
            tr!("This is not a Dash name: 3–63 letters, digits and hyphens.").into()
        }
        other => crate::text::failed(tr!("It did not work"), other),
    }
}

impl crate::screen_state::ScreenState for ContactsState {
    #[cfg(all(test, demo_core, feature = "dev-tools"))]
    fn flows(&mut self) -> Vec<&mut dyn crate::components::spend_flow::AnyFlow> {
        let mut flows: Vec<&mut dyn crate::components::spend_flow::AnyFlow> = vec![&mut self.flow];
        // «Send the request again»'s flow too.
        if let Some(window) = &mut self.resend {
            flows.push(&mut window.flow);
        }
        flows
    }

    fn forget(&mut self, why: crate::screen_state::Why) {
        match why {
            crate::screen_state::Why::WalletSwitch => *self = Self::default(),
            crate::screen_state::Why::IdentitySwitch => {
                let refusals = std::mem::take(&mut self.refusals);
                self.on_lock();
                self.refusals = refusals;
            }
            crate::screen_state::Why::Lock => self.on_lock(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use evolite_api::{Chain, Proof};

    /// Below what the network wants the dialog says so, at it or above nothing is added.
    #[test]
    fn the_dialog_warns_only_below_the_balance_the_network_wants() {
        assert!(balance_warning(Some(126_042), 230_000).is_some());
        assert!(balance_warning(Some(230_000), 230_000).is_none());
        assert!(
            balance_warning(None, 230_000).is_none(),
            "a balance not read yet says nothing"
        );
    }

    /// AC-T3: 80 000 of credits against an answer estimated at 92 648 — refused before
    /// the password; enough, or not read yet — not refused.
    #[test]
    fn an_answer_the_credits_do_not_cover_is_refused_first() {
        assert!(answer_short(Some(80_000), 92_648));
        assert!(!answer_short(Some(92_648), 92_648));
        assert!(
            !answer_short(None, 92_648),
            "not read yet: the network decides"
        );
    }

    #[test]
    fn not_enough_credits_goes_when_the_credits_or_identity_change() {
        let mut state = ContactsState {
            result: Some(Err(CoreError::NotEnough)),
            ..Default::default()
        };
        state.forget_not_enough_after_top_up(Some(100), Some("a"));
        assert!(state.result.is_some(), "as it was: it stays");
        state.forget_not_enough_after_top_up(Some(100), Some("a"));
        assert!(state.result.is_some(), "the same credits: it stays");
        state.forget_not_enough_after_top_up(Some(300), Some("a"));
        assert!(state.result.is_none(), "topped up: gone");

        state.result = Some(Err(CoreError::NotEnough));
        state.forget_not_enough_after_top_up(Some(100), Some("a"));
        state.forget_not_enough_after_top_up(Some(100), Some("b"));
        assert!(state.result.is_none(), "another identity: gone");

        state.result = Some(Err(CoreError::WrongPassword));
        state.forget_not_enough_after_top_up(Some(100), Some("a"));
        state.forget_not_enough_after_top_up(Some(900), Some("a"));
        assert!(state.result.is_some(), "another refusal is left alone");

        state.result = Some(Err(CoreError::NotEnough));
        state.forget_not_enough_after_top_up(None, Some("a"));
        state.forget_not_enough_after_top_up(Some(5), Some("a"));
        state.forget_not_enough_after_top_up(Some(5), Some("a"));
        assert!(
            state.result.is_some(),
            "a balance read only now is no top-up"
        );
    }

    /// P3: a new refusal starts from the balance it came at, not the first one's.
    #[test]
    fn a_second_refusal_is_measured_from_its_own_balance() {
        let mut state = ContactsState {
            hiding: true,
            ..Default::default()
        };
        state.on_done(None, &Err(CoreError::NotEnough));
        state.forget_not_enough_after_top_up(Some(100), Some("a"));
        state.hiding = true;
        state.on_done(None, &Err(CoreError::NotEnough));
        state.forget_not_enough_after_top_up(Some(50), Some("a"));
        state.forget_not_enough_after_top_up(Some(80), Some("a"));
        assert!(state.result.is_none(), "topped up from 50 to 80: gone");
    }

    /// PRIV-1 P3: a lock closes «Contact privacy» with the other dialogs, and its link does
    /// not take the focus on the next visit.
    #[test]
    fn a_lock_closes_the_privacy_dialog() {
        let mut state = ContactsState {
            accepting: Some("id".into()),
            privacy: true,
            privacy_closed: true,
            ..Default::default()
        };
        state.on_lock();
        assert!(state.accepting.is_none());
        assert!(!state.privacy);
        assert!(!state.privacy_closed);
    }

    fn op(kind: ActivityKind) -> Activity {
        Activity {
            id: 1,
            kind,
            chain: Chain::Core,
            at: 0,
            amount: 1,
            proof: Proof::ChainLock,
            txid: None,
            fee: None,
            block: None,
            address: None,
            layers: evolite_api::layer::CORE,
            flow: evolite_api::Flow::Out,
            key: String::new(),
            detail: None,
            note: None,
            rate: None,
            tax_transfer: false,
        }
    }

    #[test]
    fn lists_a_contacts_payments_both_ways() {
        let history = [
            op(ActivityKind::Sent { to: "@bob".into() }),
            op(ActivityKind::Received {
                from: Some("@bob".into()),
            }),
            op(ActivityKind::Sent {
                to: "@alice".into(),
            }),
            op(ActivityKind::CreditTransfer { to: "@bob".into() }),
        ];
        assert_eq!(paid(&history, "@bob").count(), 2, "Core payments only");
    }

    /// "Add to contacts" from the Send screen is answered as `contact` too: the open
    /// "Add a contact" here stays, and shows no result of a request it did not send.
    #[test]
    fn an_answer_to_the_send_screen_is_not_taken_here() {
        let mut state = ContactsState {
            adding: Some(AddContact::default()),
            ..Default::default()
        };
        state.on_done(None, &Ok(()));
        assert!(state.adding.is_some() && state.result.is_none());
        state.hiding = true;
        state.on_done(None, &Ok(()));
        assert!(state.adding.is_none() && state.result == Some(Ok(())));
    }

    #[test]
    fn a_picture_that_did_not_download_is_said_whole_in_every_language() {
        // (Reopened): the core's reason has its own colon ("…: PNG, JPEG, …"), and
        // "{}: {}." took the whole sentence by that colon, leaving the reason English.
        use crate::i18n::{Lang, t_in};
        let reasons = [
            "the link is not a picture: PNG, JPEG, GIF, WebP or SVG is needed",
            "the picture is over 1 MB",
            "an address on this computer or the local network — such links are not opened",
        ];
        for reason in reasons {
            let why = format!(tr!("The picture did not download: {e}"), e = reason);
            let shown = contact_error(&CoreError::NotAvailable(why));
            for lang in Lang::ALL.into_iter().filter(|l| *l != Lang::En) {
                let t = t_in(lang, &shown);
                for english in ["did not download", reason] {
                    assert!(!t.contains(english), "{lang:?}: {t}");
                }
            }
        }
    }
}

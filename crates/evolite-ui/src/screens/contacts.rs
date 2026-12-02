//! 19 · Contacts: DashPay requests and contacts of the identity, with their profiles. A request
//! from someone is answered with "Accept" (ours back: the contact is made) or hidden; a
//! contact opens its profile (22) or the Send screen. "Add a contact" (20) finds a name and
//! sends our request. Everything is asked of the core; nothing is written here.

use super::txt;
use crate::components::{
    Assets, ButtonKind, FieldKind, Part, avatar, button, button_enabled, button_row, card,
    dialog_with_footer, dialog_with_header_and_footer, field_label, inner, kv_row, notice,
    page_header, text_field,
};
use crate::context::Ctx;
use crate::text::{self, name_problem, plural};
use crate::theme::{Weight, mono, sans};
use chrono::{DateTime, Local};
use egui::{Align, Align2, Layout, Margin, Rect, Sense, Ui, pos2, vec2};
use evolite_api::{
    Activity, ActivityKind, Command, Contact, ContactState, CoreError, Duffs, Profile,
    ResolvedName, Spend, Wallet,
};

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
    /// FEAT-0057 П4: the search over requests and contacts, from 9 of them (З-2).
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
    /// A request or an answer (TECH-spend-flow): "password for every payment" in it — both
    /// cost credits (BUG-42) — sent once, its own answer only.
    pub flow: crate::components::spend_flow::SpendFlow<()>,
    /// "Accept" on a request: the identity whose request waits in "Accept the request" (what
    /// the answer makes public, and the password when asked).
    pub accepting: Option<String>,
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
    /// FEAT-0057 П2 (R-2.2): DashPay's keys are missing — requests and «Accept» cannot work.
    pub keys_missing: bool,
    /// П2 r2: how many times «Check again» asked the core to read the identity's keys.
    pub reads_asked: u32,
    /// П2 r2 nit: the identity whose keys «Check again» asked for, until the core answers
    /// ([`Self::on_keys_read`]): its row says «checking…», not the failure it is retrying.
    pub read_asked: Option<String>,
    /// FEAT-0020-resend: what the shown identity owes, this frame (R-9, R-11).
    owed: Option<evolite_api::Resend>,
    /// FEAT-0020-resend R-9: «Send the request again» from a contact's card.
    pub resend: Option<crate::screens::identity::resend::ResendWindow>,
}

#[derive(Default)]
pub struct AddContact {
    pub name: String,
    /// The name last sent to the core, and its answer.
    pub asked: String,
    pub resolution: Option<Result<ResolvedName, CoreError>>,
    /// «QR» in the name field (FEAT-0006), and what it said until the name is typed again.
    pub scanner: crate::qr_scan::Scanner,
    pub qr_error: Option<&'static str>,
    /// When [`Self::asked`] went to the core: a long silence is said in words (BUG-87).
    pub asked_at: Option<std::time::Instant>,
    /// The names suggested under the field (FEAT-0039), their rows for this frame, and the
    /// field's widget id as last drawn.
    pub names: crate::components::name_suggest::NameSuggest,
    pub name_rows: Vec<crate::components::name_suggest::Row>,
    pub field: Option<egui::Id>,
}

impl ContactsState {
    /// П2 r2 nit: the core answered a read of the identity's keys: the row says what it found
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

    /// BUG-110: "Not enough credits" stays until the identity has more or another identity is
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

    /// The core's answer to a contact request, an answer or "Hide". Only one this screen
    /// sent: "Add to contacts" on the Send screen is answered the same way.
    pub fn on_done(&mut self, ask: Option<u64>, result: &Result<(), CoreError>) {
        let result = if self.flow.on_done(ask, result) {
            // A wrong password is said under its field.
            let Some(((), result)) = self.flow.take_result() else {
                return;
            };
            result
        } else if ask.is_none() && self.hiding {
            self.hiding = false;
            result.clone()
        } else {
            return;
        };
        let result = &result;
        if result.is_ok() {
            self.adding = None;
            self.accepting = None;
        }
        self.result = Some(result.clone());
        // A new answer is measured from the balance it comes at (BUG-110 r1).
        self.refused_with = None;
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
        // FEAT-0020-resend: «Send the request again» closes, its password wiped.
        self.resend = None;
        self.hiding = false;
        self.accepting = None;
        self.privacy = false;
        self.privacy_closed = false;
    }

    /// The core's names for the suggestions (FEAT-0039).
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
            // BUG-292 (R-5.1): the date both had a request, the later one; none known — no date.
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
/// "…" (in reading order, so in Arabic the left end goes: BUG-117).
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

/// FEAT-0057 П2 (R-2.2): DashPay cannot send or answer a request from `id` here — its pair does
/// not work here (K7), or the identity has no key of this wallet to sign with (R-1.2, 1). Only
/// once whose the keys are is known: «not known» is not «missing» (BUG-243).
pub fn keys_missing(id: &evolite_api::Identity) -> bool {
    // П2 r2: only the keys read in this run (BUG-338); kept from before, nothing is turned off.
    id.read
        && evolite_api::key_plan::ready(&id.keys)
            .is_some_and(|r| !r.ours || crate::screens::identity::needs_dashpay(id))
}

/// П2 r2 nit: the row as shown — «checking…» while «Check again» waits for its answer (`asked`),
/// the read not in yet.
pub fn keys_row_shown(id: &evolite_api::Identity, asked: bool) -> KeysRow {
    match keys_row(id) {
        KeysRow::CouldNotCheck if asked => KeysRow::Checking,
        row => row,
    }
}

/// П2 r2: what the «DashPay keys» row says — from the keys read in this run only (BUG-338's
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

/// FEAT-0057 П2 (R-2.1): the «DashPay keys» row says «yes» — none of R-1.2's states 1–3 (a key
/// of this wallet, the sign-in key, a DECRYPTION key) and DashPay works here.
fn keys_ready(id: &evolite_api::Identity, ready: &evolite_api::IdentityReady) -> bool {
    ready.ours && ready.sign_in && ready.dashpay && !crate::screens::identity::needs_dashpay(id)
}

/// FEAT-0057 П2: one row of the block — what, its state word, and its action on the right.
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
        ui.label(txt("·", 13.0, Weight::Regular, p.muted));
        ui.label(txt(state, 13.0, Weight::Regular, ink));
        if let Some(action) = action {
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| action(ui));
        }
    });
}

/// FEAT-0057 П2 (UC-2.1): «What DashPay contacts need · @x» and «N of 3» — the identity, its
/// name, DashPay's keys, each missing one with its way: «Add a name», «Add keys · ≈ fee» (one
/// update, BUG-286/298's path: UC-2.2), or why it cannot be done here (R-2.3), or the credits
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
    // П2 r2: a name there and the keys only being checked — nothing to say yet.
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
            ui.label(txt(
                &format!(tr!("What DashPay contacts need · {}"), me),
                14.0,
                Weight::SemiBold,
                p.text,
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
            ui.add(crate::components::para(
                tr!("Without a name you are found only by id"),
                12.0,
                Weight::Regular,
                p.muted,
            ));
        }
        match row {
            KeysRow::Yes => need_row(ui, &p, tr!("DashPay keys"), yes, None),
            // П2 r2: kept from before — not «no» on keys that may have changed since.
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
                        crate::components::para(
                            &evolite_core::key_refusal::words(refusal),
                            12.0,
                            Weight::Regular,
                            p.muted,
                        )
                        .line_height(16.0),
                    );
                }
                Ok(_) if short => {
                    ui.horizontal(|ui| {
                        ui.label(txt(
                            &format!(tr!("≈ {} of credits needed"), crate::format::amount(fee)),
                            12.0,
                            Weight::Regular,
                            p.danger,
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
    // П2 r2 (BUG-338's way): the identity read from Platform again.
    if read_again {
        *reads_asked += 1;
        *read_asked = Some(id.id.clone());
        cx.send(Command::ReadIdentityKeys {
            identity: id.id.clone(),
        });
    }
}

/// A request's date; not known — said so, never another date in its place (BUG-292, §8d).
fn day_or_unknown(at: Option<evolite_api::Timestamp>, now: DateTime<Local>) -> String {
    at.map_or_else(|| tr!("time unknown").into(), |at| text::when(at, now))
}

/// FEAT-0057 П4 (З-2): from this many requests and contacts together, the search.
pub const SEARCH_FROM: usize = 9;

/// UC-4.2 (BUG-268's rule): `@name` from its start, a word of the display name from its start,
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
        // reader too (BUG-41).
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
        // FEAT-0057 П5 (UC-5.2): the date of each side's request, both for a contact (the later).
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

#[allow(
    clippy::too_many_lines,
    reason = "kept as one piece when the rule came in (TECH-quality-stage1); split it when it next changes"
)]
pub fn contacts(ui: &mut Ui, a: &mut Assets, cx: &mut Ctx, state: &mut ContactsState) {
    // BUG-262: no identity — its empty state, not «Add a contact» and «My QR» that cannot act.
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
    let shown_identity = wallet.identity.as_ref().map(|i| i.id.clone());
    let now = cx.now;
    let mut asked: Vec<Command> = Vec::new();
    ui.spacing_mut().item_spacing.y = 22.0;
    page_header(ui, a, tr!("Contacts"), None, |ui, a| {
        let has_identity = wallet.identity.is_some();
        // FEAT-0020, FEAT-0057 П2 (R-2.2): without DashPay's keys of this wallet a request
        // cannot go.
        let dashpay = wallet.identity.as_ref().is_some_and(|id| !keys_missing(id));
        let why = if has_identity {
            tr!("First add the DashPay keys")
        } else {
            tr!("An identity is needed first: it signs the request")
        };
        if button_enabled(
            ui,
            a,
            tr!("Add a contact"),
            ButtonKind::Primary,
            None,
            has_identity && dashpay,
        )
        .on_disabled_hover_text(crate::i18n::t(why).into_owned())
        .clicked()
        {
            state.adding = Some(AddContact::default());
            state.result = None;
        }
        let named = wallet.identity.as_ref().and_then(|i| i.name()).is_some();
        if button_enabled(ui, a, tr!("My QR"), ButtonKind::Secondary, None, named)
            .on_disabled_hover_text(
                crate::i18n::t(tr!("An identity with a name is needed first")).into_owned(),
            )
            .clicked()
        {
            state.my_qr = true;
        }
    });
    // BUG-204, BUG-212: the files of this screen that did not read and were set aside.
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
    // FEAT-0057 П4: from 9 requests and contacts together, a search over what the snapshot has
    // (R-4.1); kept only while this screen is drawn, for this identity (R-4.4, A4.4).
    let pass = ui.ctx().cumulative_pass_nr();
    let me = wallet.identity.as_ref().map(|i| i.id.clone());
    if state.search_for != me || pass > state.search_seen + 1 {
        state.search.clear();
        state.search_for = me;
    }
    state.search_seen = pass;
    let searchable = all_requests.len() + all_known.len() >= SEARCH_FROM;
    let query = state.search.trim().to_owned();
    let searching = searchable && !query.is_empty();
    let requests: Vec<&Contact> = all_requests
        .iter()
        .copied()
        .filter(|c| !searching || contact_matches(c, &query))
        .collect();
    let known: Vec<&Contact> = all_known
        .iter()
        .copied()
        .filter(|c| !searching || contact_matches(c, &query))
        .collect();
    // A section's count: «2 of 14» while searching (UC-4.2).
    let counted = |shown: usize, of: usize| {
        if searching {
            format!(tr!("{} of {}"), shown, of)
        } else {
            of.to_string()
        }
    };

    egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
        ui.spacing_mut().item_spacing.y = 16.0;
        let total = ui.available_width();
        ui.add(
            crate::components::para(
                tr!("DashPay contacts: you exchanged requests. The requests themselves are public; the payment keys inside them are encrypted. Each payment goes to a new address from the contact's keys. A request is a write to Platform paid for by the identity's credits."),
                14.0,
                Weight::Regular,
                p.muted,
            )
            .line_height(21.0),
        );
        // FEAT-0057 П2: what contacts need, in place of K7's card and BUG-286's warning; the
        // list stays under it, its buttons off without the keys (R-2.2).
        state.keys_missing = wallet.identity.as_ref().is_some_and(keys_missing);
        if let Some(id) = wallet.identity.as_ref() {
            needs_block(
                ui,
                a,
                cx,
                id,
                (&mut state.reads_asked, &mut state.read_asked),
            );
        }
        state.forget_not_enough_after_top_up(
            known_credits(wallet),
            wallet.identity.as_ref().map(|i| i.id.as_str()),
        );
        if let Some(Err(e)) = &state.result {
            crate::components::error_notice(ui, a, &contact_error(e), crate::text::error_details(e).as_deref());
        }
        if searchable {
            search_field(ui, &p, total, &mut state.search);
        }
        // UC-4.3: nothing found — said, with the way to the name on the network.
        if searching && requests.is_empty() && known.is_empty() {
            ui.label(txt(
                &format!(tr!("No contacts match \"{}\""), crate::i18n::own(&query)),
                14.0,
                Weight::Regular,
                p.muted,
            ));
            let bare = query.trim_start_matches('@');
            if crate::screens::collection::is_dash_name(bare)
                && button(
                    ui,
                    a,
                    &format!(tr!("Find @{} in DPNS"), crate::i18n::own(bare)),
                    ButtonKind::Secondary,
                    None,
                )
                .clicked()
            {
                state.adding = Some(AddContact {
                    name: format!("@{bare}"),
                    ..AddContact::default()
                });
            }
        }

        if !requests.is_empty() {
            ui.label(txt(
                &format!(tr!("Requests · {}"), counted(requests.len(), all_requests.len())),
                15.0,
                Weight::SemiBold,
                p.text,
            ));
            list(ui, a, total, &requests, now, state, &mut asked);
        }
        ui.label(txt(
            &format!(tr!("Contacts · {}"), counted(known.len(), all_known.len())),
            15.0,
            Weight::SemiBold,
            p.text,
        ));
        if known.is_empty() && !searching {
            card(&p, Margin::same(28)).show(ui, |ui| {
                ui.set_width(inner(total, 28));
                ui.vertical_centered(|ui| {
                    ui.label(txt(
                        tr!("No contacts yet. Add someone by their @name."),
                        14.0,
                        Weight::Regular,
                        p.muted,
                    ))
                });
            });
        } else if !known.is_empty() {
            list(ui, a, total, &known, now, state, &mut asked);
        }

        // Three explanations side by side from about 760 px, else one under another. The
        // cards of a row are as tall as the tallest (FEAT-0034 item 6), as on Apps.
        let spec = crate::components::GridSpec {
            // 3 × 242 + 2 × 16 = 758: three a row from about 760 px, as before.
            min_w: 242.0,
            gap: egui::vec2(16.0, 16.0),
            max_cols: 3,
            balanced: true,
        };
        crate::components::grid(ui, HOW.len(), spec, |ui, i, w, cell| {
            let (icon, title, body) = HOW[i];
            cell.card(ui, card(&p, Margin::same(18)), |ui| {
                ui.set_width(inner(w, 18));
                ui.spacing_mut().item_spacing.y = 8.0;
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    ui.add(a.icons.icon(icon, p.text, &p, 18.0));
                    ui.label(txt(title, 14.0, Weight::SemiBold, p.text));
                });
                ui.add(
                    crate::components::para(body, 12.0, Weight::Regular, p.muted).line_height(18.0),
                );
            });
        });
        privacy_link(ui, a, state);
    });

    if state.adding.is_some() {
        add_contact(ui, a, cx, wallet, state, &mut asked);
    }
    if state.my_qr {
        my_qr(ui, a, wallet, &mut state.my_qr);
    }
    accept_dialog(ui, a, wallet, state, &mut asked);
    privacy_dialog(ui, a, state);
    if let Some(id) = state.profile.clone() {
        match wallet.contacts.iter().find(|c| c.identity_id == id) {
            Some(contact) => profile_dialog(
                ui,
                a,
                contact,
                (&wallet.activity, cx.snap.sync.contacts_rescan),
                now,
                state,
                &mut asked,
            ),
            None => state.profile = None,
        }
    }
    for command in asked {
        cx.send(command);
    }
    if let Some(identity) = shown_identity {
        crate::screens::identity::resend::window(ui, a, cx, &mut state.resend, &identity);
    }
}

fn list(
    ui: &mut Ui,
    a: &mut Assets,
    total: f32,
    rows: &[&Contact],
    now: DateTime<Local>,
    state: &mut ContactsState,
    asked: &mut Vec<Command>,
) {
    let p = a.p;
    card(&p, Margin::ZERO).show(ui, |ui| {
        ui.set_width(inner(total, 0));
        ui.spacing_mut().item_spacing.y = 0.0;
        for (i, contact) in rows.iter().enumerate() {
            if i > 0 {
                let (line, _) =
                    ui.allocate_exact_size(vec2(ui.available_width(), 1.0), Sense::hover());
                ui.painter().rect_filled(line, 0, p.line);
            }
            row(ui, a, contact, now, state, asked);
        }
    });
}

/// One contact: avatar, @name and short id, who they are to us, when, and what can be done.
/// A click on the row opens the profile.
/// BUG-231 R-3, R-5: «Needs a new request» on an established contact whose request points to a
/// disabled key; gone by itself once platform-wallet clears the mark.
fn needs_request(c: &Contact) -> Option<&'static str> {
    (c.state == ContactState::Established && c.channel_broken).then_some(tr!("Needs a new request"))
}

/// FEAT-0020-resend R-9: an established contact owed a request from the shown identity.
fn waits_for_us(owed: Option<&evolite_api::Resend>, c: &Contact) -> bool {
    c.state == ContactState::Established
        && crate::screens::identity::resend::waits(owed, &c.identity_id)
}

fn row(
    ui: &mut Ui,
    a: &mut Assets,
    c: &Contact,
    now: DateTime<Local>,
    state: &mut ContactsState,
    asked: &mut Vec<Command>,
) {
    let p = a.p;
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), 77.0), Sense::click());
    crate::components::named(&response, egui::WidgetType::Button, true, &{
        let mut name = format!("{} · {}", c.handle(), shown_name(c));
        if let Some(tag) = needs_request(c) {
            name = format!("{name} · {tag}");
        }
        if waits_for_us(state.owed.as_ref(), c) {
            name = format!("{name} · {}", tr!("Waiting for your request"));
        }
        name
    });
    let response = response.on_hover_cursor(egui::CursorIcon::PointingHand);
    if response.hovered() {
        ui.painter().rect_filled(rect.shrink(1.0), 12, p.raised);
    }
    let cy = rect.center().y;
    let face = Rect::from_min_size(pos2(rect.left() + 20.0, cy - 22.0), vec2(44.0, 44.0));
    let picture = c.profile.avatar.as_deref();
    avatar(
        ui,
        a,
        face,
        &c.identity_id,
        &shown_name(c),
        picture,
        &mut |cmd| asked.push(cmd),
    );
    let painter = ui.painter();
    let x = face.right() + 16.0;
    let handle = painter.text(
        pos2(x, cy - 2.0),
        Align2::LEFT_BOTTOM,
        crate::i18n::t(&c.handle()),
        sans(15.0, Weight::SemiBold),
        p.text,
    );
    let id_rect = painter.text(
        pos2(handle.right() + 8.0, handle.center().y),
        Align2::LEFT_CENTER,
        crate::i18n::t(&crate::text::whole(&c.identity_id)),
        mono(12.0, Weight::Regular),
        p.muted,
    );
    // BUG-231 R-3: a contact that cannot be paid until it sends a new request.
    let mut tag_x = id_rect.right() + 8.0;
    if let Some(tag) = needs_request(c) {
        let at = painter.text(
            pos2(tag_x, handle.center().y),
            Align2::LEFT_CENTER,
            crate::i18n::t(tag),
            sans(12.0, Weight::Medium),
            p.danger,
        );
        tag_x = at.right() + 8.0;
    }
    // FEAT-0020-resend R-9: it waits for a request from us — both marks when both are true.
    if waits_for_us(state.owed.as_ref(), c) {
        painter.text(
            pos2(tag_x, handle.center().y),
            Align2::LEFT_CENTER,
            crate::i18n::t(tr!("Waiting for your request")),
            sans(12.0, Weight::Medium),
            p.accent,
        );
    }

    let buttons: &[(&str, ButtonKind, f32)] = match c.state {
        ContactState::Incoming => &[
            (tr!("Accept"), ButtonKind::Primary, 112.0),
            (tr!("Hide"), ButtonKind::Ghost, 96.0),
        ],
        ContactState::Established => &[(tr!("Send"), ButtonKind::Ghost, 112.0)],
        ContactState::Outgoing => &[],
    };
    let buttons_w: f32 = buttons.iter().map(|b| b.2 + 8.0).sum();
    let right = rect.right() - 20.0 - buttons_w;
    let (label, when) = when_line(c, now);
    let label_rect = painter.text(
        pos2(right, cy - 1.0),
        Align2::RIGHT_BOTTOM,
        crate::i18n::t(label),
        sans(11.0, Weight::Regular),
        p.muted,
    );
    painter.text(
        pos2(right, cy + 1.0),
        Align2::RIGHT_TOP,
        crate::i18n::t(&when),
        sans(13.0, Weight::Medium),
        p.text,
    );
    // The line under the name stops before the right column.
    let room = (label_rect.left().min(right - 140.0) - x - 16.0).max(80.0);
    ui.painter().text(
        pos2(x, cy + 2.0),
        Align2::LEFT_TOP,
        about_shown(
            ui.ctx(),
            &about_line(c, now),
            sans(13.0, Weight::Regular),
            room,
        ),
        sans(13.0, Weight::Regular),
        p.muted,
    );

    let mut bx = rect.right() - 20.0 - buttons_w + 8.0;
    let mut clicked_button = false;
    for (label, kind, w) in buttons {
        let r = Rect::from_min_size(pos2(bx, cy - 20.5), vec2(*w, 41.0));
        // A child UI: placing the button must not move the parent's cursor.
        let mut child = ui.new_child(egui::UiBuilder::new().max_rect(r));
        // FEAT-0057 П2 (R-2.2): no answer goes without DashPay's keys.
        let no_keys = *label == tr!("Accept") && state.keys_missing;
        let enabled = !state.waiting() && !no_keys;
        let mut resp = button_enabled(&mut child, a, label, *kind, Some(*w), enabled);
        if no_keys {
            resp = resp.on_disabled_hover_text(
                crate::i18n::t(tr!("First add the DashPay keys")).into_owned(),
            );
        }
        if *label == tr!("Hide") {
            resp = hide_hint(&child, resp);
        }
        if resp.clicked() {
            clicked_button = true;
            match *label {
                // The answer is public for good: "Accept the request" says so first, and asks
                // for the password when the wallet wants it (PRIV-1, BUG-42).
                tr!("Accept") => {
                    state.flow.password.forget();
                    state.accepting = Some(c.identity_id.clone());
                    state.result = None;
                }
                tr!("Hide") => {
                    asked.push(Command::HideRequest {
                        identity_id: c.identity_id.clone(),
                    });
                    state.hiding = true;
                    state.result = None;
                }
                _ => state.pay = Some(pay_to(c)),
            }
        }
        bx += w + 8.0;
    }
    if response.clicked() && !clicked_button {
        state.profile = Some(c.identity_id.clone());
    }
}

/// Core payments to and from `handle` (the core names a contact's payments by it), newest first.
fn paid<'a>(activity: &'a [Activity], handle: &'a str) -> impl Iterator<Item = &'a Activity> {
    activity.iter().filter(move |act| match &act.kind {
        // FEAT-0056: a payment to several counts for each contact among its recipients.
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

/// [`paid`]'s count, for the History filter's class test (FEAT-0056).
#[cfg(test)]
pub(crate) fn paid_for_tests(activity: &[Activity], handle: &str) -> usize {
    paid(activity, handle).count()
}

/// 22 · Contact profile: the picture, name, "Bio" and what we know of the contact, with its
/// latest payments.
#[allow(
    clippy::too_many_lines,
    reason = "kept as one piece when the rule came in (TECH-quality-stage1); split it when it next changes"
)]
fn profile_dialog(
    ui: &mut Ui,
    a: &mut Assets,
    c: &Contact,
    // History's lines, and whether the contacts' accounts are still rescanned (FEAT-0057 П5).
    (activity, rescan): (&[Activity], bool),
    now: DateTime<Local>,
    state: &mut ContactsState,
    asked: &mut Vec<Command>,
) {
    let name = shown_name(c);
    let mut pay = false;
    let mut resend = false;
    let close = dialog_with_header_and_footer(
        ui,
        a,
        "contact-profile",
        464.0,
        |ui, a| {
            let p = a.p;
            let (face, _) = ui.allocate_exact_size(vec2(72.0, 72.0), Sense::hover());
            avatar(
                ui,
                a,
                face,
                &c.identity_id,
                &name,
                c.profile.avatar.as_deref(),
                &mut |cmd| asked.push(cmd),
            );
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 4.0;
                ui.label(txt(&name, 20.0, Weight::Bold, p.text));
                let handle = match &c.name {
                    Some(n) => format!(tr!("@{n} · name verified"), n = n),
                    None => tr!("no DPNS name").into(),
                };
                ui.label(txt(&handle, 14.0, Weight::Medium, p.muted));
                ui.label(
                    egui::RichText::new(crate::i18n::t(&crate::text::whole(&c.identity_id)))
                        .font(mono(12.0, Weight::Regular))
                        .color(p.muted),
                )
                .on_hover_text(crate::i18n::t(&c.identity_id).into_owned());
            });
        },
        |ui, a, part| {
            let p = a.p;
            if part == Part::Footer {
                // The footer (BUG-122): always in the window.
                let mut close = false;
                button_row(ui, |ui| {
                    if button(ui, a, tr!("Close"), ButtonKind::Ghost, None).clicked() {
                        close = true;
                    }
                    if c.state == ContactState::Established
                        && button(ui, a, tr!("Send"), ButtonKind::Primary, None).clicked()
                    {
                        pay = true;
                        // Left open: «Cancel» on Send comes back to it (BUG-169 R-1).
                    }
                });
                return close;
            }
            about_block(ui, a, &c.profile);
            let value = mono(13.0, Weight::Medium);
            // FEAT-0057 П5 (BUG-292): each side's date, the day of the write in Platform (R-5.3),
            // and what was paid each way with how many payments (R-5.5) — no third date.
            let day =
                |at: Option<evolite_api::Timestamp>| at.map_or("—".to_string(), text::date_long);
            match c.state {
                ContactState::Established => {
                    kv_row(
                        ui,
                        &p,
                        tr!("You added"),
                        &day(c.record.you_added),
                        value.clone(),
                    );
                    kv_row(
                        ui,
                        &p,
                        tr!("They added"),
                        &day(c.record.they_added),
                        value.clone(),
                    );
                    ui.label(txt(
                        tr!("Time of the write in Platform"),
                        11.0,
                        Weight::Regular,
                        p.muted,
                    ));
                    let way = |total: evolite_api::Duffs, count: u32, exact: bool| {
                        let amount = crate::format::balance(total);
                        // A fee not known: the sum has it in it (Must 3, §8d).
                        let amount = if exact {
                            amount
                        } else {
                            format!("≈ {amount}")
                        };
                        if count == 0 {
                            amount
                        } else {
                            format!(
                                "{amount} · {}",
                                crate::i18n::t(&plural(count, tr!("payment"), tr!("payments")))
                            )
                        }
                    };
                    let sums = mono(13.0, Weight::Medium);
                    crate::components::kv_row_eye(
                        ui,
                        a,
                        tr!("Sent"),
                        &way(c.record.sent, c.record.sent_count, c.record.sent_exact),
                        sums.clone(),
                    );
                    kv_row(
                        ui,
                        &p,
                        tr!("Received"),
                        &way(c.record.received, c.record.received_count, true),
                        sums,
                    );
                    // §8d: the contacts' receiving accounts still being rescanned (BUG-221).
                    if rescan {
                        ui.label(txt(
                            tr!("still looking for payments…"),
                            12.0,
                            Weight::Regular,
                            p.muted,
                        ));
                    }
                }
                ContactState::Outgoing => {
                    kv_row(
                        ui,
                        &p,
                        tr!("Request sent"),
                        &day(c.record.you_added),
                        value.clone(),
                    );
                }
                ContactState::Incoming => {
                    kv_row(
                        ui,
                        &p,
                        tr!("Request received"),
                        &day(c.record.they_added),
                        value.clone(),
                    );
                }
            }
            if c.state == ContactState::Established {
                let count = plural(c.payments, tr!("payment"), tr!("payments"));
                let payments = match c.last_payment {
                    _ if c.payments == 0 => tr!("not yet").into(),
                    Some(last) => format!(
                        tr!("{count} · last {}"),
                        text::when(last, now),
                        count = count
                    ),
                    None => count,
                };
                // The latest of them, as the history names them — and hides them (BUG-73).
                // The card's one «Hide amounts» is beside «Sent» (FEAT-0057 П5), above: one
                // eye a screen.
                let handle = c.handle();
                let latest: Vec<_> = paid(activity, &handle).take(5).collect();
                kv_row(ui, &p, tr!("Payments"), &payments, value.clone());
                for act in latest {
                    kv_row(
                        ui,
                        &p,
                        &text::when(act.at, now),
                        &crate::format::signed_balance(act.amount),
                        mono(12.0, Weight::Regular),
                    );
                }
            }
            if let Some(at) = c.profile.updated_at {
                kv_row(ui, &p, tr!("Profile updated"), &text::date_long(at), value);
            }
            notice(
                ui,
                a,
                "shield",
                p.accent,
                &format!(
                    tr!(
                        "The name and “About” are {}'s own words: Platform confirms only the @name. The avatar is a picture by link: evolite checks its fingerprint from the profile and draws it in a separate process with no access to keys."
                    ),
                    c.handle()
                ),
            );
            // FEAT-0020-resend R-9, R-11: it cannot pay us until we send a new request.
            if crate::screens::identity::resend::blocked(state.owed.as_ref(), &c.identity_id) {
                notice(
                    ui,
                    a,
                    "warning",
                    p.danger,
                    crate::screens::identity::resend::blocked_words(),
                );
            } else if waits_for_us(state.owed.as_ref(), c) {
                notice(
                    ui,
                    a,
                    "warning",
                    p.accent,
                    tr!("This contact cannot pay you until you send them a new request."),
                );
                if button(
                    ui,
                    a,
                    tr!("Send the request again"),
                    ButtonKind::Secondary,
                    None,
                )
                .clicked()
                {
                    resend = true;
                }
            }
            // BUG-231 R-3: over «Send», which stays: the payment is refused before the password.
            if needs_request(c).is_some() {
                notice(
                    ui,
                    a,
                    "warning",
                    p.danger,
                    tr!(
                        "You cannot pay this contact by DashPay yet: their contact request points to a disabled key. Payments will work again once they send you a new contact request."
                    ),
                );
            }
            false
        },
    );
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
        ui.label(txt(
            tr!("A profile without “About”"),
            13.0,
            Weight::Regular,
            p.muted,
        ));
        return;
    };
    ui.vertical(|ui| {
        ui.spacing_mut().item_spacing.y = 6.0;
        ui.label(txt(tr!("Bio"), 12.0, Weight::Regular, p.muted));
        ui.add(crate::components::para(about, 14.0, Weight::Regular, p.text).line_height(20.0));
    });
}

/// 20 · Add a contact: a name, the profile it leads to, the cost, "Send the request".
#[allow(
    clippy::too_many_lines,
    reason = "kept as one piece when the rule came in (TECH-quality-stage1); split it when it next changes"
)]
fn add_contact(
    ui: &mut Ui,
    a: &mut Assets,
    cx: &mut Ctx,
    wallet: &Wallet,
    state: &mut ContactsState,
    asked: &mut Vec<Command>,
) {
    let Some(adding) = &mut state.adding else {
        return;
    };
    // A picture dropped on the dialog, then what a scan brought: a name goes into the field as
    // if typed (UC-5); anything else says why and leaves what was typed.
    if let Some(picture) = crate::qr_scan::dropped(ui.ctx()) {
        adding.scanner.start(ui.ctx(), picture);
    }
    if let Some(scanned) = adding.scanner.poll() {
        match name_from_qr(&scanned) {
            Ok(name) => {
                adding.name = name;
                adding.qr_error = None;
            }
            Err(why) => adding.qr_error = why,
        }
    }
    // The names suggested while the field has the focus (FEAT-0039): «@» is not needed here;
    // one's own identities are not offered, a contact is tagged and opens its card.
    let typing = adding
        .field
        .is_some_and(|id| ui.memory(|m| m.has_focus(id)));
    let typed_name = if typing {
        adding.name.clone()
    } else {
        String::new()
    };
    adding
        .names
        .follow(ui.ctx(), &typed_name, &mut |c| asked.push(c));
    adding.name_rows = if typing {
        crate::components::name_suggest::rank(
            &typed_name,
            crate::components::name_suggest::Place::AddContact,
            &wallet.contacts,
            &wallet.identities,
            adding.names.network(),
        )
    } else {
        Vec::new()
    };
    let mut open_card: Option<String> = None;
    // A name goes to the core once per change; the answer comes back as an event.
    let typed = adding.name.trim().to_string();
    if typed.trim_start_matches('@').len() >= 3 && typed != adding.asked {
        asked.push(Command::ResolveName {
            name: typed.clone(),
        });
        adding.asked = typed.clone();
        adding.resolution = None;
        adding.asked_at = Some(std::time::Instant::now());
    }
    let found = match &adding.resolution {
        Some(Ok(found)) if adding.asked == typed => Some(found.clone()),
        _ => None,
    };
    let me = wallet
        .identity
        .as_ref()
        .and_then(|i| i.name())
        .map_or_else(|| "identity".to_string(), |n| format!("@{n}"));
    let fee = wallet.fees.contact_request;
    let waiting = state.flow.waiting() || state.hiding;
    let result = state.result.clone();
    // The request costs credits: "password for every payment" asks for it here.
    let ask = crate::components::password_asked(cx.snap);
    // BUG-318: the credits as signed, read before the password borrows the flow.
    let credits = state.flow.credits(crate::components::Credits::of(wallet));
    let password = &mut state.flow.password;
    let mut send = false;
    let mut found_ready = false;
    let close = crate::components::dialog_with_summary(
        ui,
        a,
        "add-contact",
        "contacts",
        tr!("Add a contact"),
        464.0,
        |ui, a, part| {
            let p = a.p;
            // BUG-249: what is agreed to, pinned over the password: the write's fee and who
            // pays it.
            if part == Part::Summary {
                let value = mono(13.0, Weight::Medium);
                kv_row(
                    ui,
                    &p,
                    tr!("A write to Platform"),
                    &format!("≈ {}", crate::format::amount(fee)),
                    value.clone(),
                );
                kv_row(
                    ui,
                    &p,
                    tr!("Paid by"),
                    &format!(tr!("{me} · credits"), me = me),
                    value,
                );
                // FEAT-0057 П3: what the credits are now and after this write.
                crate::components::credits_after(
                    ui,
                    a,
                    &me,
                    credits,
                    crate::components::Charge::About(fee),
                );
                // FEAT-0004 FR-7: the large-spend tick with what it agrees to.
                password.summary_tick(ui, &p);
                return false;
            }
            if part == Part::Footer {
                // The footer (BUG-122): always in the window.
                if let Some(Err(e)) = &result
                    && !password.is_wrong()
                {
                    crate::components::error_notice(
                        ui,
                        a,
                        &contact_error(e),
                        crate::text::error_details(e).as_deref(),
                    );
                }
                let entered = password.field(ui, &p, "add-contact-password", ask);
                public_line(
                    ui,
                    a,
                    tr!(
                        "The request, and the fact that you are contacts, are visible to everyone and can't be deleted. The addresses for payments between you are hidden."
                    ),
                );
                let ready = found_ready && !waiting && password.ready(ask);
                let mut close = false;
                button_row(ui, |ui| {
                    if button(ui, a, tr!("Cancel"), ButtonKind::Ghost, None).clicked() {
                        close = true;
                    }
                    let label = if waiting {
                        tr!("Sending…")
                    } else {
                        tr!("Send the request")
                    };
                    if button_enabled(ui, a, label, ButtonKind::Primary, None, ready).clicked()
                        || (entered && ready)
                    {
                        send = true;
                    }
                });
                // A picture dragged over the dialog: the overlay covers it (Figma 10).
                if crate::qr_scan::dragging_picture(ui.ctx()) {
                    crate::components::drop_overlay(ui.ctx(), a, ui.min_rect().expand(12.0));
                }
                return close;
            }
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 6.0;
                field_label(ui, &p, tr!("Name in DPNS"));
                // FEAT-0039: the list's keys go before the field's.
                let field = ui.make_persistent_id("add-contact-name");
                adding.field = Some(field);
                let rows = std::mem::take(&mut adding.name_rows);
                let mut chosen = adding.names.keys(ui, field, &rows);
                let scanner = &mut adding.scanner;
                let typed = text_field(
                    ui,
                    &p,
                    "add-contact-name",
                    &mut adding.name,
                    tr!("@name"),
                    FieldKind::Text,
                    |ui| {
                        crate::components::qr_button(ui, a, "add-contact", scanner);
                    },
                );
                if typed.changed() {
                    adding.qr_error = None;
                }
                let now_typed = adding.name.clone();
                let mut draw = |c| asked.push(c);
                if let Some(row) = adding
                    .names
                    .show(ui, a, field, &now_typed, &rows, &mut draw)
                {
                    chosen = Some(row);
                }
                if let Some(row) = chosen {
                    // A contact already: its card, not a new request (AC-A7).
                    if row.tag == crate::components::name_suggest::Tag::Contact {
                        open_card = Some(row.identity_id.clone());
                    }
                    adding.names.choose(&mut adding.name, &row);
                    adding.qr_error = None;
                }
                adding.name_rows = rows;
                if let Some(why) = adding.qr_error {
                    crate::components::qr_note(ui, a, &crate::components::QrNote::Error(why));
                }
            });
            let mut ready = false;
            match (&adding.resolution, &found) {
                (_, Some(found)) => {
                    let is_self = wallet
                        .identity
                        .as_ref()
                        .is_some_and(|i| i.id == found.identity_id);
                    found_box(ui, a, found, asked);
                    match (is_self, found.contact) {
                        (true, _) => notice(ui, a, "info", p.muted, tr!("This is you.")),
                        (false, Some(ContactState::Established)) => notice(
                            ui,
                            a,
                            "confirmed",
                            p.accent,
                            tr!("Already in your contacts."),
                        ),
                        (false, Some(ContactState::Outgoing)) => notice(
                            ui,
                            a,
                            "pending",
                            p.muted,
                            tr!("Your request has been sent — waiting for the answer."),
                        ),
                        (false, Some(ContactState::Incoming)) => notice(
                            ui,
                            a,
                            "info",
                            p.muted,
                            tr!(
                                "This person already sent you a request: accept it in the “Requests” list."
                            ),
                        ),
                        (false, None) => ready = true,
                    }
                }
                (Some(Err(e)), None) if adding.asked == typed => {
                    let (why, typo) = name_problem(e);
                    ui.label(txt(
                        &why,
                        12.0,
                        Weight::Regular,
                        if typo { p.danger } else { p.muted },
                    ));
                }
                // One or two letters are not asked about: say why "Send" stays off, as the Send
                // screen does for `@ab` (BUG-39 №4).
                _ if (1..3).contains(&typed.trim_start_matches('@').len()) => {
                    ui.label(txt(
                        tr!("This is not a Dash name: 3–63 letters, digits and hyphens"),
                        12.0,
                        Weight::Regular,
                        p.danger,
                    ));
                }
                _ if typed.trim_start_matches('@').len() >= 3 => {
                    ui.ctx()
                        .request_repaint_after(std::time::Duration::from_secs(1));
                    ui.label(txt(
                        text::name_waiting(adding.asked_at),
                        12.0,
                        Weight::Regular,
                        p.muted,
                    ));
                }
                _ => {}
            }
            let who = found
                .as_ref()
                .and_then(|f| f.display.clone())
                .unwrap_or_else(|| tr!("recipient").into());
            notice(
                ui,
                a,
                "info",
                p.muted,
                &format!(
                    tr!(
                        "You can pay once {who} answers. The request carries a key for paying you, encrypted for the recipient; evolite notices the answer by itself while syncing."
                    ),
                    who = who
                ),
            );
            reserve_notice(ui, &p, wallet);
            // Whether the name found can be asked, for the footer's button.
            found_ready = ready;
            false
        },
    );
    if let Some(id) = open_card {
        state.adding = None;
        state.flow.password.forget();
        state.profile = Some(id);
    } else if send {
        if let Some(command) = state
            .flow
            .command(Spend::AddContact { name: typed }, ask, ())
        {
            cx.send(command);
            state.result = None;
        }
    } else if close && !waiting {
        state.adding = None;
        state.flow.password.forget();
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
    let closed = dialog_with_footer(ui, a, "my-qr", "scan", &title, 440.0, |ui, a, part| {
        let p = a.p;
        if part == Part::Footer {
            // The footer (BUG-122): always in the window.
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
            crate::components::para(
                tr!("Show this code: DashPay or evolite opens a payment to you. It holds your name and your current receiving address."),
                13.0,
                Weight::Regular,
                p.muted,
            ),
        );
        if wallet.core_address.is_empty() {
            super::receive::qr_waiting(ui, &p);
        } else {
            super::receive::qr_card(ui, &p, &link);
        }
        // The link whole, in Mono; in Arabic it keeps its own direction (`own`).
        ui.add(
            crate::components::para(&crate::i18n::own(&link), 12.0, Weight::Regular, p.text)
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

/// "Accept the request": what the answer makes public, before it goes (PRIV-1), and the password
/// when the wallet asks for it for every payment: the answer costs credits (BUG-42). The request
/// row has no room for either.
fn accept_dialog(
    ui: &mut Ui,
    a: &mut Assets,
    wallet: &Wallet,
    state: &mut ContactsState,
    asked: &mut Vec<Command>,
) {
    let Some(id) = state.accepting.clone() else {
        return;
    };
    let Some(contact) = wallet.contacts.iter().find(|c| c.identity_id == id) else {
        state.accepting = None;
        return;
    };
    let p = a.p;
    let who = shown_name(contact);
    let waiting = state.flow.waiting() || state.hiding;
    let ask = state.ask;
    let mut accept = false;
    let closed = crate::components::dialog_with_summary(
        ui,
        a,
        "accept-contact",
        "contacts",
        tr!("Accept the request"),
        440.0,
        |ui, a, part| {
            // BUG-249: what is agreed to, pinned over the password: the answer's fee.
            if part == Part::Summary {
                kv_row(
                    ui,
                    &p,
                    tr!("A write to Platform"),
                    &format!("≈ {}", crate::format::amount(wallet.fees.contact_request)),
                    mono(13.0, Weight::Medium),
                );
                // FEAT-0057 П3: what the credits are now and after this answer.
                crate::components::credits_after(
                    ui,
                    a,
                    &crate::components::payer_name(wallet),
                    state.flow.credits(crate::components::Credits::of(wallet)),
                    crate::components::Charge::About(wallet.fees.contact_request),
                );
                // FEAT-0004 FR-7: the large-spend tick with what it agrees to.
                state.flow.password.summary_tick(ui, &p);
                return false;
            }
            if part == Part::Footer {
                // The footer (BUG-122): always in the window.
                if let Some(Err(e)) = &state.result
                    && !state.flow.password.is_wrong()
                {
                    crate::components::error_notice(
                        ui,
                        a,
                        &contact_error(e),
                        crate::text::error_details(e).as_deref(),
                    );
                }
                let entered = state
                    .flow
                    .password
                    .field(ui, &p, "accept-contact-password", ask);
                public_line(
                    ui,
                    a,
                    tr!(
                        "Your answer makes you contacts: everyone can see it, and it can't be deleted. The addresses for payments between you are hidden."
                    ),
                );
                let short = answer_short(known_credits(wallet), wallet.fees.contact_request);
                if short {
                    crate::components::error_notice(
                        ui,
                        a,
                        &contact_error(&CoreError::NotEnough),
                        None,
                    );
                }
                let ready = !waiting && !short && state.flow.password.ready(ask);
                let mut close = false;
                button_row(ui, |ui| {
                    if button(ui, a, tr!("Cancel"), ButtonKind::Ghost, None).clicked() {
                        close = true;
                    }
                    let label = if waiting {
                        tr!("Sending…")
                    } else {
                        tr!("Accept")
                    };
                    if button_enabled(ui, a, label, ButtonKind::Primary, None, ready).clicked()
                        || (entered && ready)
                    {
                        accept = true;
                    }
                });
                return close;
            }
            ui.spacing_mut().item_spacing.y = 14.0;
            ui.add(crate::components::para(
                &format!(
                    tr!("{who} becomes a contact: you can pay each other. The answer costs ≈ {fee} of the identity's credits."),
                    who = crate::i18n::own(&who),
                    fee = crate::format::amount(wallet.fees.contact_request)
                ),
                14.0,
                Weight::Regular,
                p.text,
            ));
            reserve_notice(ui, &p, wallet);
            false
        },
    );
    if accept {
        if let Some(command) = state
            .flow
            .command(Spend::AcceptContact { identity_id: id }, ask, ())
        {
            asked.push(command);
            state.result = None;
        }
    } else if closed && !waiting {
        state.accepting = None;
        state.flow.password.forget();
    }
}

/// The last line before a dialog's buttons when it sends a contact request or an answer: what
/// becomes public for good and what stays hidden (PRIV-1). Always there, not only on an error.
fn public_line(ui: &mut Ui, a: &mut Assets, text: &str) {
    let p = a.p;
    ui.horizontal_top(|ui| {
        ui.spacing_mut().item_spacing.x = 6.0;
        ui.add(a.icons.icon("info", p.muted, &p, 16.0));
        ui.add(crate::components::para(text, 12.0, Weight::Regular, p.muted).line_height(17.0));
    });
}

/// What "Hide" does: a request is public and stays so; hiding is local (PRIV-1).
const HIDE_HINT: &str =
    tr!("Hides the request on this computer only. On the network it stays, visible to everyone.");

/// "Hide" says what it does on hover and on keyboard focus, and the same words to a screen
/// reader as its description.
fn hide_hint(ui: &Ui, resp: egui::Response) -> egui::Response {
    let words = crate::i18n::t(HIDE_HINT).into_owned();
    let spoken = crate::i18n::spoken(HIDE_HINT);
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
fn privacy_dialog(ui: &mut Ui, a: &mut Assets, state: &mut ContactsState) {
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
    let closed = dialog_with_footer(
        ui,
        a,
        "contacts-privacy",
        "info",
        tr!("Contact privacy"),
        520.0,
        |ui, a, part| {
            let p = a.p;
            if part == Part::Footer {
                // The footer (BUG-122): always in the window.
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
                for point in POINTS {
                    ui.horizontal_top(|ui| {
                        ui.spacing_mut().item_spacing.x = 8.0;
                        ui.label(txt("•", 14.0, Weight::Regular, p.muted));
                        ui.add(
                            crate::components::para(point, 14.0, Weight::Regular, p.text)
                                .line_height(20.0),
                        );
                    });
                }
            });
            false
        },
    );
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
                ui.label(txt(&display, 14.0, Weight::SemiBold, p.text));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let note = if found.profile.is_some() {
                        tr!("profile")
                    } else {
                        tr!("no profile")
                    };
                    ui.label(txt(note, 12.0, Weight::Regular, p.muted));
                });
            });
            if let Some(about) = &profile.about {
                ui.add(
                    crate::components::para(&format!("«{about}»"), 12.0, Weight::Regular, p.muted)
                        .line_height(17.0),
                );
            }
            ui.add(
                crate::components::para(
                    &format!(
                        tr!("identity {} · @{} verified by a Platform proof"),
                        crate::text::whole(&found.identity_id),
                        found.name
                    ),
                    12.0,
                    Weight::Regular,
                    p.muted,
                )
                .line_height(17.0),
            );
        });
}

/// What a dialog says when the identity has less than the network wants before it writes (BUG-107):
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
/// (BUG-116).
fn known_credits(wallet: &Wallet) -> Option<Duffs> {
    (wallet.balances.credits_read && wallet.balances.credits_checked)
        .then_some(wallet.balances.credits)
}

/// The identity's credits, read and checked, do not cover the answer as estimated (BUG-197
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
    ui.add(crate::components::para(
        warning,
        13.0,
        Weight::Regular,
        p.muted,
    ));
}

/// [`reserve_line`] in a dialog, if the identity has too little.
fn reserve_notice(ui: &mut Ui, p: &crate::theme::Palette, wallet: &Wallet) {
    if let Some(warning) = reserve_warning(wallet) {
        reserve_line(ui, p, &warning);
    }
}

/// Why a contact action did not happen, in words.
pub fn contact_error(e: &CoreError) -> String {
    match e {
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
        // FEAT-0020-resend: «Send the request again»'s flow too.
        if let Some(window) = &mut self.resend {
            flows.push(&mut window.flow);
        }
        flows
    }

    fn forget(&mut self, why: crate::screen_state::Why) {
        match why {
            crate::screen_state::Why::WalletSwitch => *self = Self::default(),
            _ => self.on_lock(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use evolite_api::{Chain, Proof};

    /// BUG-107: below what the network wants the dialog says so, at it or above nothing is added.
    #[test]
    fn the_dialog_warns_only_below_the_balance_the_network_wants() {
        assert!(balance_warning(Some(126_042), 230_000).is_some());
        assert!(balance_warning(Some(230_000), 230_000).is_none());
        assert!(
            balance_warning(None, 230_000).is_none(),
            "a balance not read yet says nothing"
        );
    }

    /// BUG-197 AC-T3: 80 000 of credits against an answer estimated at 92 648 — refused before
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

    /// BUG-110.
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

    /// BUG-110 r1 P3: a new refusal starts from the balance it came at, not the first one's.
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

    /// PRIV-1 r1 P3: a lock closes «Contact privacy» with the other dialogs, and its link does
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
        // BUG-15 (reopened): the core's reason has its own colon ("…: PNG, JPEG, …"), and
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

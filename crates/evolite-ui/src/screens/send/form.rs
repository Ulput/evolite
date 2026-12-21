//! The form of Send and its summary, drawn from what one frame knows ([`FormView`]).

use super::*;
use crate::components::{
    confirmed_notice, error_notice, info_notice, muted_txt, pending_notice, primary_if,
    semibold_txt,
};
use crate::format::{Precision, amount_as};

mod view;
use view::{
    AddressPreview, AmountTerms, FeeTerms, MixedTerms, RecipientTerms, address_preview,
    amount_terms, coins_refusal, fee_terms, follow_form, mixed_terms, pick_source,
    platform_address_refusal, recipient_view, source_refusal, unsignable_refusal,
};

/// What one frame of the form knows, worked out once before anything is drawn.
pub(super) struct FormView<'a> {
    /// «+ Recipient» is offered; the rows' totals when there are rows.
    pub(super) many_allowed: bool,
    pub(super) many: Option<super::many::ManyView>,
    pub(super) all: &'a [SourceView],
    pub(super) source: &'a SourceView,
    pub(super) core_as_of: Option<evolite_api::CoreAsOf>,
    pub(super) core_as_of_line: Option<String>,
    pub(super) ask_password: bool,
    /// A refusal has just come: its line under the buttons is brought into view, once.
    pub(super) reveal: bool,
    pub(super) address_problem: Option<String>,
    pub(super) amount: Option<Duffs>,
    pub(super) left: Option<Duffs>,
    pub(super) synced: bool,
    /// Why the selected source cannot pay yet while the wallet itself is synced: its own
    /// balance is still being checked.
    pub(super) source_wait: String,
    pub(super) problem: Option<AmountProblem>,
    pub(super) unavailable: Option<String>,
    /// From the pool to an @name, which it cannot pay: said once, under the recipient.
    pub(super) pool_to_name: bool,
    /// From Core to the wallet's own Platform address (stage 2, frame 14): a funding of
    /// the address, its plate and «Check and top up», not a payment.
    pub(super) fund_own: bool,
    pub(super) resolved_name: Option<ResolvedName>,
    pub(super) to_self: bool,
    pub(super) target_known: bool,
    pub(super) name_problem: Option<(String, bool)>,
    pub(super) checking: bool,
    pub(super) contact_fee: Duffs,
    public_requests: bool,
    contact_owner: Option<String>,
    contact_waiting: bool,
    contact_issue: Option<evolite_api::PrivateContactError>,
    /// The warning before "Add to contacts": what the network wants on the identity.
    pub(super) contact_reserve: Option<String>,
    pub(super) not_contact: bool,
    pub(super) recipient_label: String,
    pub(super) book: Vec<SavedAddress>,
    pub(super) address_ok: bool,
    /// The «Fee» row — the wallet's choice and whether the payee is a contact.
    pub(super) fee_row: Option<(evolite_api::fee_choice::FeeChoice, bool)>,
    pub(super) own: bool,
    pub(super) summary_to: String,
    pub(super) summary_note: Option<String>,
    pub(super) sent_to: String,
    /// The «Platform address» card (AC-D15): a source, or, empty, a button that
    /// fills the address from elsewhere; not known yet, neither.
    pub(super) address_card: AddressCard,
    /// The wallet's own Platform address, and the source that fills it while it is empty: the
    /// credits, or the pool without an identity (frame 14a).
    pub(super) own_platform_address: String,
    pub(super) fills_address: Source,
    /// From the Platform address to an @name that is not one of the wallet's identities (R-1а):
    /// said once under the recipient, nothing to pay, the reason under the buttons.
    pub(super) address_foreign_name: bool,
    /// The wallet's fees, for the plan of a payment from chosen coins.
    pub(super) fees: evolite_api::Fees,
    /// A payment from chosen coins: what it takes, or how much is short.
    pub(super) coin_plan: Option<Result<evolite_api::coin_plan::CoinPlan, Duffs>>,
    pub(super) coins_chosen: usize,
    /// What the choice does with the wallet's protected coins, when it has any.
    pub(super) collateral_hint: Option<(String, bool)>,
    /// «Fiat rate» on and a price from the core; fresh or not.
    pub(super) rate: Option<super::currency::Rate>,
    /// From «Mixed»: the core's plan for this amount and recipient, once it gave it.
    pub(super) mixed_quote: Option<Result<evolite_api::MixedQuote, CoreError>>,
    /// The core refuses its excess (AC-A12): the excess and the amount that burns nothing.
    pub(super) mixed_refused: Option<(Duffs, Duffs)>,
    /// «Mixed» has no fully mixed coin yet: its card is dimmed with this (S2).
    pub(super) mixed_hint: Option<String>,
    /// «Mixed» to a name or to Platform: its refusal is about the recipient, said under «To» (S2).
    pub(super) mixed_to_recipient: bool,
    /// AC-142-2: `unavailable` is the amount past what can be spent: the button's reason,
    /// in `danger` like «Not enough for the amount and the fee» (the designer).
    pub(super) unsignable_short: bool,
}

/// What the «Platform address» card of «From» is (the customer's change of
/// 2026-11-07).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum AddressCard {
    /// It can pay: a source like the others.
    Source,
    /// Too little to spend: dimmed; a click fills it (frame 06, 14a).
    Empty,
    /// Its balance not checked yet: dimmed, a click does nothing (frame 10).
    NotKnown,
}

impl AddressCard {
    pub(super) fn of(w: &Wallet) -> Self {
        use evolite_api::address_plan::{AddressMove, MIN_INPUT};
        if !w.balances.platform_address_read {
            AddressCard::NotKnown
        } else if w
            .platform_inputs
            .iter()
            .all(|credits| *credits < MIN_INPUT + AddressMove::Transfer.fee(1))
        {
            AddressCard::Empty
        } else {
            AddressCard::Source
        }
    }

    /// The tooltip, on hover and on the keyboard's focus.
    fn hint(self) -> Option<&'static str> {
        match self {
            AddressCard::Source => None,
            AddressCard::Empty => Some(tr!(
                "There is no money on the Platform address to spend yet. Click the card to top up the address."
            )),
            AddressCard::NotKnown => Some(tr!(
                "The Platform address balance is not checked yet. You can spend from it after the check, usually a few seconds after the sync."
            )),
        }
    }
}

/// What the form asks of the core and the app once it is drawn.
#[derive(Default)]
pub(super) struct Asked {
    pub(super) commands: Vec<Command>,
    pub(super) open_contacts: bool,
    pub(super) add_contact: Option<String>,
    /// «Check and top up» (stage 2, frame 14): the funding's review for this amount.
    pub(super) fund: Option<Duffs>,
    /// «Cancel»: back to where Send was entered from; the form is cleared.
    pub(super) back: bool,
    /// Another fee chosen in its row.
    pub(super) fee: Option<evolite_api::fee_choice::FeeChoice>,
}

/// A snapshot can confirm the write before DPNS is asked again. Keep the
/// projection local to this wallet and frame, without changing the name cache.
fn resolved_contact(to: &Recipient<'_>, wallet: &Wallet) -> Option<ResolvedName> {
    let Recipient::Name(found) = to else {
        return None;
    };
    let mut name = (**found).clone();
    if let Some(row) = wallet
        .contacts
        .iter()
        .find(|c| c.identity_id == name.identity_id)
    {
        name.contact = Some(row.state);
    }
    Some(name)
}

impl<'a> FormView<'a> {
    pub(super) fn check_contact_request(
        &mut self,
        ui: &Ui,
        contacts: &mut super::super::contacts::ContactsState,
    ) {
        if self.public_requests
            && let Some(name) = &self.resolved_name
            && name.contact.is_none()
            && let Some(owner) = self.contact_owner.as_deref()
        {
            (self.contact_waiting, self.contact_issue) =
                contacts.public_request_status(ui, owner, &name.identity_id);
        }
    }

    pub(super) fn of(
        cx: &mut Ctx,
        form: &mut SendForm,
        all: &'a [SourceView],
        typed: String,
        ask_password: bool,
        reveal: bool,
    ) -> Self {
        // Core not checked in this sync: its last checked balance and when, or «not known yet»
        // a payment waits for the sync all the same.
        let core_as_of = cx.wallet().balances.core_as_of;
        let core_as_of_line = crate::text::core_as_of(core_as_of, cx.now);
        pick_source(form, all);
        let source = &all[form.source];
        let FeeTerms {
            fees,
            fee_row,
            fee_problem,
        } = fee_terms(cx, form, source, &typed);
        let rate = follow_form(cx, form, source, &fees);
        let AddressPreview {
            platform_typed,
            typed_address,
            address_problem,
        } = address_preview(cx, form, source, &typed);
        let source_wait = match source.source {
            Source::Pool => view::pool_wait_line(cx),
            Source::Core | Source::Mixed | Source::Credits => {
                tr!("The balance is not checked yet — you can send after the check.").to_owned()
            }
            Source::PlatformAddress => tr!(
                "The Platform address balance is not checked yet. You can spend from it after the check, usually a few seconds after the sync."
            )
            .to_owned(),
        };
        let amount = crate::format::parse_amount(&form.amount).filter(|d| *d > 0);
        let MixedTerms {
            mixed_quote,
            mixed_refused,
            mixed_hint,
            mixed_to_recipient,
        } = mixed_terms(cx, form, source, &typed, amount, platform_typed);
        let AmountTerms {
            left,
            synced,
            problem,
        } = amount_terms(
            cx,
            form,
            source,
            amount,
            mixed_quote.as_ref(),
            rate.as_ref(),
        );
        let (fund_own, unavailable) = source_refusal(
            cx,
            source,
            &typed,
            platform_typed,
            amount,
            mixed_quote.as_ref(),
        );
        // Chosen coins that cannot make it: how much is short, or that the choice is stale.
        let coin_plan = (!form.coins.chosen.is_empty()).then(|| {
            super::coins::plan(
                &form.coins.chosen_coins(),
                amount.unwrap_or(0),
                form.max,
                &fees,
            )
        });
        let unavailable = unavailable.or_else(|| coins_refusal(form, &coin_plan, amount));
        let pool_to_name = source.source == Source::Pool
            && pool_route(&typed, cx.network()) == Some(PoolRoute::Name);
        let to = recipient(form);
        let resolved_name = resolved_contact(&to, cx.wallet());
        let unavailable = unavailable.or_else(|| {
            platform_address_refusal(cx, source, &typed, resolved_name.as_ref(), amount)
        });
        // AC-142-2: within the balance, but not within what can be signed for now.
        let mut unsignable_short = false;
        let unavailable = unavailable.or_else(|| {
            let refusal = unsignable_refusal(&fees, source, amount);
            unsignable_short = refusal.is_some();
            refusal
        });
        let takes_collateral = coin_plan
            .as_ref()
            .is_some_and(|plan| plan.as_ref().is_ok_and(|plan| plan.takes_collateral));
        let collateral_hint = (source.source == Source::Core && !fund_own)
            .then(|| super::coins::form_hint(form, &fees, takes_collateral))
            .flatten();
        let terms = RecipientTerms {
            all,
            source,
            to: &to,
            typed: &typed,
            resolved_name: resolved_name.as_ref(),
            no_address_problem: address_problem.is_none(),
            typed_address,
        };
        let r = recipient_view(cx, form, terms);
        FormView {
            many_allowed: false,
            many: None,
            mixed_quote,
            mixed_refused,
            mixed_hint,
            mixed_to_recipient,
            unsignable_short,
            rate,
            fees,
            coin_plan,
            coins_chosen: form.coins.chosen.len(),
            collateral_hint,
            address_card: AddressCard::of(cx.wallet()),
            own_platform_address: cx.wallet().platform_address.clone(),
            fills_address: if cx.wallet().identity.is_some() {
                Source::Credits
            } else {
                Source::Pool
            },
            address_foreign_name: r.address_foreign_name,
            all,
            source,
            core_as_of,
            core_as_of_line,
            ask_password,
            reveal,
            address_problem,
            amount,
            left,
            synced,
            source_wait,
            problem,
            unavailable: unavailable.or(fee_problem.map(str::to_owned)),
            pool_to_name,
            fund_own,
            resolved_name,
            to_self: r.to_self,
            target_known: r.target_known,
            name_problem: r.name_problem,
            checking: r.checking,
            contact_fee: r.contact_fee,
            contact_owner: cx.wallet().identity.as_ref().map(|id| id.id.clone()),
            contact_waiting: false,
            contact_issue: None,
            public_requests: cx.snap.private_contacts.channel
                == evolite_api::ContactsChannel::Public,
            contact_reserve: r.contact_reserve,
            not_contact: r.not_contact,
            recipient_label: r.recipient_label,
            book: r.book,
            address_ok: r.address_ok,
            fee_row,
            own: r.own,
            summary_to: r.summary_to,
            summary_note: r.summary_note,
            sent_to: r.sent_to,
        }
    }
}
/// The form's card: where from, to whom, how much, and the answer to the last payment.
pub(super) fn form_card(
    ui: &mut Ui,
    a: &mut Assets,
    form: &mut SendForm,
    v: &FormView,
    form_w: f32,
    asked: &mut Asked,
) {
    let p = a.p;
    card(&p, Margin::same(24)).show(ui, |ui| {
        ui.set_width(form_w - 50.0);
        ui.spacing_mut().item_spacing.y = 18.0;
        // «From» and, on its right, the app's one «Hide amounts»: the balances
        // of the sources and «Left» hide, the amount typed and the fee do not.
        ui.horizontal(|ui| {
            field_label(ui, &p, tr!("From"));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                crate::components::amount_toggle(ui, a, false);
            });
        });
        source_cards(ui, a, form, v);
        super::coins::coins_row(ui, a, form, v, asked);
        if let Some((choice, to_contact)) = v.fee_row {
            // (А-1): with several recipients the rate holds for contacts too.
            let to_contact = to_contact && v.many.is_none();
            super::fee::fee_row(ui, a, form, choice, to_contact, asked);
        }
        if let Some(mv) = &v.many {
            super::many::rows_card(ui, a, form, mv);
            super::many::privacy_line(ui, &p, form);
            note_field(ui, a, form);
            super::many::totals(ui, &p, mv);
            super::many::send_row(ui, a, form, mv, v.synced && v.source.read, asked);
            payment_answer(ui, a, form, v);
            return;
        }
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 6.0;
            field_label(ui, &p, tr!("To"));
            // The list's keys go before the field's.
            let to_field = ui.make_persistent_id("send-recipient");
            form.to_field = Some(to_field);
            let rows = std::mem::take(&mut form.name_rows);
            let mut chosen = form.names.keys(ui, to_field, &rows);
            let scanner = &mut form.scanner;
            if text_field(
                ui,
                &p,
                "send-recipient",
                &mut form.recipient,
                tr!("@name or Dash address"),
                FieldKind::Text,
                |ui| {
                    crate::components::qr_button(ui, a, "send-recipient", scanner);
                },
            )
            .changed()
            {
                form.result = None;
                // A `dash:` link pasted as text is taken as a QR's (FR-6).
                let typed = form.recipient.clone();
                form.take_link(&typed);
            }
            // The line is about the «To» it was said of typing, a contact chosen or the
            // payment gone take it away.
            if form.recipient != form.qr_about {
                form.qr = None;
            }
            let typed = form.recipient.clone();
            let mut draw = |c| asked.commands.push(c);
            if let Some(row) = form.names.show(ui, a, to_field, &typed, &rows, &mut draw) {
                chosen = Some(row);
            }
            if let Some(row) = chosen {
                form.names.choose(&mut form.recipient, &row);
                form.result = None;
            }
            form.name_rows = rows;
            if let Some(note) = &form.qr {
                crate::components::qr_note(ui, a, note);
            }
        });
        recipient_state(ui, a, form, v, asked);
        if v.source.source == Source::Core
            && !v.fund_own
            && evolite_api::address::is_platform(&v.recipient_label, crate::context::network())
        {
            platform_from_core(ui, a, form, v);
        }
        if let (true, Some(name)) = (v.not_contact, &v.resolved_name) {
            contact_first(ui, a, form, v, name, asked);
            return;
        }
        amount_row(ui, a, form, v);
        // UC-1: another recipient in the same payment.
        if v.many_allowed && button(ui, a, tr!("+ Recipient"), ButtonKind::Ghost, None).clicked() {
            form.add_recipient();
        }
        // A funding of the own address carries no note, and its plate says how it is confirmed
        // (frame 14).
        if !v.fund_own {
            note_field(ui, a, form);
        }
        // A funding of the own address says its fees in its own line (frame 14).
        if !v.fund_own {
            kv_row(
                ui,
                &p,
                fee_label(v),
                &fee_value(v),
                mono(13.0, Weight::Regular),
            );
        }
        if !v.fund_own {
            route_notice(ui, a, v);
        }
        send_row(ui, a, form, v, asked);
        payment_answer(ui, a, form, v);
    });
}

/// The sources to pay from, as cards in one row.
fn source_cards(ui: &mut Ui, a: &mut Assets, form: &mut SendForm, v: &FormView) {
    let p = a.p;
    let all = v.all;
    let core_as_of = v.core_as_of;
    let core_as_of_line = &v.core_as_of_line;
    ui.vertical(|ui| {
        ui.spacing_mut().item_spacing.y = 6.0;
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(8.0, 8.0);
            // Equal columns in one row (the designer's summary №25), a long Core balance
            // too; every card whole inside the panel, its words with the padding
            // as many columns as hold the widest words, without icons if need be.
            let details: Vec<String> = all
                .iter()
                .map(|s| source_line(s, core_as_of, core_as_of_line.as_deref()))
                .collect();
            let widths: Vec<CardWidths> = all
                .iter()
                .zip(&details)
                .map(|(s, d)| CardWidths {
                    words: option_card_width(ui, s.title, d, false),
                    with_icon: option_card_width(ui, s.title, d, true),
                })
                .collect();
            let columns = from_layout(ui.available_width(), &widths);
            for (i, ((s, detail), column)) in all.iter().zip(&details).zip(columns).enumerate() {
                let selected = i == form.source;
                // An address with nothing to spend is no source; dimmed, it fills
                // the address from the credits (or the pool) instead (frames 06, 14a, 10).
                // «Mixed» with no fully mixed coin yet, the same way (S2).
                let hint = match s.source {
                    Source::PlatformAddress => v.address_card.hint().map(str::to_owned),
                    Source::Mixed => v.mixed_hint.clone(),
                    _ => None,
                };
                if let Some(hint) = hint.as_deref() {
                    let resp = ui
                        .scope(|ui| {
                            ui.multiply_opacity(0.45);
                            option_card_in(ui, a, s.icon, s.title, detail, selected, column)
                        })
                        .inner;
                    let words = crate::i18n::t(hint).into_owned();
                    if resp.has_focus() {
                        resp.show_tooltip_text(words.clone());
                    }
                    let resp = resp.on_hover_text(words);
                    if resp.clicked()
                        && s.source == Source::PlatformAddress
                        && v.address_card == AddressCard::Empty
                    {
                        form.pick(v.fills_address);
                        form.recipient = v.own_platform_address.clone();
                    }
                    continue;
                }
                // The last known amount, not read in this run, is dimmed.
                let card = if source_dim(s) {
                    option_card_dim_in
                } else {
                    option_card_in
                };
                if card(ui, a, s.icon, s.title, detail, selected, column).clicked() {
                    form.source = i;
                    form.result = None;
                }
            }
        });
        if let Some(caption) = sources_caption(core_as_of, core_as_of_line.as_deref(), all) {
            ui.add(crate::components::muted_para(&p, &caption, 12.0));
        }
        // «Mixed»: why it gives no change and pays only Core, where the source is chosen (the
        // designer, S1): a plain line, not a banner at the bottom of the form.
        if let Some(s) = all.get(form.source).filter(|s| s.source == Source::Mixed) {
            ui.add(crate::components::muted_para(&p, s.note, 12.0).line_height(18.0));
        }
    });
}

/// What the form knows about whom it pays: the name found, or why not; the address book.
fn recipient_state(
    ui: &mut Ui,
    a: &mut Assets,
    form: &mut SendForm,
    v: &FormView,
    asked: &mut Asked,
) {
    recipient_lines(ui, a, form, v, asked);
    // The other network's Platform address: said under the field, before the core refuses it.
    if let Some(why) = wrong_network_line(&form.recipient, crate::context::network()) {
        let p = a.p;
        ui.add(crate::components::danger_para(&p, &why, 12.0));
    }
    // From «Mixed» to a name or to Platform: the reason is about the recipient (S2).
    if v.mixed_to_recipient
        && let Some(why) = v.unavailable.as_deref()
    {
        let p = a.p;
        ui.add(crate::components::danger_para(&p, why, 12.0));
    }
    // Said once, right under the recipient, not under the amount.
    if v.pool_to_name
        && let Some(why) = v.unavailable.as_deref()
    {
        crate::components::attention_notice(ui, a, why);
    }
}

/// The line under the recipient for the other network's Platform address (the
/// architect's Should): it would not reach anyone here. The networks' names are the same in every
/// language.
pub(super) fn wrong_network_line(typed: &str, here: evolite_api::Network) -> Option<String> {
    let name = |network| match network {
        evolite_api::Network::Testnet => "Testnet",
        evolite_api::Network::Mainnet => "Mainnet",
    };
    match evolite_api::address::kind(typed, here) {
        evolite_api::address::AddressKind::WrongNetwork { found } => Some(format!(
            tr!("This is a {found} address — it doesn't work on {here}."),
            found = name(found),
            here = name(here)
        )),
        _ => None,
    }
}

/// The recipient's card, or why there is none yet, and the address book.
fn recipient_lines(
    ui: &mut Ui,
    a: &mut Assets,
    form: &mut SendForm,
    v: &FormView,
    asked: &mut Asked,
) {
    let p = a.p;
    let all = v.all;
    let (to_self, checking, own, address_ok) = (v.to_self, v.checking, v.own, v.address_ok);
    let (resolved_name, name_problem) = (&v.resolved_name, &v.name_problem);
    let (address_problem, book) = (&v.address_problem, &v.book);
    if let Some(name) = &resolved_name {
        // `resolved` says a name is no recipient when given the Platform address (R-1а); the
        // wallet's own identity there is topped up, as from the credits.
        let from = match all[form.source].source {
            Source::PlatformAddress if !v.address_foreign_name => Source::Credits,
            other => other,
        };
        resolved(ui, a, name, from, &mut asked.commands);
        if v.address_foreign_name {
            crate::components::attention_notice(
                ui,
                a,
                tr!(
                    "From the Platform address you can only top up your own identity. To pay this person, enter their Platform address."
                ),
            );
        }
        if to_self {
            crate::components::attention_line(
                ui,
                a,
                tr!("This is your identity: the credits would stay yours, only the fee would go."),
            );
        }
        // R-1: a contact that cannot be paid by DashPay now, under its name.
        if let Some(why) = &address_problem {
            ui.add(crate::components::danger_para(&p, why, 12.0));
        }
    } else if checking {
        ui.ctx()
            .request_repaint_after(std::time::Duration::from_secs(1));
        // In the card's place, so the card does not push the amount down.
        super::recipient::checking(ui, a, crate::text::name_waiting(form.asked_at));
    } else if let Some((why, typo)) = &name_problem {
        let color = if *typo { p.danger } else { p.muted };
        ui.label(txt(why, 12.0, Weight::Regular, color));
    } else if let Some(why) = &address_problem {
        ui.add(crate::components::danger_para(&p, why, 12.0));
    }
    if all[form.source].source == Source::Core {
        if own && address_ok {
            ui.add(crate::components::muted_para(
                &p,
                tr!("This is an address of this wallet: the money stays yours, only the fee goes."),
                12.0,
            ));
        }
        address_book(ui, a, form, book, address_ok && !own, &mut asked.commands);
    }
}

/// Core pays a name only as a contact: the explanation and the request, instead of an amount.
fn contact_first(
    ui: &mut Ui,
    a: &mut Assets,
    form: &mut SendForm,
    v: &FormView,
    name: &ResolvedName,
    asked: &mut Asked,
) {
    let p = a.p;
    if name.contact.is_none() && !v.public_requests {
        form.reviewed_contact = None;
        form.contact_flow.password.forget();
        if button(ui, a, tr!("Add a contact"), ButtonKind::Primary, None).clicked() {
            asked.add_contact = Some(format!("@{}", name.name));
        }
        if button(ui, a, tr!("Cancel"), ButtonKind::Ghost, None).clicked() {
            form.replace(SendForm::empty());
            asked.back = true;
        }
        return;
    }
    let contact_fee = v.contact_fee;
    let who = name
        .display
        .clone()
        .unwrap_or_else(|| format!("@{}", name.name));
    let (text, action) = match name.contact {
        Some(ContactState::Outgoing) => (
            format!(
                tr!(
                    "{who} already has your contact request. When {who} answers, you can pay from here. Credits can go to @{} right away: choose “Credits”."
                ),
                name.name,
                who = who
            ),
            None,
        ),
        Some(ContactState::Incoming) => (
            format!(
                tr!("{who} sent you a contact request: accept it, and you can pay from here."),
                who = who
            ),
            Some(tr!("Open contacts").to_string()),
        ),
        _ => (
            format!(
                tr!(
                    "A payment from Core to an @name goes to addresses from the key the person sends in answer to a contact request. Send {who} a request — once they answer, you can pay from here. Credits can go to @{} right away: choose “Credits”."
                ),
                name.name,
                who = who
            ),
            Some(format!(
                tr!("Add to contacts · ≈ {}"),
                crate::format::amount(contact_fee)
            )),
        ),
    };
    notice(ui, a, "contacts", p.accent, &text);
    if name.contact.is_none()
        && let Some(warning) = &v.contact_reserve
    {
        super::super::contacts::reserve_line(ui, &p, warning);
    }
    let terms = v.contact_owner.as_deref().map(|owner| {
        evolite_api::ContactTerms::new(
            owner,
            &name.identity_id,
            evolite_api::ContactsChannel::Public,
            None,
        )
    });
    let reviewed = terms.is_some() && terms == form.reviewed_contact;
    if !reviewed && !form.contact_flow.waiting() {
        // A different resolved pair starts a new confirmation. The shared wait
        // for the original identity survives changes to this field.
        form.contact_flow.forget();
        form.contact_result = None;
        form.reviewed_contact.clone_from(&terms);
    }
    if let Some(error) = v.contact_issue {
        pending_notice(ui, a, &super::super::contacts::private_error(error));
    } else if let Some(Err(CoreError::Unclear)) = &form.contact_result {
        pending_notice(ui, a, &crate::text::error_text(&CoreError::Unclear));
    } else if let Some(Err(e)) = &form.contact_result
        && !form.contact_flow.password.is_wrong()
    {
        crate::components::error_notice(
            ui,
            a,
            &super::super::contacts::contact_error(e),
            crate::text::error_details(e).as_deref(),
        );
    }
    // The request costs credits: "password for every payment" asks here too.
    let ask = action.is_some() && name.contact != Some(ContactState::Incoming) && v.ask_password;
    let waiting = form.contact_flow.waiting() || v.contact_waiting;
    let blocked = !form.contact_flow.can_act() || v.contact_waiting || v.contact_issue.is_some();
    let entered = !blocked
        && form
            .contact_flow
            .password
            .field(ui, &p, "send-contact-password", ask);
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 10.0;
        if let Some(action) = action {
            let label = if waiting {
                tr!("Sending…").to_string()
            } else {
                action
            };
            let ready = !blocked
                && form.contact_flow.password.ready(ask)
                && (name.contact.is_some() || reviewed);
            let clicked = primary_if(ui, a, &label, ready).clicked();
            if ready && (clicked || entered) {
                if name.contact == Some(ContactState::Incoming) {
                    asked.open_contacts = true;
                } else if let Some(terms) = terms {
                    let op = Spend::AddContact {
                        name: format!("@{}", name.name),
                        terms: terms.clone(),
                    };
                    if let Some(command) = form.contact_flow.command(op, ask, Some(terms)) {
                        asked.commands.push(command);
                        form.contact_result = None;
                    }
                }
            }
        }
        if button(ui, a, tr!("Cancel"), ButtonKind::Ghost, None).clicked() {
            form.replace(SendForm::empty());
            asked.back = true;
        }
    });
}

/// The amount, and what is wrong with it.
fn amount_row(ui: &mut Ui, a: &mut Assets, form: &mut SendForm, v: &FormView) {
    let p = a.p;
    let source = v.source;
    let (unavailable, problem) = (v.unavailable.as_deref(), v.problem);
    // Stage 2 (frame 14): what a payment to the wallet's own Platform address is.
    if v.fund_own {
        crate::components::notice_parts(
            ui,
            a,
            "platform-address",
            p.accent,
            &[(
                tr!("Top-up of your Platform address from Core"),
                tr!(
                    "Asset lock: DASH are locked on Core and credited to the address · InstantSend in seconds, otherwise ChainLock up to ~2.5 min"
                ),
            )],
        );
    }
    ui.vertical(|ui| {
        ui.spacing_mut().item_spacing.y = 6.0;
        field_label(ui, &p, tr!("Amount"));
        let rate = v.rate.as_ref();
        let typing_currency = form.typing_currency(rate);
        let unit = rate.map(|r| crate::components::UnitChoice {
            currency: &r.code,
            in_currency: &mut form.in_currency,
            off: (!r.fresh).then_some(tr!("The rate is older than 5 minutes")),
        });
        // Typed in the currency, the field holds that text; the amount in DASH comes from it.
        let text = if typing_currency {
            &mut form.fiat
        } else {
            &mut form.amount
        };
        let field = crate::components::amount_field_in(ui, &p, "send-amount", text, true, unit);
        let (resp, all) = (field.response, field.all);
        if field.switched {
            form.switched_unit();
        } else if resp.changed()
            && typing_currency
            && let Some(rate) = rate
        {
            form.typed_currency(rate);
        }
        if resp.changed() && !all {
            form.max = false;
        }
        if all {
            form.max = true;
            form.follow_source(source);
            form.follow_coins_max(&v.fees);
        }
        if resp.changed() || all {
            form.result = None;
        }
        // R-1а and are said under the recipient, once. From «Mixed», an excess too large
        // to burn has its own block with the amount that burns nothing (AC-A12, S3).
        if let Some(refused) = v.mixed_refused {
            super::mixed::refusal_block(ui, a, form, refused);
        } else if let Some(why) = unavailable
            .filter(|_| !v.address_foreign_name && !v.pool_to_name && !v.mixed_to_recipient)
        {
            if v.unsignable_short {
                // It wraps at 800 and in Arabic: in reading order.
                ui.add(crate::components::danger_para(&p, why, 12.0));
            } else {
                ui.add(crate::components::muted_para(&p, why, 12.0));
            }
        } else if let Some(problem) = problem {
            ui.add(crate::components::danger_para(
                &p,
                &amount_problem_text(problem, source.fee, source.withdrawal),
                12.0,
            ));
        }
        // AC-142-1: why «Max» is less than the balance, from Core only, while nothing else
        // is said here.
        if source.source == Source::Core
            && v.fees.core_unsignable > 0
            && unavailable.is_none()
            && problem.is_none()
        {
            ui.add(crate::components::muted_para(
                &p,
                &unsignable_hint(v.fees.core_unsignable),
                12.0,
            ));
        }
        // By which rate (frames 1–3), «Fiat rate» on only (R-1).
        if let Some(line) = super::currency::field_line(form, rate, v.amount) {
            ui.add(crate::components::muted_para(&p, &line, 12.0));
        }
        // Stage 2 (frame 14): the funding's fees in one line, as its review counts them.
        if v.fund_own
            && let Some(amount) = v.amount
        {
            let spendable = v.fees.core_sendable(v.source.duffs);
            let fees = match evolite_api::address_fund::fund_plan(amount, false, spendable, &v.fees)
            {
                Ok(plan) => plan.on_top + plan.core_fee,
                Err(_) => v.fees.address_fund_on_top() + v.fees.core_payment,
            };
            crate::components::kv_row(
                ui,
                &p,
                tr!("Core fee + processing on Platform"),
                &amount_as(fees, Precision::About),
                crate::theme::mono(13.0, Weight::Medium),
            );
        }
    });
}

/// AC-142-1: a part of the Core balance no payment can sign for yet, in words. Two pieces,
/// each translated: the second, when it clears, is easy to drop (the analyst).
fn unsignable_hint(unsignable: Duffs) -> String {
    let lang = crate::i18n::current();
    let first = format!(
        tr!(
            "{amount} of the balance can't be spent yet: the wallet is still taking in these coins, usually money from a contact."
        ),
        amount = crate::format::balance(unsignable)
    );
    let when = tr!("This normally clears after the next sync.");
    // In reading order, each in the language: `para` lays the sentence out.
    format!(
        "{} {}",
        crate::i18n::t_in(lang, &first),
        crate::i18n::t_in(lang, when)
    )
}

/// How the money travels: a withdrawal arrives later than a payment.
fn route_notice(ui: &mut Ui, a: &mut Assets, v: &FormView) {
    let p = a.p;
    // «Mixed» says it under «From» (S1).
    if v.source.source == Source::Mixed {
        return;
    }
    if v.source.source == Source::PlatformAddress {
        return address_notice(ui, a, v);
    }
    // Credits or the pool to a Core address are a withdrawal: they arrive later, not in seconds;
    // from the pool, the line says what the network sees, which depends on the recipient.
    if let Some((icon, text)) = route_line(v.source, &v.recipient_label, crate::context::network())
    {
        notice(ui, a, icon, p.accent, text);
    }
}

/// The fee's label: from the Platform addresses, Platform's or a withdrawal's.
fn fee_label(v: &FormView) -> &'static str {
    use evolite_api::address_plan::{AddressMove, move_for};
    match (
        v.source.source,
        move_for(&v.recipient_label, crate::context::network()),
    ) {
        (Source::PlatformAddress, AddressMove::Withdraw) => tr!("Withdrawal fee"),
        (Source::PlatformAddress, _) => tr!("Platform fee"),
        _ => tr!("Network fee"),
    }
}

/// Use the same fee precision as the last look.
fn fee_value(v: &FormView) -> String {
    // Nothing to pay for a payment that cannot be made (R-1а).
    if v.address_foreign_name || v.pool_to_name {
        return "—".into();
    }
    let fee = crate::format::amount(v.source.fee);
    if super::confirm::estimated_fee(v.source.source) {
        format!("≈ {fee}")
    } else {
        fee
    }
}

/// Why a payment from the Platform addresses cannot be made as typed, before the
/// core is asked: too little on the addresses, a Core address not this wallet's (R-3), a name
/// not one of its identities (R-1а), a withdrawal that would not reach Core (UC-4).
pub(super) fn address_refusal(
    w: &Wallet,
    typed: &str,
    resolved: Option<&ResolvedName>,
    amount: Option<Duffs>,
    fee: Duffs,
) -> Option<String> {
    use evolite_api::address_plan::{AddressMove, MIN_INPUT, move_for};
    let kind = move_for(typed, crate::context::network());
    if w.platform_inputs
        .iter()
        .all(|credits| *credits < MIN_INPUT + kind.fee(1))
    {
        return Some(
            tr!("The Platform address holds less than the minimum to spend. Top it up.").into(),
        );
    }
    if typed.trim().is_empty() {
        return None;
    }
    // To one of the wallet's own funded addresses: what that address holds does not pay (
    // More than the others carry is «more than there is» — said here, not shown as
    // a fee (r1). Only when leaving the recipient out is what makes it too much.
    if kind == AddressMove::Transfer
        && let Some(amount) = amount.filter(|a| *a > 0)
    {
        use evolite_api::address_plan::{AddressRefusal, CREDITS_PER_DUFF, address_plan, plan_to};
        let credits = (amount as u64).saturating_mul(CREDITS_PER_DUFF);
        let (inputs, names) = (&w.platform_inputs, &w.platform_input_addresses);
        if matches!(
            plan_to(kind, credits, false, inputs, names, typed),
            Err(AddressRefusal::NotEnough { .. })
        ) && address_plan(kind, credits, false, inputs).is_ok()
        {
            return Some(tr!("More than there is in this balance").into());
        }
    }
    match kind {
        AddressMove::Withdraw if !own_address(w, typed) => Some(format!(
            "{}. {}.",
            crate::i18n::t(tr!(
                "From a Platform address to Core: only to this wallet's addresses"
            )),
            crate::i18n::t(tr!(
                "To pay this Core address, choose Core as the source. Or send to the recipient's Platform address"
            ))
        )),
        AddressMove::Withdraw if amount.is_some_and(|a| a <= fee) => Some(format!(
            tr!("The amount must be above ≈ {}"),
            crate::format::amount(fee)
        )),
        AddressMove::TopUp => resolved
            .filter(|n| !w.identities.iter().any(|i| i.id == n.identity_id))
            .map(|_| {
                tr!("From the Platform address you can only top up your own identity. To pay this person, enter their Platform address.")
                    .into()
            }),
        _ => None,
    }
}

/// From the Platform addresses: what the payment is, by the recipient (UC-1), and a withdrawal
/// that costs much of its amount (UC-4, analyst-47: above 10 %).
fn address_notice(ui: &mut Ui, a: &mut Assets, v: &FormView) {
    use evolite_api::address_plan::{AddressMove, move_for};
    let p = a.p;
    let to = v.recipient_label.trim();
    notice(ui, a, v.source.note_icon, p.accent, v.source.note);
    if to.is_empty() || v.unavailable.is_some() {
        return;
    }
    match move_for(to, crate::context::network()) {
        AddressMove::Transfer => {
            // The wallet's own address is not someone else's. bech32m may be typed
            // in capitals too, and is never valid in mixed case (QA21 P3 1).
            let whose = if to.eq_ignore_ascii_case(v.own_platform_address.trim()) {
                crate::i18n::t(tr!("this wallet's address"))
            } else {
                crate::i18n::t(tr!(
                    "Someone else's address · the money arrives at once, no queue"
                ))
            };
            notice(
                ui,
                a,
                "platform-address",
                p.accent,
                &format!(
                    "{} · {whose}",
                    crate::i18n::t(tr!("Transfer to a Platform address"))
                ),
            )
        }
        AddressMove::TopUp => notice(
            ui,
            a,
            "top-up",
            p.accent,
            &format!(
                tr!("Top up the credits of {} · your identity"),
                crate::i18n::own(to)
            ),
        ),
        AddressMove::Withdraw => {
            let fee = v.source.fee;
            match v.amount {
                Some(amount) if fee.saturating_mul(10) > amount => error_notice(
                    ui,
                    a,
                    &format!(
                        tr!(
                            "A withdrawal to Core costs ≈ {}: that is {}% of the amount. It is cheaper to move it to an identity or the private pool first."
                        ),
                        crate::format::amount(fee),
                        (fee.saturating_mul(100) / amount.max(1)).max(1)
                    ),
                    None,
                ),
                _ => notice(
                    ui,
                    a,
                    "withdraw",
                    p.accent,
                    &format!(
                        "{} · {}",
                        crate::i18n::t(tr!("Withdrawal to Core · this wallet's address")),
                        crate::i18n::t(tr!(
                            "Platform withdraws through a queue: the DASH usually reach Core within an hour"
                        ))
                    ),
                ),
            }
        }
    }
}

/// Core to a Platform address (frame 15, AC-D14): not possible directly; the way
/// there from the credits or from the wallet's own Platform address, the recipient kept.
fn platform_from_core(ui: &mut Ui, a: &mut Assets, form: &mut SendForm, v: &FormView) {
    let p = a.p;
    crate::components::notice(
        ui,
        a,
        "platform-address",
        p.accent,
        tr!("Send from credits or from your Platform address: the money arrives at once."),
    );
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 12.0;
        if button(ui, a, tr!("Send from credits ›"), ButtonKind::Ghost, None).clicked() {
            form.pick(Source::Credits);
        }
        if v.address_card == AddressCard::Source
            && v.all.iter().any(|s| s.source == Source::PlatformAddress)
            && button(
                ui,
                a,
                tr!("Send from the Platform address ›"),
                ButtonKind::Ghost,
                None,
            )
            .clicked()
        {
            form.pick(Source::PlatformAddress);
        }
    });
}

/// "Check and send", and what is still missing for it.
fn send_row(ui: &mut Ui, a: &mut Assets, form: &mut SendForm, v: &FormView, asked: &mut Asked) {
    let p = a.p;
    let source = v.source;
    let (amount, problem, unavailable) = (v.amount, v.problem, v.unavailable.as_deref());
    let (target_known, synced, source_read, checking) =
        (v.target_known, v.synced, source.read, v.checking);
    // From «Mixed» the core's plan for this amount comes first: its excess is shown
    // before the password, and one too large is refused.
    let mixed_waiting = source.source == Source::Mixed
        && unavailable.is_none()
        && amount.is_some()
        && v.mixed_quote.is_none();
    let mixed_ok =
        source.source != Source::Mixed || super::mixed::usable(v.mixed_quote.as_ref()).is_some();
    let ready = amount.is_some()
        && problem.is_none()
        && unavailable.is_none()
        && target_known
        && synced
        && source_read
        && mixed_ok;
    // From the pool to a name the button is outlined and says what to change.
    let kind = if v.pool_to_name {
        ButtonKind::Secondary
    } else {
        ButtonKind::Primary
    };
    if form.waiting > 0 {
        ui.add(
                    crate::components::muted_para(
                        &p,
                        tr!("The payment awaits the network's answer: it is in the history as “Sending”, and the answer will come. The form is free for the next one."),
                        12.0,
                    ),
                );
    }
    // A grey button says nothing by itself: what is still missing — under the buttons,
    // wrapped, so a long reason does not widen the form past the window.
    let missing = if ready {
        None
    } else if v.pool_to_name {
        Some(tr!("Change the source or the recipient"))
    } else if !synced {
        Some(crate::text::WAIT_FOR_SYNC)
    } else if !source_read {
        Some(v.source_wait.as_str())
    } else if form.recipient.trim().is_empty() {
        Some(tr!("Enter whom to pay"))
    } else if form.amount.trim().is_empty() {
        Some(tr!("Enter the amount"))
    } else if checking {
        Some(tr!("Checking the recipient…"))
    } else if mixed_waiting {
        Some(tr!("Counting the mixed coins…"))
    } else if v.address_foreign_name {
        Some(tr!("Enter your own identity or a Platform address"))
    } else {
        None
    };
    // Stage 2 (frame 14): to the wallet's own Platform address, the funding's review
    // (22b) with this amount, over this screen; the core checks it all again before the lock.
    if v.fund_own {
        let ready = amount.is_some() && problem.is_none() && synced && source_read;
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 10.0;
            if button_enabled(ui, a, tr!("Check and top up"), kind, None, ready).clicked() {
                asked.fund = amount;
            }
            if button(ui, a, tr!("Cancel"), ButtonKind::Ghost, None).clicked() {
                form.replace(SendForm::empty());
                asked.back = true;
            }
        });
        if let Some(missing) = missing {
            ui.add(crate::components::muted_para(&p, missing, 12.0));
        }
        return;
    }
    // S4 (the customer: «Да, как на S4»): a payment just sent and nothing typed since —
    // «Done» in the place of «Check and send», no «Cancel» (nothing is left to give up); it goes
    // back to where Send was entered from, as «Cancel» would. Typing brings the usual buttons.
    let just_sent = matches!(form.result, Some(Ok(_)))
        && form.recipient.trim().is_empty()
        && form.amount.trim().is_empty();
    if just_sent {
        if button(ui, a, tr!("Done"), ButtonKind::Primary, None).clicked() {
            form.result = None;
            asked.back = true;
        }
        return;
    }
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 10.0;
        let label = tr!("Check and send");
        if button_enabled(ui, a, label, kind, None, ready).clicked() {
            form.confirming = true;
            form.result = None;
            // Chosen coins are read again for the last look: one spent meanwhile is said
            // there and the payment waits (R-10).
            if !form.coins.chosen.is_empty() {
                asked.commands.push(form.coins.ask_again());
            }
            // From Core the last look shows where the money goes: the address, or the
            // contact's next address from its key, as the core will pay it.
            form.preview = None;
            form.previewed = form.recipient.trim().to_string();
            // From «Mixed» to a contact too — its next address, not reserved.
            if source.source == Source::Core
                || (source.source == Source::Mixed && form.previewed.starts_with('@'))
            {
                asked.commands.push(Command::PreviewPayment {
                    to: form.previewed.clone(),
                });
            }
        }
        if button(ui, a, tr!("Cancel"), ButtonKind::Ghost, None).clicked() {
            form.replace(SendForm::empty());
            asked.back = true;
        }
    });
    if let Some(missing) = missing {
        ui.add(crate::components::muted_para(&p, missing, 12.0));
    }
}

/// The network's answer to the last payment.
fn payment_answer(ui: &mut Ui, a: &mut Assets, form: &SendForm, v: &FormView) {
    let source = v.source;
    let sent_to = &v.sent_to;
    let reveal = v.reveal;
    let answer = ui.scope(|ui| {
        if let Some((_, to, outcome)) = &form.settled_credit {
            match outcome {
                evolite_api::Settled::Done => confirmed_notice(ui, a, &format!("{} · {}", tr!("Credits sent."), to)),
                evolite_api::Settled::NotDone => info_notice(ui, a, &format!("{} · {}", tr!("Not sent"), to)),
                evolite_api::Settled::NotKnown => {}
            }
        }
        match &form.result {
                // No clear answer from the network: the payment may have gone.
                Some(Ok(sent)) if !sent.relayed => pending_notice(
                    ui,
                    a,
                    &format!(
                        tr!("The payment was handed to the nodes, but the network has not confirmed it yet. Do not send it again: it may go through. In the history it is “Sending”.{}"),
                        if sent.txid.is_empty() {
                            String::new()
                        } else {
                            format!(" {}", crate::text::whole(&sent.txid))
                        }
                    ),
                ),
                // Credits: Platform proves the transition, there is no Core transaction.
                Some(Ok(sent)) if sent.txid.is_empty() && source.source == Source::Pool => {
                    let withdrawal = !evolite_api::address::is_platform(sent_to, crate::context::network());
                    confirmed_notice(
                        ui,
                        a,
                        if withdrawal {
                            tr!("Platform accepted the withdrawal from the pool. The money arrives at the Core address in a few blocks, when the masternodes pay it out.")
                        } else {
                            // The line follows the «Advanced» text setting.
                            if crate::text::advanced() {
                                tr!("Platform accepted the transfer from the pool.")
                            } else {
                                tr!("The transfer from the pool is completed.")
                            }
                        },
                    )
                }
                Some(Ok(sent)) if sent.txid.is_empty() => {
                    let withdrawal = !sent_to.starts_with('@')
                        && !evolite_api::address::is_platform(sent_to, crate::context::network());
                    confirmed_notice(
                        ui,
                        a,
                        if withdrawal {
                            tr!("Platform accepted the credit withdrawal. The money arrives at the Core address in a few blocks, when the masternodes pay it out.")
                        } else {
                            // The line follows the «Advanced» text setting.
                            if crate::text::advanced() {
                                tr!("Credits sent: Platform confirmed the transfer with a proof.")
                            } else {
                                tr!("Credits sent.")
                            }
                        },
                    )
                }
                Some(Ok(sent)) => confirmed_notice(
                    ui,
                    a,
                    &format!(
                        tr!("Payment sent, the network accepted it. Fee {} · {}"),
                        crate::format::amount(sent.fee),
                        crate::text::whole(&sent.txid)
                    ),
                ),
                Some(Err(e)) if payment_may_settle(e) => pending_notice(ui, a, &send_error(e)),
                Some(Err(e @ CoreError::NotAvailable(_))) => {
                    info_notice(ui, a, &send_error(e))
                }
                Some(Err(e)) => crate::components::error_notice(ui, a, &send_error(e), crate::text::error_details(e).as_deref()),
                None => {}
        }
    });
    if reveal {
        crate::diagnostics::ask_scroll(ui.ctx());
        answer.response.scroll_to_me(Some(Align::Center));
    }
}

/// The summary beside or under the form.
pub(super) fn summary_card(ui: &mut Ui, p: &crate::theme::Palette, v: &FormView, width: f32) {
    let source = v.source;
    let (amount, left, not_contact) = (v.amount, v.left, v.not_contact);
    let (summary_to, summary_note) = (&v.summary_to, &v.summary_note);
    // Stage 2 (frame 14): to the wallet's own Platform address, the funding's plan.
    let fund = v
        .fund_own
        .then(|| {
            let spendable = v.fees.core_sendable(source.duffs);
            v.amount.and_then(|amount| {
                evolite_api::address_fund::fund_plan(amount, false, spendable, &v.fees).ok()
            })
        })
        .flatten();
    let own_to = v.fund_own.then(|| {
        format!(
            tr!("own {}"),
            crate::i18n::own(&crate::text::whole(&v.own_platform_address))
        )
    });
    let summary_to = own_to.as_ref().unwrap_or(summary_to);
    card(p, Margin::same(24)).show(ui, |ui| {
        ui.set_width(width);
            ui.spacing_mut().item_spacing.y = 14.0;
            ui.label(semibold_txt(p, tr!("Summary"), 16.0));
            let value = mono(13.0, Weight::Medium);
            let dash = |d: Option<i64>| d.map_or("—".into(), crate::format::amount);
            // From chosen coins: «Core · of 3 coins», never a promise that all go (AC-D1).
            let mixed = super::mixed::usable(v.mixed_quote.as_ref());
            let from = match &v.coin_plan {
                Some(_) => format!(
                    tr!("Core · of {} coins"),
                    v.coins_chosen
                ),
                // «Mixed · 2 coins» once the core planned it (S1).
                None if source.source == Source::Mixed => super::mixed::summary_from(mixed),
                None => source.title.to_owned(),
            };
            kv_row(ui, p, tr!("From"), &from, sans(13.0, Weight::Medium));
            kv_row(
                ui,
                p,
                tr!("To"),
                summary_to,
                sans(13.0, Weight::Medium),
            );
            // Nothing is paid until the name is a contact, nor from the pool to a name,
            // nor from the Platform address to a foreign name (R-1а).
            let (amount, fee, left) = if v.pool_to_name {
                (amount, None, None)
            } else if not_contact || v.address_foreign_name {
                (None, None, source.read.then_some(source.duffs))
            } else {
                (amount, Some(source.fee), left.filter(|l| *l >= 0))
            };
            kv_row(ui, p, tr!("Amount"), &dash(amount), value.clone());
            if let Some(plan) = fund {
                kv_row(
                    ui,
                    p,
                    tr!("On the address, at least"),
                    &crate::format::amount(plan.arrives_at_least),
                    value.clone(),
                );
            }
            // «≈ 25,00 USD» under it, smaller (R-2, frame 1).
            if let Some(line) =
                amount.and_then(|d| super::currency::summary_line(v.rate.as_ref(), d))
            {
                small_right(ui, p, &line);
            }
            let (fee, about, left) = match fund {
                Some(plan) => (
                    Some(plan.on_top + plan.core_fee),
                    true,
                    Some(source.duffs - plan.total),
                ),
                None => (fee, super::confirm::estimated_fee(source.source), left),
            };
            let fee_text = match fee {
                Some(fee) if about => amount_as(fee, Precision::About),
                _ => dash(fee),
            };
            // From chosen coins the fee and the change are estimates: how many coins the wallet
            // takes is known once the payment is built (F2).
            match &v.coin_plan {
                Some(Ok(plan)) => {
                    kv_row(
                        ui,
                        p,
                        tr!("Fee"),
                        &amount_as(plan.fee, Precision::About),
                        value.clone(),
                    );
                    if plan.change > 0 {
                        kv_row(
                            ui,
                            p,
                            tr!("Change back"),
                            &amount_as(plan.change, Precision::About),
                            value.clone(),
                        );
                    }
                }
                _ => kv_row(ui, p, tr!("Fee"), &fee_text, value.clone()),
            }
            // The excess the coins give to the miners, over dust (S1), and as it is when
            // too large (S3).
            let excess = match v.mixed_refused {
                Some((excess, _)) => Some(excess),
                None => mixed.and_then(super::mixed::shown_excess),
            };
            if let Some(excess) = excess.filter(|_| source.source == Source::Mixed) {
                kv_row(
                    ui,
                    p,
                    tr!("Excess · to miners"),
                    &crate::format::amount(excess),
                    value.clone(),
                );
            }
            kv_row(
                ui,
                p,
                tr!("Left"),
                &left.map_or("—".into(), |d| {
                    let balance = crate::format::balance(d);
                    if source.source == Source::Pool {
                        format!("≈ {balance}")
                    } else {
                        balance
                    }
                }),
                value,
            );
            if let Some(note) = &summary_note {
                summary_note_row(ui, p, note);
            }
            if let Some((hint, risky)) = &v.collateral_hint {
                let color = if *risky {
                    crate::components::attention_color(p)
                } else {
                    p.muted
                };
                ui.add(
                    crate::components::para(hint, 12.0, Weight::Regular, color).line_height(18.0),
                );
            }
            divider(ui, p);
            ui.add(
                crate::components::muted_para(
                    p,
                    tr!("A payment cannot be undone. Before signing, evolite shows the recipient's address once more."),
                    12.0,
                ).line_height(18.0),
            );
    });
}

/// A small muted line on the right, under a row's value: an amount in the currency.
pub(super) fn small_right(ui: &mut Ui, p: &crate::theme::Palette, line: &str) {
    ui.with_layout(Layout::top_down(Align::Max), |ui| {
        ui.label(muted_txt(p, line, 12.0));
    });
}

/// Check both the permanent refusal and the temporary account build before payment.
fn broken_channel(cx: &Ctx, typed: &str) -> Option<String> {
    let label = typed.strip_prefix('@')?.trim();
    let contact = cx.wallet().contacts.iter().find(|c| {
        c.name
            .as_deref()
            .is_some_and(|n| n.eq_ignore_ascii_case(label))
    })?;
    let problem = super::super::contacts::payment_problem(contact)?;
    if contact.channel_broken {
        crate::diagnostics::channel_broken_shown(&contact.identity_id);
    }
    Some(problem)
}

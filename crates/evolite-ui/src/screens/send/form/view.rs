//! The steps of [`super::FormView::of`]: the source, the fees, the address checked, «Mixed»'s
//! plan, the refusals and the recipient.

use super::*;

/// The source shown: one asked for by its kind; one the list does not have stays where it was.
pub(super) fn pick_source(form: &mut SendForm, all: &[SourceView]) {
    if let Some(want) = form.want.take()
        && let Some(i) = all.iter().position(|s| s.source == want)
    {
        form.source = i;
    }
    // A source the list no longer has (on mainnet, «Platform address»): the first.
    if form.source >= all.len() {
        form.source = 0;
    }
}

/// What the payment counts its fee with.
pub(super) struct FeeTerms {
    /// The fees the payment counts with.
    pub(super) fees: evolite_api::Fees,
    /// The «Fee» row: the choice, and whether it is shown and not active (to a contact).
    pub(super) fee_row: Option<(evolite_api::fee_choice::FeeChoice, bool)>,
    /// Why a custom fee holds «Check».
    pub(super) fee_problem: Option<&'static str>,
}

/// The fees the payment counts with, the «Fee» row, and why a custom fee holds «Check».
pub(super) fn fee_terms(cx: &Ctx, form: &SendForm, source: &SourceView, typed: &str) -> FeeTerms {
    // (R-7): the coins chosen and «Max» count at the wallet's rate.
    let fees =
        super::super::fee::rated(&cx.wallet().fees, super::super::fee::rate(cx, form, typed));
    // The «Fee» row, from Core with the advanced features on; to a contact, shown
    // and not active (R-8).
    let fee_row = (cx.advanced() && source.source == Source::Core)
        .then(|| (cx.fee(), typed.trim().starts_with('@')));
    // R-9: «Custom» typed wrong holds «Check» with its reason.
    let fee_problem = fee_row
        .filter(|(choice, contact)| {
            !contact && matches!(choice, evolite_api::fee_choice::FeeChoice::Custom(_))
        })
        .and_then(|_| super::super::fee::custom_problem(&form.fee_custom));
    FeeTerms {
        fees,
        fee_row,
        fee_problem,
    }
}

/// The form follows the source and «Max» (chosen coins are reset where they do not apply);
/// returns the fiat rate the currency field now shows.
pub(super) fn follow_form(
    cx: &Ctx,
    form: &mut SendForm,
    source: &SourceView,
    fees: &evolite_api::Fees,
) -> Option<super::super::currency::Rate> {
    // Chosen coins are this form's for a payment from Core to an address (R-9).
    if source.source != Source::Core || form.recipient.trim().starts_with('@') {
        form.coins.reset();
    }
    form.follow_source(source);
    form.follow_coins_max(fees);
    // «Max» may have put a new amount there: the currency shows it too.
    let rate = super::super::currency::Rate::now(cx.now.timestamp());
    form.sync_currency(rate.as_ref());
    rate
}

/// An address for Core is checked as it is typed, so a typo shows before the password.
/// A Platform address is no Core payee (frame 15): not asked of the core.
/// Mainnet's start with «dash1».
pub(super) fn address_preview(
    cx: &mut Ctx,
    form: &mut SendForm,
    source: &SourceView,
    typed: &str,
) -> AddressPreview {
    let platform_typed = evolite_api::address::looks_platform(typed);
    let typed_address = source.source == Source::Core
        && !typed.is_empty()
        && !typed.starts_with('@')
        && !platform_typed;
    if typed_address && typed != form.previewed {
        cx.send(Command::PreviewPayment {
            to: typed.to_owned(),
        });
        form.previewed = typed.to_owned();
        form.preview = None;
    }
    #[cfg(all(test, demo_core, feature = "dev-tools"))]
    {
        form.word_route = Some((source.source, typed_address));
    }
    let address_problem = match &form.preview {
        // Nothing was being sent yet: the reason alone (the catalogs translate it with the full
        // stop after it).
        Some(Err(CoreError::NotAvailable(why))) if typed_address && form.previewed == typed => {
            Some(format!("{}.", why.trim_end_matches('.')))
        }
        Some(Err(e)) if typed_address && form.previewed == typed => Some(send_error(e)),
        _ => None,
    }
    // R-1: a contact whose request points to a disabled key, said before the
    // password, as the core refuses it.
    .or_else(|| {
        (source.source == Source::Core)
            .then(|| broken_channel(cx, typed))
            .flatten()
    });
    AddressPreview {
        platform_typed,
        typed_address,
        address_problem,
    }
}

/// What [`address_preview`] makes of the typed recipient.
pub(super) struct AddressPreview {
    /// A Platform address is typed.
    pub(super) platform_typed: bool,
    /// A Core address is typed (and asked of the core).
    pub(super) typed_address: bool,
    /// What is wrong with it.
    pub(super) address_problem: Option<String>,
}

/// From «Mixed»: the core plans each amount and recipient; a name or Platform
/// is refused before it is asked.
pub(super) fn mixed_terms(
    cx: &mut Ctx,
    form: &mut SendForm,
    source: &SourceView,
    typed: &str,
    amount: Option<Duffs>,
    platform_typed: bool,
) -> MixedTerms {
    let to_core = !typed.is_empty() && !typed.starts_with('@') && !platform_typed;
    // A plan answered «wait for the sync» is asked again a moment later.
    if source.source == Source::Mixed {
        let answer =
            crate::screens::workshop::not_synced(form.mixed.quote_for(typed, amount.unwrap_or(0)));
        let now = cx.now.timestamp_millis() as f64 / 1000.0;
        if crate::screens::workshop::not_synced_retry_due(
            now,
            answer,
            crate::screens::workshop::sync_moved(&mut form.mixed.sync_seen, cx.snap.sync.stage),
            &mut form.mixed.not_synced,
        ) {
            form.mixed.ask_again();
        }
    }
    // `@Name` too — the core judges whether it is an established contact (A1, A2).
    if source.source == Source::Mixed
        && (to_core || typed.starts_with('@'))
        && let Some(amount) = amount
        && let Some(ask) = form.mixed.ask(typed, amount)
    {
        cx.send(ask);
    }
    let mixed_quote = (source.source == Source::Mixed)
        .then(|| form.mixed.quote_for(typed, amount.unwrap_or(0)).cloned())
        .flatten();
    let mixed_refused = super::super::mixed::refused(mixed_quote.as_ref());
    let mixed_hint = super::super::mixed::card_hint(cx.wallet());
    let mixed_to_recipient =
        source.source == Source::Mixed && (typed.starts_with('@') || platform_typed);
    MixedTerms {
        mixed_quote,
        mixed_refused,
        mixed_hint,
        mixed_to_recipient,
    }
}

/// What «Mixed» answers for the payment.
pub(super) struct MixedTerms {
    /// The core's plan for each amount and recipient.
    pub(super) mixed_quote: Option<Result<evolite_api::MixedQuote, CoreError>>,
    /// The core refuses the plan's excess: the excess and the amount that burns nothing.
    pub(super) mixed_refused: Option<(Duffs, Duffs)>,
    /// The card's hint.
    pub(super) mixed_hint: Option<String>,
    /// Whether the refusal is about the recipient.
    pub(super) mixed_to_recipient: bool,
}

/// What is left after the payment, whether the wallet knows all its coins, and what is wrong
/// with the amount.
pub(super) fn amount_terms(
    cx: &Ctx,
    form: &SendForm,
    source: &SourceView,
    amount: Option<Duffs>,
    mixed_quote: Option<&Result<evolite_api::MixedQuote, CoreError>>,
    rate: Option<&super::super::currency::Rate>,
) -> AmountTerms {
    // What the payment takes from «Mixed»: the excess too, which goes to the miners.
    // (A refused plan's too: «Left» as the summary shows it, S3.)
    let excess = match mixed_quote {
        Some(Ok(q)) => q.excess,
        _ => 0,
    };
    let left = amount
        .filter(|_| source.read)
        .map(|d| crate::format::left_after(source.duffs, d + excess, source.fee));
    // Not before the wallet knows all its coins: the core would refuse, and a balance
    // still syncing is no basis for a payment (nor for saying it is too small).
    let synced = crate::text::coins_known(cx.snap.sync.stage);
    let problem = if form.currency_not_an_amount(rate) {
        Some(AmountProblem::NotAnAmount)
    } else {
        form_problem(&form.amount, source, synced)
    };
    AmountTerms {
        left,
        synced,
        problem,
    }
}

/// What [`amount_terms`] makes of the amount.
pub(super) struct AmountTerms {
    /// What is left after the payment, when the source's balance is read.
    pub(super) left: Option<Duffs>,
    /// The wallet knows all its coins.
    pub(super) synced: bool,
    pub(super) problem: Option<AmountProblem>,
}

/// Why the private pool is not ready to pay yet, in step with the Shielded screen: while the
/// wallet is still syncing, after the pool connects, or while its notes are read on Platform.
pub(super) fn pool_wait_line(cx: &Ctx) -> String {
    let pool = &cx.wallet().pool;
    if !crate::text::coins_known(cx.snap.sync.stage) {
        return tr!("The private pool connects after syncing with Platform — usually a minute.")
            .to_owned();
    }
    if pool.address.is_some() {
        return tr!("Reading the pool on Platform — the first time takes a few minutes").to_owned();
    }
    if pool.connecting {
        return tr!(
            "Connecting the pool: preparing keys and reading notes — the first time up to a few minutes"
        )
        .to_owned();
    }
    tr!("The private pool is not connected yet").to_owned()
}

/// Why the source cannot pay this recipient at all (it says why, not "more than there is");
/// and whether it is a funding of the wallet's own Platform address from Core.
pub(super) fn source_refusal(
    cx: &Ctx,
    source: &SourceView,
    typed: &str,
    platform_typed: bool,
    amount: Option<Duffs>,
    mixed_quote: Option<&Result<evolite_api::MixedQuote, CoreError>>,
) -> (bool, Option<String>) {
    // A source that cannot pay at all says why, not "more than there is".
    let mixed_refusal = (source.source == Source::Mixed)
        .then(|| {
            super::super::mixed::refusal(cx.network(), typed, mixed_quote, source.duffs, amount)
        })
        .flatten();
    // Stage 2 (frame 14): from Core to the wallet's own Platform address is a
    // funding of the address — its plate and «Check and top up» — not «you can't».
    // Bech32m in capitals is the same address (QA21 P3 1). Only where the network matrix
    // has the top-up (: not on mainnet), as the Overview's tile.
    let own_from_core = source.source == Source::Core
        && platform_typed
        && typed
            .trim()
            .eq_ignore_ascii_case(cx.wallet().platform_address.trim());
    let top_up_here = evolite_api::features::on(
        evolite_api::features::Feature::PlatformAddressTopUp,
        cx.snap.network,
    );
    let fund_own = own_from_core && top_up_here;
    let unavailable = if source.source == Source::Pool && cx.wallet().pool.address.is_none() {
        Some(pool_wait_line(cx))
    } else {
        match source.source {
            Source::Mixed => mixed_refusal.as_deref(),
            Source::Core if fund_own => None,
            Source::Core if own_from_core => Some(tr!(
                "Topping up the Platform address from Core is not available on mainnet yet"
            )),
            Source::Credits if cx.wallet().identity.is_none() => Some(tr!(
                "Only an identity has credits, and the wallet has none yet: make one on the “Identity” screen."
            )),
            Source::Pool if typed.starts_with('@') => Some(tr!(
                "You can't send from the pool to an @name. Enter an evolite private address, a Platform address or a Core address, or choose another source."
            )),
            // The pool's own state is reported above.
            Source::Pool => None,
            // A private address in a DashPay profile is an open question. The wallet's own
            // Platform address is not «someone else's»: bech32m in capitals is the same
            // address, as in the notice from the Platform address (QA21 P3 1).
            Source::Core
                if platform_typed
                    && typed
                        .trim()
                        .eq_ignore_ascii_case(cx.wallet().platform_address.trim()) =>
            {
                Some(tr!(
                    "This wallet's Platform address: you can't send to it from Core directly"
                ))
            }
            Source::Core if platform_typed => Some(tr!(
                "Someone else's Platform address: you can't send to it from Core directly"
            )),
            _ => None,
        }
        .map(str::to_owned)
    };
    (fund_own, unavailable)
}

/// Chosen coins that cannot make it: how much is short, or that the choice is stale.
pub(super) fn coins_refusal(
    form: &SendForm,
    coin_plan: &Option<Result<evolite_api::coin_plan::CoinPlan, Duffs>>,
    amount: Option<Duffs>,
) -> Option<String> {
    if form.coins.gone(&form.coins.chosen.clone()).is_some() {
        Some(tr!("Check the selection.").to_owned())
    } else if let (Some(Err(short)), Some(_)) = (coin_plan, amount) {
        Some(format!(
            "{}. {}",
            format!(tr!("{} short"), crate::format::amount(*short)),
            tr!("Tick more coins or lower the amount.")
        ))
    } else {
        None
    }
}

/// From the Platform addresses: what the recipient makes of it and what it
/// may not be (R-3, R-1а), and a withdrawal that would not reach Core.
pub(super) fn platform_address_refusal(
    cx: &Ctx,
    source: &SourceView,
    typed: &str,
    resolved_name: Option<&ResolvedName>,
    amount: Option<Duffs>,
) -> Option<String> {
    (source.source == Source::PlatformAddress)
        .then(|| address_refusal(cx.wallet(), typed, resolved_name, amount, source.fee))
        .flatten()
}

/// AC-142-2: within the balance, but not within what can be signed for now.
pub(super) fn unsignable_refusal(
    fees: &evolite_api::Fees,
    source: &SourceView,
    amount: Option<Duffs>,
) -> Option<String> {
    let unsignable = fees.core_unsignable;
    let amount = amount.filter(|_| source.source == Source::Core && unsignable > 0)?;
    let spendable = source.duffs - unsignable;
    (amount <= source.duffs && amount.saturating_add(source.fee) > spendable).then(|| {
        format!(
            tr!("Not enough to spend: {amount} of the balance can't be spent yet."),
            amount = crate::format::balance(unsignable)
        )
    })
}

/// What [`recipient_view`] works from besides the form.
#[derive(Clone, Copy)]
pub(super) struct RecipientTerms<'a> {
    pub(super) all: &'a [SourceView],
    pub(super) source: &'a SourceView,
    pub(super) to: &'a Recipient<'a>,
    pub(super) typed: &'a str,
    pub(super) resolved_name: Option<&'a ResolvedName>,
    /// Nothing is wrong with the typed address.
    pub(super) no_address_problem: bool,
    /// A Core address is typed.
    pub(super) typed_address: bool,
}

/// What the recipient typed makes of the form, worked out by [`recipient_view`].
pub(super) struct RecipientView {
    pub(super) to_self: bool,
    pub(super) target_known: bool,
    pub(super) name_problem: Option<(String, bool)>,
    pub(super) checking: bool,
    pub(super) contact_fee: Duffs,
    pub(super) contact_reserve: Option<String>,
    pub(super) not_contact: bool,
    pub(super) recipient_label: String,
    pub(super) book: Vec<SavedAddress>,
    pub(super) address_ok: bool,
    pub(super) summary_to: String,
    pub(super) summary_note: Option<String>,
    pub(super) own: bool,
    pub(super) sent_to: String,
    pub(super) address_foreign_name: bool,
}

/// Who the payment goes to and what the form says of it: the wallet itself, a name and its
/// problem, a contact or not, the address book, the summary's recipient and note.
pub(super) fn recipient_view(cx: &Ctx, form: &SendForm, terms: RecipientTerms) -> RecipientView {
    let RecipientTerms {
        all,
        source,
        to,
        typed,
        resolved_name,
        no_address_problem,
        typed_address,
    } = terms;
    // Credits to the wallet's own identity would only cost the fee.
    let to_self = all[form.source].source == Source::Credits
        && resolved_name.is_some_and(|n| {
            cx.wallet()
                .identity
                .as_ref()
                .is_some_and(|i| i.id == n.identity_id)
        });
    let target_known =
        matches!(to, Recipient::Name(_) | Recipient::Address) && !to_self && no_address_problem;
    let name_problem = match to {
        Recipient::NameProblem(e) => Some(name_problem(e)),
        _ => None,
    };
    let checking = matches!(to, Recipient::Checking);
    // Core pays a name only as a DashPay contact: to the addresses its answer to our request
    // gave us. Until then the form explains and offers the request instead of an amount.
    let contact_fee = cx.wallet().fees.contact_request;
    let contact_reserve = super::super::super::contacts::reserve_warning(cx.wallet());
    let not_contact = all[form.source].source == Source::Core
        && resolved_name.is_some_and(|n| n.contact != Some(ContactState::Established));
    let recipient_label = form.recipient.trim().to_string();
    // The address book: Core addresses the person named, to pick or to keep.
    let book = cx.wallet().address_book.clone();
    let address_ok =
        typed_address && form.previewed == typed && matches!(&form.preview, Some(Ok(_)));
    // The summary names the recipient only once it is one (№5), short.
    let known = match to {
        Recipient::Name(_) => true,
        Recipient::Address => {
            looks_like_address(typed) && (source.source != Source::Core || address_ok)
        }
        _ => false,
    };
    let summary_to = summary_recipient(typed, known);
    // The note, last in the summary (AC-D1); as it was when the frame began.
    let summary_note = form.note_to_send();
    // Nothing to keep in the address book: it is this wallet's own (№9).
    let own = own_address(cx.wallet(), typed);
    // The kind of the last payment signed, for its answer: "To" may be cleared or new by then.
    let sent_to = form.sent_to.trim().to_string();
    let address_foreign_name = source.source == Source::PlatformAddress
        && resolved_name
            .is_some_and(|n| !cx.wallet().identities.iter().any(|i| i.id == n.identity_id));
    RecipientView {
        to_self,
        target_known,
        name_problem,
        checking,
        contact_fee,
        contact_reserve,
        not_contact,
        recipient_label,
        book,
        address_ok,
        summary_to,
        summary_note,
        own,
        sent_to,
        address_foreign_name,
    }
}

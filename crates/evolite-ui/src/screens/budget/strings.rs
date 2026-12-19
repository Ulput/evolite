//! Translate each count in its own grammatical context before joining the clauses.

use super::labels;
use crate::i18n;
use crate::text::plural_in;
use evolite_api::budget::*;

pub(super) fn say(text: &str) -> String {
    i18n::t_in(i18n::current(), text).into_owned()
}

pub(super) fn join(parts: &[&str]) -> String {
    i18n::own(
        &parts
            .iter()
            .map(|text| say(text))
            .collect::<Vec<_>>()
            .join(" · "),
    )
}

pub(super) fn answer(outcome: BudgetOutcome) -> &'static str {
    match outcome {
        BudgetOutcome::Yes => tr!("Yes"),
        BudgetOutcome::No => tr!("No"),
        BudgetOutcome::Abstain => tr!("Abstain"),
    }
}

pub(super) fn tally(t: &BudgetTally) -> String {
    join(&[
        &plural_in(t.yes, tr!("Yes: {} vote"), tr!("Yes: {} votes")),
        &plural_in(t.no, tr!("No: {} vote"), tr!("No: {} votes")),
        &plural_in(
            t.abstain,
            tr!("Abstained: {} vote"),
            tr!("Abstained: {} votes"),
        ),
    ])
}

pub(super) fn peers(accepted: u8, confirmed: u8) -> String {
    join(&[
        &plural_in(
            u32::from(accepted),
            tr!("Accepted by {} peer"),
            tr!("Accepted by {} peers"),
        ),
        &plural_in(
            u32::from(confirmed),
            tr!("Confirmed by {} peer"),
            tr!("Confirmed by {} peers"),
        ),
    ])
}

pub(super) fn saved(weight: u32) -> String {
    plural_in(weight, tr!("Saved {} vote"), tr!("Saved {} votes"))
}

pub(super) fn nodes(count: u32) -> String {
    plural_in(count, tr!("{} node"), tr!("{} nodes"))
}

pub(super) fn vote_with(weight: u32, count: u32) -> String {
    let votes = plural_in(weight, tr!("Vote with {} vote"), tr!("Vote with {} votes"));
    i18n::own(&format!("{} ({})", say(&votes), say(&nodes(count))))
}

pub(super) fn payments(p: &BudgetProposal) -> String {
    format!(
        tr!("{amount} a month × {count}"),
        amount = i18n::own(&crate::format::amount(p.payment_amount)),
        count = p.payments_requested,
    )
}

pub(super) fn weight_line(weight: u32, count: u32) -> String {
    if count == 2 {
        labels::both(weight)
    } else {
        join(&[&nodes(count), &labels::selected_weight(weight)])
    }
}

pub(super) fn change_at(at: i64) -> String {
    labels::change(&i18n::own(&crate::format::clock(at)))
}

pub(super) fn node_kind(weight: u32) -> String {
    join(&[
        if weight == 4 {
            tr!("EvoNode")
        } else {
            tr!("Masternode")
        },
        &format!(tr!("weight {}"), weight),
    ])
}

pub(super) fn outcome_line(outcome: BudgetOutcome) -> String {
    labels::your_answer(&i18n::own(&say(answer(outcome))))
}

pub(crate) fn budget_error(error: &BudgetError) -> String {
    match error {
        BudgetError::Disabled => labels::DISABLED,
        BudgetError::Unavailable => labels::READ_FAILURE,
        BudgetError::Syncing => labels::SYNCING,
        BudgetError::NoPeers => labels::NO_PEERS,
        BudgetError::Changed | BudgetError::InvalidSelection => labels::LIST_CHANGED,
        BudgetError::WrongKey | BudgetError::NoVotingKey => labels::NO_KEY,
        BudgetError::NotInSml | BudgetError::Inactive => labels::INACTIVE,
        BudgetError::UnprovenCollateral => labels::UNPROVEN,
        BudgetError::Ended | BudgetError::Expired => labels::ENDED,
        BudgetError::UpdateTooSoon { retry_at } => return change_at(*retry_at),
        BudgetError::ClockSkew => labels::CLOCK,
        BudgetError::Storage => labels::STORE_FAILED,
        BudgetError::Malformed => labels::MALFORMED,
        BudgetError::SigningFailed => labels::SIGN_FAILED,
        BudgetError::Offline => labels::OFFLINE,
        BudgetError::UnprovenOutpoint => labels::OUTPOINT,
        BudgetError::AlreadyVoted => labels::COUNTED,
        BudgetError::InFlight => labels::WAITING,
    }
    .to_owned()
}

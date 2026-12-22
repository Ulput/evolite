//! Shared vocabulary at the two adapter boundaries.
use evolite_api::BudgetProposalPaymentFact as Payment;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Fee {
    Unsent,
    Unknown,
    Pool,
    Partial(u32),
    Paid,
}

impl Fee {
    // Independent six-block policy for the selected testnet scenarios.
    pub(crate) fn at_depth(depth: u32) -> Self {
        match depth {
            0 => Self::Pool,
            1..=5 => Self::Partial(depth),
            _ => Self::Paid,
        }
    }
}

// Keep both reported fields. Never infer the actual payment fact from depth.
pub(crate) fn observed(fact: Payment, depth: Option<u32>) -> Option<Fee> {
    match (fact, depth) {
        (Payment::NotSent, None) => Some(Fee::Unsent),
        (Payment::OutcomeUnknown, None) => Some(Fee::Unknown),
        (Payment::InMempool, Some(0)) => Some(Fee::Pool),
        (Payment::Confirming { confirmations }, Some(n)) if confirmations == n => {
            Some(Fee::Partial(n))
        }
        (Payment::Paid, Some(6)) => Some(Fee::Paid),
        _ => None,
    }
}

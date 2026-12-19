//! Pure Dash Core governance rules. Hash arrays always use wire byte order.
//! Source references in this crate refer to Dash Core v24.0.5 (937dff60).

#![forbid(unsafe_code)]

pub mod clock;
mod codec;
pub mod object;
pub mod params;
pub mod proposal;
pub mod tally;
pub mod vote;

pub use clock::*;
pub use dashcore::Network;
pub use object::*;
pub use params::*;
pub use proposal::*;
pub use tally::*;
pub use vote::*;

/// No input text, addresses, identifiers or signatures cross the error boundary.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Error {
    Payload,
    Truncated,
    TrailingBytes,
    NonCanonical,
    InvalidObject,
    InvalidVote,
    InvalidSignature,
    InvalidKey,
    Arithmetic,
    FirstPayment,
    PaymentCount,
    TotalAmount,
    Json,
    Type,
    Name,
    StartEndEpoch,
    Expired,
    PaymentAmount,
    InexactAmount,
    PaymentAddress,
    Url,
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "governance validation failed ({self:?})")
    }
}

impl std::error::Error for Error {}

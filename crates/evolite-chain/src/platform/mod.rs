//! What is read from Platform and sent to it: identities, DashPay, NFTs, its history and the
//! shielded pool.
// Bytes from elsewhere — indexing that can panic is said why it cannot.
#![warn(clippy::indexing_slicing)]

pub mod contract_v1;
pub mod contracts;
pub mod dashpay;
pub mod fund_intents;
pub mod identity;
pub mod lock_status;
pub mod nft_series;
pub mod nfts;
pub mod outcome;
pub mod platform_history;
pub mod pool;
pub mod pool_payout;
pub mod token_history;
pub mod workshop_read;
// The real core is to ask the network with these once tokens are read from it; this goes then.
pub mod proposal_vote;
#[allow(dead_code)]
pub mod tokens;
pub mod voting;

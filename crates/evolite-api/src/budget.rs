//! Public Core governance views. No signing material or transport credentials in snapshots.

use crate::{Duffs, Timestamp, VotingKeySource};
use std::fmt;

mod proposal;
pub use proposal::*;

// Even public governance data identifies the wallet when viewed alongside its own votes.
macro_rules! hidden_debug {
    ($($name:ident),+ $(,)?) => {$(
        impl fmt::Debug for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(concat!(stringify!($name), "(hidden)"))
            }
        }
    )+};
}

hidden_debug!(
    BudgetId,
    CoreBudget,
    BudgetProposal,
    BudgetVotingNode,
    BudgetOwnVoteStatus,
    BudgetVotePlan,
    BudgetVoteCast,
    BudgetProposalCreation,
    BudgetProposalDraftState,
    ProposalDraft,
    ProposalCoinSelection,
    ProposalOutpoint,
    ProposalCoin,
    ProposalChange,
    ProposalSubmitConfig,
    ProposalRpcAuth,
    BudgetProposalSubmitState,
    OwnBudgetProposal,
    BudgetProposalPreview,
    BudgetProposalError,
    BudgetProposalBlock,
);

/// An opaque command or reply identifier. Keep it out of derived diagnostics.
#[derive(Clone, PartialEq, Eq, Hash)]
pub struct BudgetId(String);

impl BudgetId {
    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub fn into_inner(self) -> String {
        self.0
    }
}

impl From<String> for BudgetId {
    fn from(value: String) -> Self {
        Self(value)
    }
}

impl From<&str> for BudgetId {
    fn from(value: &str) -> Self {
        Self(value.to_owned())
    }
}

impl std::ops::Deref for BudgetId {
    type Target = str;

    fn deref(&self) -> &Self::Target {
        self.as_str()
    }
}

#[derive(Clone, PartialEq, Eq, Default)]
pub struct CoreBudget {
    pub status: CoreBudgetStatus,
    pub params: Option<CoreBudgetParams>,
    pub clock: Option<CoreBudgetClock>,
    pub proposals: Vec<BudgetProposal>,
    pub my_nodes: Vec<BudgetVotingNode>,
    pub my_votes: Vec<BudgetOwnVoteStatus>,
    pub peers: BudgetPeers,
    pub last_error: Option<BudgetError>,
    pub last_synced_at: Option<Timestamp>,
    pub offline: bool,
    pub verified_peers: u8,
    pub proposal_creation: BudgetProposalCreation,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum CoreBudgetStatus {
    #[default]
    Disabled,
    Idle,
    Syncing,
    Ready,
    Incomplete,
    Unavailable,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct CoreBudgetParams {
    pub cycle: u32,
    pub maturity_window: u32,
    pub min_quorum: u32,
    pub proposal_fee: Duffs,
    pub fee_confirmations: u32,
    pub update_min: i64,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct CoreBudgetClock {
    pub last_superblock: u32,
    pub next_superblock: u32,
    pub voting_cutoff: u32,
    pub voting_open: bool,
    pub eta: Timestamp,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct BudgetPeers {
    /// Counts from the current independent delivery pools. None until measured.
    pub announce_ready: Option<u8>,
    pub echo_ready: Option<u8>,
    pub connected: u8,
    pub object_peers: u8,
    pub vote_peers: u8,
    pub confirmed_peers: u8,
}

#[derive(Clone, PartialEq, Eq)]
pub struct BudgetProposal {
    pub hash: String,
    pub parent_hash: String,
    pub revision: i32,
    pub time_i64: Timestamp,
    pub name: String,
    pub url: String,
    pub payment_address: String,
    pub payment_amount: Duffs,
    pub payments_requested: u32,
    pub start_epoch: Timestamp,
    pub end_epoch: Timestamp,
    pub data_json: String,
    pub data_hex: String,
    pub collateral_txid: String,
    pub collateral: CollateralProofView,
    pub tally: BudgetTally,
    pub passing: bool,
    pub voting_open: bool,
    pub vote_disabled_reason: Option<BudgetVoteBlock>,
    pub my_vote: Option<BudgetOwnVoteSummary>,
    pub verified: bool,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum CollateralProofView {
    Verified {
        block_height: u32,
        confirmations: u32,
    },
    Pending {
        reason: CollateralReason,
        confirmations: Option<u32>,
    },
    NotProven {
        reason: CollateralReason,
    },
    Unavailable {
        retry_at: Timestamp,
    },
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum CollateralReason {
    Syncing,
    NotLocated,
    Confirming,
    Reorg,
    Invalid,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct BudgetTally {
    pub yes: u32,
    pub no: u32,
    pub abstain: u32,
    pub absolute_yes: i64,
    pub threshold: u32,
    /// Weight of the active list, independently of who voted.
    pub valid_weighted: u32,
    pub voters_regular: u32,
    pub voters_evo: u32,
    pub unresolved_votes: u32,
    /// These votes are already included in the weighted totals.
    pub inactive_votes: u32,
    pub complete: bool,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum BudgetOutcome {
    Yes,
    No,
    Abstain,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum BudgetError {
    Disabled,
    Unavailable,
    Syncing,
    NoPeers,
    Changed,
    WrongKey,
    NotInSml,
    UnprovenCollateral,
    Ended,
    UpdateTooSoon { retry_at: Timestamp },
    ClockSkew,
    InvalidSelection,
    Storage,
    Malformed,
    SigningFailed,
    Offline,
    NoVotingKey,
    UnprovenOutpoint,
    Inactive,
    AlreadyVoted,
    InFlight,
    Expired,
}

pub type BudgetVoteBlock = BudgetError;

#[derive(Clone, PartialEq, Eq)]
pub struct BudgetVotingNode {
    pub pro_tx: String,
    pub weight: Option<u32>,
    pub active: bool,
    pub can_vote: VotingKeySource,
    pub outpoint_proven: bool,
    pub last_vote_time: Option<Timestamp>,
    pub next_change_at: Option<Timestamp>,
    pub already_voted: Option<BudgetOutcome>,
}

impl BudgetVotingNode {
    /// Membership and key eligibility only. The core also checks the proposal and cooldown.
    pub fn eligible(&self) -> bool {
        self.active
            && self.outpoint_proven
            && self.can_vote != VotingKeySource::No
            && matches!(self.weight, Some(1 | 4))
    }
}

#[derive(Clone, PartialEq, Eq)]
pub struct BudgetVotePlan {
    pub plan: String,
    pub proposal: String,
    pub outcome: BudgetOutcome,
    pub nodes: Vec<BudgetVotingNode>,
    pub node_count: u32,
    pub total_weight: u32,
    pub next_change_at: Option<Timestamp>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum BudgetVoteStatus {
    Pending,
    Sent,
    Confirmed,
    Failed,
}

#[derive(Clone, PartialEq, Eq)]
pub struct BudgetVoteCast {
    pub pro_tx: String,
    pub vote_hash: String,
    pub outcome: BudgetOutcome,
    pub status: BudgetVoteStatus,
    pub accepted_peers: u8,
    pub confirmed_peers: u8,
    pub error: Option<BudgetError>,
}

#[derive(Clone, PartialEq, Eq)]
pub struct BudgetOwnVoteStatus {
    pub vote_hash: String,
    pub proposal: String,
    pub pro_tx: String,
    pub outcome: BudgetOutcome,
    pub previous: Option<BudgetOutcome>,
    pub time: Timestamp,
    pub next_change_at: Timestamp,
    pub status: BudgetVoteStatus,
    pub accepted_peers: u8,
    pub confirmed_peers: u8,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct BudgetOwnVoteSummary {
    pub outcome: Option<BudgetOutcome>,
    pub pending: Option<BudgetOutcome>,
    pub confirmed_weight: u32,
    pub pending_weight: u32,
    pub next_change_at: Option<Timestamp>,
}

#[cfg(test)]
mod tests;

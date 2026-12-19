//! Proposal drafts, reviewed costs, delivery evidence and public recovery state.

use crate::{Duffs, Password, Timestamp};

#[derive(Clone, PartialEq, Eq, Default)]
pub struct BudgetProposalCreation {
    pub enabled: bool,
    pub disabled_reason: Option<BudgetProposalBlock>,
    pub draft: Option<BudgetProposalDraftState>,
    pub my_proposals: Vec<OwnBudgetProposal>,
    pub submit: BudgetProposalSubmitState,
    pub eligible_coins: Vec<ProposalCoin>,
    pub superblocks: Vec<ProposalSuperblock>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct ProposalSuperblock {
    pub height: u32,
    pub eta: Timestamp,
    pub voting_cutoff: u32,
}

#[derive(Clone, PartialEq, Eq)]
pub struct BudgetProposalDraftState {
    pub draft_id: String,
    pub fields: ProposalDraft,
    pub updated_at: Timestamp,
    pub preview_state: Option<BudgetProposalPreview>,
}

#[derive(Clone, PartialEq, Eq, Default)]
pub struct ProposalDraft {
    pub name: String,
    pub url: String,
    pub payment_address: String,
    pub payment_amount: Duffs,
    pub payment_count: u32,
    pub first_superblock_height: u32,
    pub coin_selection: ProposalCoinSelection,
}

#[derive(Clone, PartialEq, Eq, Default)]
pub enum ProposalCoinSelection {
    #[default]
    Auto,
    Manual {
        outpoints: Vec<ProposalOutpoint>,
    },
}

#[derive(Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ProposalOutpoint {
    pub txid: String,
    pub vout: u32,
}

#[derive(Clone, PartialEq, Eq)]
pub struct ProposalCoin {
    pub outpoint: ProposalOutpoint,
    pub amount: Duffs,
    pub address: String,
    /// Depth on the verified branch. Unknown is distinct from an unconfirmed coin.
    pub confirmations: Option<u32>,
}

#[derive(Clone, PartialEq, Eq)]
pub struct ProposalChange {
    pub amount: Duffs,
    pub address: String,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum ProposalSubmitTransport {
    #[default]
    P2p,
    Rpc,
    Auto,
}

/// A transient command argument. Credentials must never be copied into a snapshot.
pub struct ProposalSubmitConfig {
    pub transport: ProposalSubmitTransport,
    pub rpc_host: Option<String>,
    pub auth: Option<ProposalRpcAuth>,
    /// Exact endpoint text at the time of consent. Any edit requires fresh consent.
    pub remote_consent: Option<String>,
}

pub enum ProposalRpcAuth {
    Basic {
        username: Password,
        password: Password,
    },
    Cookie {
        path: Password,
    },
}

#[derive(Clone, PartialEq, Eq, Default)]
pub struct BudgetProposalSubmitState {
    pub transport: ProposalSubmitTransport,
    pub rpc_configured: bool,
    /// Sanitized host and port only.
    pub rpc_host: Option<String>,
    pub rpc_status: Option<ProposalRpcStatus>,
    pub rpc_last_error: Option<BudgetProposalRpcError>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ProposalRpcStatus {
    NotChecked,
    Ok,
    Unavailable,
    AuthFailed,
    WrongNetwork,
    NotSynced,
    Unsupported,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum BudgetProposalRpcError {
    ConsentRequired,
    NotConfigured,
    Unavailable,
    Timeout,
    AuthFailed,
    WrongNetwork,
    NotSynced,
    Unsupported,
    CollateralNotFound,
    Rejected,
    BadResponse,
}

#[derive(Clone, PartialEq, Eq)]
pub struct OwnBudgetProposal {
    pub hash: String,
    pub name: String,
    pub data_json: String,
    pub data_hex: String,
    pub fee_txid: String,
    pub payment_amount: Duffs,
    pub payment_count: u32,
    pub first_superblock_height: u32,
    pub start_epoch: Timestamp,
    pub end_epoch: Timestamp,
    pub collateral_fee: Duffs,
    pub network_fee: Duffs,
    pub created_at: Timestamp,
    pub state: BudgetProposalState,
    /// Historical terminal failure, retained even if a later read finds the fee.
    pub historical_failure: Option<BudgetProposalFailureHistory>,
    pub reconciliation_conflict: Option<BudgetProposalReconciliationConflict>,
    pub payment_fact: BudgetProposalPaymentFact,
    pub required_confirmations: u8,
    pub fee_broadcast_at: Option<Timestamp>,
    pub fee_last_attempt_at: Option<Timestamp>,
    pub fee_attempt_count: u32,
    pub fee_seen_in_mempool_at: Option<Timestamp>,
    pub fee_confirmations: Option<u32>,
    pub fee_confirmed_at: Option<Timestamp>,
    pub accepted_peers: u8,
    pub echo_peers: u8,
    pub submit_transport: Option<ProposalSubmitTransport>,
    pub rpc_submitted_at: Option<Timestamp>,
    pub rpc_attempt_count: u32,
    pub rpc_last_error: Option<BudgetProposalRpcError>,
    pub submitted_at: Option<Timestamp>,
    pub confirmed_at: Option<Timestamp>,
    pub in_budget_list: bool,
    pub last_error: Option<BudgetProposalError>,
    pub can_retry: bool,
    pub retry_at: Option<Timestamp>,
    pub fee_replaced: bool,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum BudgetProposalState {
    FeeUnsent,
    FeeConfirming { confirmations: Option<u32> },
    ReadyToSubmit,
    Announced { accepted_peers: u8, echo_peers: u8 },
    Public,
    NotConfirmed,
    FeeFailed { reason: BudgetProposalFailureReason },
    Expired,
}

/// A terminal failure never changes when later payment evidence is reconciled.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct BudgetProposalFailureHistory {
    pub reason: BudgetProposalFailureReason,
    pub failed_at: Timestamp,
    pub failed_block_height: Option<u32>,
}

/// Read-only evidence conflicting with a historical failure. The proposal stays terminal.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct BudgetProposalReconciliationConflict {
    pub historical: BudgetProposalFailureHistory,
    pub current_payment_fact: BudgetProposalPaymentFact,
    pub detected_at: Timestamp,
}

/// Payment evidence survives expiry and failed publication.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum BudgetProposalPaymentFact {
    NotSent,
    OutcomeUnknown,
    InMempool,
    Confirming { confirmations: u32 },
    Paid,
    Failed { reason: BudgetProposalFailureReason },
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum BudgetProposalFailureReason {
    Replaced,
    Conflicted,
    Invalid,
}

#[derive(Clone, PartialEq, Eq, Default)]
pub struct BudgetProposalPreview {
    pub fields: ProposalDraft,
    pub field_errors: Vec<BudgetProposalFieldError>,
    pub data_json: Option<String>,
    pub data_hex: Option<String>,
    pub object_hash: Option<String>,
    pub object_time: Option<Timestamp>,
    pub start_epoch: Option<Timestamp>,
    pub end_epoch: Option<Timestamp>,
    pub payment_amount: Duffs,
    pub total_amount: Option<Duffs>,
    pub collateral_fee: Duffs,
    pub network_fee: Option<Duffs>,
    pub inputs: Vec<ProposalCoin>,
    pub change: Option<ProposalChange>,
    pub selection_error: Option<BudgetProposalSelectionError>,
    pub ticket: Option<String>,
    pub ready: bool,
    pub blocked: Option<BudgetProposalBlock>,
    pub warnings: Vec<BudgetProposalWarning>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum BudgetProposalWarning {
    /// An inactive proposal already used this name. A new fee must be authorized.
    HistoricalName,
    IrreversibleFee,
    PublicProposal,
    PeerPrivacy,
    ManualSelection,
    Rpc,
    Expiry,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum BudgetProposalFieldError {
    Name,
    Url,
    PaymentAddress,
    PaymentAmount,
    PaymentAmountTooLarge,
    TotalAmountTooLarge,
    PaymentCount,
    FirstPayment,
    PayloadTooLarge,
    Json,
    CoinSelection,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum BudgetProposalSelectionError {
    InsufficientSelectedFunds { need: Duffs, have: Duffs },
    SelectedCoinUnavailable,
    InvalidCoinSelection,
    FeeTooHigh,
}

#[derive(Clone, PartialEq, Eq)]
pub enum BudgetProposalBlock {
    ReconciliationConflict,
    FeatureOff,
    DisabledOnMainnet,
    ReadUnavailable,
    NotSynced,
    NoFunds { need: Duffs, have: Duffs },
    InsufficientSelectedFunds { need: Duffs, have: Duffs },
    SelectedCoinUnavailable,
    InvalidCoinSelection,
    FeeTooHigh,
    SameNameInProgress { hash: String },
    FirstPaymentDeadline,
    NoPeers,
    InFlight,
    RpcNotConfigured,
    RpcUnavailable,
}

#[derive(Clone, PartialEq, Eq)]
pub enum BudgetProposalError {
    ReconciliationConflict,
    RpcConsentRequired,
    InvalidFields(Vec<BudgetProposalFieldError>),
    NotSynced,
    NoFunds { need: Duffs, have: Duffs },
    InsufficientSelectedFunds { need: Duffs, have: Duffs },
    SelectedCoinUnavailable,
    InvalidCoinSelection,
    FeeTooHigh,
    FirstPaymentDeadline,
    SameNameInProgress { hash: String },
    Changed,
    PlanExpired,
    FeeChanged,
    NoPeers,
    InFlight,
    BroadcastRejected,
    BroadcastUnknown,
    NotConfirmed,
    FeeFailed,
    Expired,
    FeatureOff,
    DisabledOnMainnet,
    ReadUnavailable,
    RpcNotConfigured,
    RpcUnavailable,
    RpcTimeout,
    RpcAuthFailed,
    RpcWrongNetwork,
    RpcNotSynced,
    RpcUnsupported,
    RpcCollateralNotFound,
    RpcRejected,
    RpcBadResponse,
    Storage,
    SigningFailed,
}

impl From<BudgetProposalRpcError> for BudgetProposalError {
    fn from(error: BudgetProposalRpcError) -> Self {
        match error {
            BudgetProposalRpcError::ConsentRequired => Self::RpcConsentRequired,
            BudgetProposalRpcError::NotConfigured => Self::RpcNotConfigured,
            BudgetProposalRpcError::Unavailable => Self::RpcUnavailable,
            BudgetProposalRpcError::Timeout => Self::RpcTimeout,
            BudgetProposalRpcError::AuthFailed => Self::RpcAuthFailed,
            BudgetProposalRpcError::WrongNetwork => Self::RpcWrongNetwork,
            BudgetProposalRpcError::NotSynced => Self::RpcNotSynced,
            BudgetProposalRpcError::Unsupported => Self::RpcUnsupported,
            BudgetProposalRpcError::CollateralNotFound => Self::RpcCollateralNotFound,
            BudgetProposalRpcError::Rejected => Self::RpcRejected,
            BudgetProposalRpcError::BadResponse => Self::RpcBadResponse,
        }
    }
}

/// Include the reviewed fee for the shared spend threshold. The core must compare the
/// entire opaque ticket with the stored one-time plan before authorizing any action.
pub fn proposal_ticket(id: &str, network_fee: Duffs) -> String {
    format!("{network_fee}:{id}")
}

pub(crate) fn proposal_outgoing(ticket: &str) -> Duffs {
    const COLLATERAL: Duffs = 100_000_000;
    ticket
        .split_once(':')
        .filter(|(_, id)| !id.is_empty())
        .and_then(|(fee, _)| fee.parse::<Duffs>().ok())
        .filter(|fee| *fee >= 0)
        .and_then(|fee| COLLATERAL.checked_add(fee))
        .unwrap_or(Duffs::MAX)
}

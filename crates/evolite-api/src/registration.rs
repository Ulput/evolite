//! Public data for registering a masternode or an evoNode.
//!
//! Nothing here holds a private key: the draft carries only public roles and addresses,
//! the preview only the fields of the unsigned transaction, and the operator secret
//! crosses the line solely in [`OperatorSecret`] with a hidden `Debug`.

use crate::{Duffs, MasternodeKind, Zeroizing};

/// Operator share of a registration, hundredths of one percent: the wizard has no field
/// for it yet and signs this fixed default.
pub const DEFAULT_OPERATOR_REWARD: u16 = 0;
/// Platform P2P and HTTP ports of an evoNode: fixed defaults shown in the preview.
pub const DEFAULT_PLATFORM_PORTS: (u16, u16) = (26656, 443);

/// How the collateral of a new registration is provided.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum RegistrationCollateralMethod {
    /// A confirmed unspent output of this wallet.
    Existing,
    /// A fresh transfer of the collateral amount to an address of the draft.
    Transfer,
    /// The output of the registration transaction itself.
    Internal,
}

/// The public roles and fresh addresses of one wizard draft.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct RegistrationDraft {
    pub kind: MasternodeKind,
    /// Owner key hash, hex.
    pub owner: String,
    /// Voting key hash, hex.
    pub voting: String,
    /// Public operator BLS key, hex.
    pub operator: String,
    /// Platform node id for an evoNode, hex.
    pub platform_node_id: Option<String>,
    /// Default payout address derived from the phrase.
    pub payout_address: String,
    /// Fresh address of the draft that receives a transferred collateral.
    pub collateral_address: String,
}

/// What the wizard asks to preview and then sign.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct RegistrationTerms {
    pub kind: MasternodeKind,
    pub method: RegistrationCollateralMethod,
    /// Existing collateral (`txid:vout`), or the txid of a confirmed transfer.
    pub collateral: Option<String>,
    /// Service address (`ip:port`).
    pub service: String,
    /// `None` uses the draft address.
    pub payout_address: Option<String>,
    /// Separate public operator BLS key, hex; `None` uses the draft key.
    pub operator: Option<String>,
    /// Hundredths of one percent.
    pub operator_reward: u16,
}

/// The public fields of the unsigned registration transaction and its one-time ticket.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct RegistrationPreview {
    /// One-time ticket of the plan held by the core; consumed by one confirmation.
    pub ticket: [u8; 16],
    pub kind: MasternodeKind,
    pub method: RegistrationCollateralMethod,
    /// `None` for internal collateral or a transfer not confirmed yet.
    pub collateral_outpoint: Option<String>,
    pub owner: [u8; 20],
    pub voting: [u8; 20],
    /// Public operator BLS key, hex.
    pub operator: String,
    pub service: String,
    pub payout_address: String,
    pub operator_reward: u16,
    pub fee_duffs: Duffs,
    /// Platform node id for an evoNode, hex.
    pub platform_node_id: Option<String>,
    /// Platform P2P and HTTP ports for an evoNode.
    pub platform_ports: Option<(u16, u16)>,
}

/// State of a registration row kept in the wallet list.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum RegistrationState {
    /// Signed and accepted for sending; not confirmed by the network.
    Pending,
    /// Signed, the send's outcome is unknown: no automatic repeat.
    Unknown,
    /// The network does not know the transaction: resending it is allowed.
    NotFound,
}

/// A registration waiting for its network outcome. Public data only; signed bytes stay in
/// the store, never in the snapshot.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct PendingRegistration {
    /// The ProRegTx txid, which is the future `Masternode.pro_tx`.
    pub id: String,
    pub kind: MasternodeKind,
    pub state: RegistrationState,
    pub service: Option<String>,
    pub collateral: Option<String>,
}

/// What became of a submitted registration; `Sent` is not a network confirmation.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum RegistrationSubmitResult {
    /// Accepted for sending; the row is `Pending`.
    Sent { id: String },
    /// Signed, the send outcome is unknown; the row is `Unknown`.
    Unknown { id: String },
    /// Known refusal; no row remains. `reason` is an untrusted technical detail.
    Rejected { reason: String },
}

/// The answer to a status check of a pending registration.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum RegistrationStatus {
    /// Signed and sent, not confirmed by the network yet.
    Pending,
    /// The checked lists contain the node and it appeared in the wallet's masternodes.
    Confirmed,
    /// The network does not know the transaction.
    NotFound,
    /// Known refusal; `reason` is an untrusted technical detail.
    Rejected { reason: String },
}

/// A collateral transfer sent to the draft address.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct RegistrationTransfer {
    pub txid: String,
    /// Present only once the transfer is confirmed.
    pub outpoint: Option<String>,
}

/// The answer to a check of a collateral transfer.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum RegistrationTransferState {
    Pending,
    Confirmed { outpoint: String },
    NotFound,
}

/// The operator BLS secret shown to its owner (R-6); hidden from `Debug`.
#[derive(Clone, PartialEq, Eq)]
pub struct OperatorSecret(Zeroizing<String>);

impl OperatorSecret {
    /// Wrap a revealed operator BLS secret.
    pub fn new(secret: Zeroizing<String>) -> Self {
        Self(secret)
    }

    /// The secret text; the caller must wipe it with its screen model.
    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Debug for OperatorSecret {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("OperatorSecret(hidden)")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn operator_secret_does_not_print() {
        let secret = OperatorSecret::new(Zeroizing::new("cSecretValue".to_string()));
        assert_eq!(secret.expose(), "cSecretValue");
        let shown = format!("{secret:?}");
        assert_eq!(shown, "OperatorSecret(hidden)");
        assert!(!shown.contains("SecretValue"));
    }

    #[test]
    fn a_rejected_status_keeps_its_reason_as_a_detail() {
        let status = RegistrationStatus::Rejected {
            reason: "bad-protx-collateral".to_string(),
        };
        assert!(matches!(status, RegistrationStatus::Rejected { .. }));
    }
}

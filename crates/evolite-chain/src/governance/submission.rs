//! Proposal commands for a single unlocked wallet. Only the spend path can create a fee.
mod lifecycle;
mod preview;
mod view;

use super::outpoints::{Tip, tip};
use super::proposal_fee::{self, FeeError, FeePlan, SignedFee};
use super::proposals::{Draft, SignedProposal, StoredProposal};
use super::rpc::{Client, display_hash};
use super::runtime::now;
use super::store::StoreError;
use super::{GovernanceService, Hash, gate};
use crate::chain::Chain;
use evolite_api::features::Feature;
use evolite_api::{
    BudgetProposalBlock as Block, BudgetProposalError as Error, BudgetProposalPaymentFact as Fact,
    BudgetProposalRpcError as RpcError, BudgetProposalState as State, BudgetProposalSubmitState,
    CoreError, ProposalDraft, ProposalRpcStatus as RpcStatus, ProposalSubmitConfig,
    ProposalSubmitTransport as Transport,
};
use evolite_gov::GovernanceObject;
use platform_wallet::PlatformWallet;

type Result<T> = std::result::Result<T, CoreError>;

/// One initial relay of a journalled fee. Contains no signing material.
/// Dropping it leaves the transaction available for an explicit retry.
#[must_use]
pub struct PreparedBroadcast {
    hash: Hash,
    fee: SignedFee,
    tip: Tip,
}

#[derive(Default)]
pub(super) struct Submission {
    reviewed: Option<Review>,
    client: Option<Client>,
    settings: BudgetProposalSubmitState,
    // Losing credentials on restart must not silently change a saved RPC choice to P2P.
    configured_this_session: bool,
    checked_this_session: bool,
    history: lifecycle::Recovery,
}

struct Review {
    ticket: String,
    fields: ProposalDraft,
    object: GovernanceObject,
    tip: Tip,
    fee: FeePlan,
    start_epoch: i64,
    end_epoch: i64,
    transport: Transport,
}

fn failure(error: Error) -> CoreError {
    CoreError::BudgetProposal(error)
}

fn storage(error: StoreError) -> CoreError {
    failure(match error {
        StoreError::SameNameInProgress { hash } => Error::SameNameInProgress {
            hash: display_hash(hash),
        },
        StoreError::Cooldown | StoreError::Conflict => Error::InFlight,
        StoreError::ReconciliationConflict => Error::ReconciliationConflict,
        StoreError::Invalid | StoreError::Unavailable | StoreError::Capacity => Error::Storage,
    })
}

fn rpc_status(error: RpcError) -> RpcStatus {
    match error {
        RpcError::NotConfigured => RpcStatus::NotChecked,
        RpcError::AuthFailed => RpcStatus::AuthFailed,
        RpcError::WrongNetwork => RpcStatus::WrongNetwork,
        RpcError::NotSynced => RpcStatus::NotSynced,
        RpcError::Unsupported => RpcStatus::Unsupported,
        _ => RpcStatus::Unavailable,
    }
}

impl GovernanceService {
    fn proposal_wallet(&self, wallet: &PlatformWallet) -> Result<()> {
        self.proposal_gate()?;
        if wallet.network() != self.network
            || self.wallet_id != evolite_common::hex(&wallet.wallet_id())
        {
            return Err(failure(Error::Changed));
        }
        Ok(())
    }

    fn proposal_gate(&self) -> Result<()> {
        if self.network != dashcore::Network::Testnet {
            return Err(failure(Error::DisabledOnMainnet));
        }
        gate(self.network, Feature::BudgetProposal).map_err(|_| failure(Error::FeatureOff))?;
        gate(self.network, Feature::GovernanceRead).map_err(|_| failure(Error::ReadUnavailable))
    }

    fn set_rpc_result(&mut self, result: std::result::Result<(), RpcError>) {
        match result {
            Ok(()) => self.submission.checked_this_session = true,
            Err(RpcError::Timeout | RpcError::Unavailable | RpcError::NotSynced) => {}
            Err(_) => self.submission.checked_this_session = false,
        }
        let settings = &mut self.submission.settings;
        settings.rpc_status = Some(result.err().map_or(RpcStatus::Ok, rpc_status));
        settings.rpc_last_error = result.err();
        self.snapshot.proposal_creation.submit = settings.clone();
    }

    pub fn set_submit_config(
        &mut self,
        config: ProposalSubmitConfig,
    ) -> Result<BudgetProposalSubmitState> {
        self.proposal_gate()?;
        self.submission.reviewed = None;
        let client = match (config.rpc_host, config.auth) {
            (Some(host), Some(auth)) => Some(
                Client::new(&host, auth, config.remote_consent.as_deref())
                    .map_err(|error| failure(error.into()))?,
            ),
            (Some(host), None) => {
                let client = self
                    .submission
                    .client
                    .clone()
                    .ok_or_else(|| failure(Error::RpcNotConfigured))?;
                client
                    .same_endpoint(&host, config.remote_consent.as_deref())
                    .map_err(|error| failure(error.into()))?;
                Some(client)
            }
            (None, None) if config.transport == Transport::P2p => None,
            _ => return Err(failure(Error::RpcNotConfigured)),
        };
        let settings = BudgetProposalSubmitState {
            transport: config.transport,
            rpc_configured: client.is_some(),
            rpc_host: client.as_ref().map(Client::host),
            rpc_status: client.as_ref().map(|_| RpcStatus::NotChecked),
            rpc_last_error: None,
        };
        self.submission.client = client;
        self.submission.checked_this_session = false;
        self.submission.configured_this_session = true;
        self.submission.settings = settings.clone();
        self.snapshot.proposal_creation.submit = settings.clone();
        Ok(settings)
    }

    pub async fn check_proposal_rpc(&mut self) -> Result<BudgetProposalSubmitState> {
        self.proposal_gate()?;
        let client = self
            .submission
            .client
            .as_ref()
            .ok_or_else(|| failure(Error::RpcNotConfigured))?;
        let result = client.check(0).await;
        self.set_rpc_result(result);
        result.map_err(|error| failure(error.into()))?;
        Ok(self.submission.settings.clone())
    }

    fn transport_ready(&self, transport: Transport) -> Result<()> {
        if transport != Transport::P2p
            && (self.submission.client.is_none()
                || self.submission.settings.rpc_status != Some(RpcStatus::Ok))
        {
            return Err(failure(Error::RpcNotConfigured));
        }
        if transport == Transport::P2p && !self.session.ready() {
            return Err(failure(Error::NoPeers));
        }
        Ok(())
    }

    fn resumed_transport(&self, row: &StoredProposal, retry: bool) -> Transport {
        if retry && self.submission.configured_this_session {
            self.submission.settings.transport
        } else {
            row.submit_transport.unwrap_or(row.signed.transport)
        }
    }

    pub fn discard_proposal_draft(&mut self, id: &str) -> Result<()> {
        self.proposal_gate()?;
        if !self
            .store
            .discard_draft(&self.wallet_id, id)
            .map_err(storage)?
        {
            return Err(failure(Error::Changed));
        }
        self.submission.reviewed = None;
        self.snapshot.proposal_creation.draft = None;
        Ok(())
    }

    /// The caller can decide whether to resume the session without opening any sockets.
    pub fn has_pending_proposals(&self) -> Result<bool> {
        self.proposal_gate()?;
        let time = now()?;
        Ok(self
            .store
            .own_proposals(&self.wallet_id)
            .map_err(storage)?
            .iter()
            .any(|row| pending(row, time)))
    }

    fn own(&self, hash: Hash) -> Result<StoredProposal> {
        self.store
            .proposal(&self.wallet_id, hash)
            .map_err(storage)?
            .ok_or_else(|| failure(Error::Changed))
    }

    fn check_new_object(&self, hash: Hash, time: i64) -> Result<()> {
        let Some(row) = self
            .store
            .proposal(&self.wallet_id, hash)
            .map_err(storage)?
        else {
            return Ok(());
        };
        Err(failure(if row.payment_conflict() {
            Error::ReconciliationConflict
        } else if row.failure_reason.is_some() {
            Error::FeeFailed
        } else if row.archived_at.is_some() || row.expired || row.signed.end_epoch <= time {
            Error::Expired
        } else {
            Error::SameNameInProgress {
                hash: display_hash(hash),
            }
        }))
    }
}

fn pending(row: &StoredProposal, time: i64) -> bool {
    // Publication does not pin the chain. A new tip can remove the burn even after echo.
    row.archived_at.is_none()
        && !row.expired
        && row.signed.end_epoch > time
        && row.failure_reason.is_none()
        && !matches!(row.payment_fact, Fact::Failed { .. })
}

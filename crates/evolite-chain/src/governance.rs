//! Core budget governance. A service is scoped to one open wallet and network.
//! The real core owns it exclusively and drops the session on wallet lock.

mod collateral;
mod outpoints;
mod peer;
mod peers;
pub mod proposal_fee;
mod proposals;
mod rpc;
mod runtime;
mod session;
mod store;
mod submission;
mod sync;
mod tally_view;
mod vote_service;
mod wire;

use std::path::Path;

use dashcore::Network;
use evolite_api::features::{self, Feature};
use evolite_api::{BudgetError, CoreBudget, CoreBudgetParams, CoreBudgetStatus, CoreError};
use evolite_gov::GovernanceParams;

use self::store::{Store, StoreError};
pub use self::submission::PreparedBroadcast;

/// Neither the public cache nor a successful navigation event authorizes a signature.
pub struct GovernanceService {
    network: Network,
    wallet_id: String,
    params: GovernanceParams,
    store: Store,
    session: session::Session,
    verifier: collateral::Verifier,
    snapshot: CoreBudget,
    plan: Option<vote_service::Plan>,
    submission: submission::Submission,
    sync_state: runtime::SyncState,
}

type Hash = [u8; 32];

fn db_error(error: StoreError) -> CoreError {
    let kind = match error {
        StoreError::Cooldown => BudgetError::Changed,
        _ => BudgetError::Storage,
    };
    CoreError::Budget(kind)
}

fn gate(network: Network, feature: Feature) -> Result<(), CoreError> {
    if network != crate::network::dash() || !features::on(feature, crate::network::current()) {
        return Err(CoreError::Budget(BudgetError::Disabled));
    }
    Ok(())
}

impl GovernanceService {
    pub fn open(dir: &Path, network: Network, wallet_id: &str) -> Result<Self, CoreError> {
        gate(network, Feature::GovernanceRead)?;
        if wallet_id.is_empty() {
            return Err(CoreError::Budget(BudgetError::Unavailable));
        }
        let params =
            evolite_gov::params(network).map_err(|_| CoreError::Budget(BudgetError::Disabled))?;
        let snapshot = CoreBudget {
            status: CoreBudgetStatus::Idle,
            params: Some(CoreBudgetParams {
                cycle: params.superblock_cycle,
                maturity_window: params.maturity_window,
                min_quorum: params.min_quorum,
                proposal_fee: i64::try_from(params.proposal_fee)
                    .map_err(|_| CoreError::Budget(BudgetError::Malformed))?,
                fee_confirmations: params.fee_confirmations,
                update_min: params.update_min,
            }),
            ..CoreBudget::default()
        };
        Ok(Self {
            network,
            wallet_id: wallet_id.to_owned(),
            params,
            store: Store::open(dir, network).map_err(db_error)?,
            session: session::Session::new(network)
                .map_err(|_| CoreError::Budget(BudgetError::Unavailable))?,
            verifier: collateral::Verifier::new(dir),
            snapshot,
            plan: None,
            submission: submission::Submission::default(),
            sync_state: runtime::SyncState::default(),
        })
    }

    pub fn snapshot(&self) -> CoreBudget {
        self.snapshot.clone()
    }
}

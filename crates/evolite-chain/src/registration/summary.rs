//! Read-only review of the public fields for an already selected testnet output.

use super::{
    CollateralError, CollateralLookupError, PreparedCollateral, RegistrationError,
    RegistrationFields, RegistrationKeys,
};
use crate::chain::Chain;
use evolite_api::MasternodeKind;
use key_wallet::dashcore::{
    Address, Network, OutPoint, PubkeyHash,
    blockdata::transaction::special_transaction::provider_registration::ProviderRegistrationPayload,
    bls_sig_utils::{BLSPublicKey, BlsScheme},
    sml::masternode_list_entry::MasternodeNetInfo,
};
use platform_wallet::{PlatformWallet, masternode::MasternodeListSummary};
use std::{
    collections::{BTreeMap, BTreeSet},
    net::SocketAddrV4,
    sync::Arc,
};

pub(crate) struct RegistrationCandidates {
    pub height: u32,
    pub outputs: BTreeMap<OutPoint, PreparedCollateral>,
    pub nodes: Vec<RegistryFields>,
    pub owners: BTreeSet<PubkeyHash>,
}

/// List summaries omit the BLS encoding version; pending ProReg payloads retain it.
pub(crate) struct RegistryFields {
    service_address: Option<std::net::SocketAddr>,
    has_extended_net_info: bool,
    operator_public_key: [u8; 48],
    operator_scheme: Option<BlsScheme>,
    voting_key_id: [u8; 20],
    platform_node_id: Option<[u8; 20]>,
}

impl From<MasternodeListSummary> for RegistryFields {
    fn from(node: MasternodeListSummary) -> Self {
        Self {
            service_address: node.service_address,
            has_extended_net_info: node.has_extended_net_info,
            operator_public_key: node.operator_public_key,
            operator_scheme: None,
            voting_key_id: node.voting_key_id,
            platform_node_id: node.platform_node_id,
        }
    }
}

/// The caller must pass the wallet ID captured when it selected the collateral.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RegistrationInput {
    pub wallet_id: [u8; 32],
    pub kind: MasternodeKind,
    pub collateral: OutPoint,
    pub provider_index: u32,
    pub service: SocketAddrV4,
    /// P2P, then HTTP. Required only for an EvoNode.
    pub platform_ports: Option<(u16, u16)>,
    pub payout: Address,
    /// Hundredths of one percent.
    pub operator_reward: u16,
}

/// A snapshot of a read-only check, with no transaction, confirmation or signing authority.
/// Fee and change are unknown until a common transaction plan exists. A subsequent plan must
/// recheck the selected output and the full registry, including extended service addresses.
#[derive(Debug)]
pub struct RegistrationSummary {
    input: RegistrationInput,
    keys: RegistrationKeys,
    checked_height: u32,
    collateral_amount: u64,
    partial_service_list: bool,
}

impl RegistrationSummary {
    pub fn input(&self) -> &RegistrationInput {
        &self.input
    }
    pub fn keys(&self) -> &RegistrationKeys {
        &self.keys
    }
    pub fn checked_height(&self) -> u32 {
        self.checked_height
    }
    pub fn collateral_amount(&self) -> u64 {
        self.collateral_amount
    }

    /// The SML adapter returned only a primary endpoint or no endpoint for at least one entry.
    pub fn has_unchecked_service_addresses(&self) -> bool {
        self.partial_service_list
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RegistrationSummaryError {
    Lookup(CollateralLookupError),
    Fields(RegistrationError),
    OwnerInUse,
    VotingKeyInUse,
    OperatorInUse,
    /// A listed key matches under a possible encoding; the SML adapter omits its version.
    OperatorEncodingConflict,
    ServiceInUse,
    PlatformIdInUse,
}

impl From<RegistrationError> for RegistrationSummaryError {
    fn from(e: RegistrationError) -> Self {
        Self::Fields(e)
    }
}

impl Chain {
    /// Recheck the selection in the active wallet without issuing an address or reserving funds.
    pub async fn registration_summary(
        &self,
        wallet: &PlatformWallet,
        unlocked: &key_wallet::Wallet,
        input: RegistrationInput,
    ) -> Result<RegistrationSummary, RegistrationSummaryError> {
        if wallet.network() != Network::Testnet || unlocked.network != Network::Testnet {
            return Err(RegistrationError::WrongNetwork.into());
        }
        let id = wallet.wallet_id();
        if id != input.wallet_id || !unlocked.has_seed() || unlocked.compute_wallet_id() != id {
            return Err(RegistrationError::WrongWallet.into());
        }
        let active = self.wallet(&id).await;
        if !active
            .is_some_and(|active| Arc::ptr_eq(active.wallet_manager(), wallet.wallet_manager()))
        {
            return Err(RegistrationError::WrongWallet.into());
        }
        let candidates = self
            .registration_candidates(wallet, input.kind)
            .await
            .map_err(RegistrationSummaryError::Lookup)?;
        let keys = RegistrationKeys::from_wallet(unlocked, input.kind, input.provider_index)?;
        candidates.review(input, keys)
    }
}

impl RegistrationCandidates {
    pub(crate) fn record_registration(
        &mut self,
        payload: &ProviderRegistrationPayload,
        pending_only: bool,
    ) {
        if let Some(shared) = &payload.shared_collateral
            && !shared.shares.is_empty()
        {
            self.owners
                .extend(shared.shares.iter().map(|share| share.owner_key_hash));
        } else {
            self.owners.insert(payload.owner_key_hash);
        }
        // Confirmed registrations can since have changed operator and service. Use their
        // current SML fields; only outstanding registrations contribute fields from history.
        if pending_only {
            self.nodes.push(RegistryFields {
                service_address: payload.service_address.primary_service_address(),
                has_extended_net_info: matches!(
                    payload.service_address,
                    MasternodeNetInfo::Extended(_)
                ),
                operator_public_key: payload.operator_public_key.to_bytes(),
                operator_scheme: Some(if payload.version == 1 {
                    BlsScheme::Legacy
                } else {
                    BlsScheme::Modern
                }),
                voting_key_id: payload.voting_key_hash.to_byte_array(),
                platform_node_id: payload.platform_node_id.map(|id| id.to_byte_array()),
            });
        }
    }

    fn review(
        self,
        input: RegistrationInput,
        keys: RegistrationKeys,
    ) -> Result<RegistrationSummary, RegistrationSummaryError> {
        let prepared = self
            .outputs
            .get(&input.collateral)
            .ok_or(RegistrationError::Collateral(CollateralError::Unavailable))?;
        let fields = RegistrationFields::from_keys(
            input.wallet_id,
            prepared.script.clone(),
            &keys,
            input.payout.clone(),
            input.operator_reward,
            input.service,
            input.platform_ports,
        )?;
        if fields.validate(prepared)? != input.kind {
            return Err(RegistrationError::InvalidService.into());
        }
        if self.owners.contains(&keys.owner) {
            return Err(RegistrationSummaryError::OwnerInUse);
        }
        let voting_key_id = keys.voting.to_byte_array();
        let platform_id = keys.platform_node_id().map(|id| id.to_byte_array());
        let basic = keys.operator.to_bytes();
        let legacy = BLSPublicKey::from(
            keys.operator
                .as_scheme(BlsScheme::Modern)
                .reencode(BlsScheme::Legacy)
                .map_err(|_| RegistrationError::InvalidKeys)?,
        )
        .to_bytes();
        let mut partial_service_list = false;
        for node in self.nodes {
            partial_service_list |= node.has_extended_net_info || node.service_address.is_none();
            let raw = node.operator_public_key;
            match node.operator_scheme {
                Some(BlsScheme::Modern) if raw == basic => {
                    return Err(RegistrationSummaryError::OperatorInUse);
                }
                Some(BlsScheme::Legacy) if raw == legacy => {
                    return Err(RegistrationSummaryError::OperatorInUse);
                }
                None if raw == basic || raw == legacy => {
                    return Err(RegistrationSummaryError::OperatorEncodingConflict);
                }
                _ => {}
            }
            if node.voting_key_id == voting_key_id {
                return Err(RegistrationSummaryError::VotingKeyInUse);
            }
            if node.service_address.is_some_and(|addr| {
                addr.port() == input.service.port()
                    && addr.ip().to_canonical() == std::net::IpAddr::V4(*input.service.ip())
            }) {
                return Err(RegistrationSummaryError::ServiceInUse);
            }
            if platform_id.is_some() && node.platform_node_id == platform_id {
                return Err(RegistrationSummaryError::PlatformIdInUse);
            }
        }
        Ok(RegistrationSummary {
            input,
            keys,
            checked_height: self.height,
            collateral_amount: prepared.amount,
            partial_service_list,
        })
    }
}

#[cfg(test)]
mod tests;

use super::{CollateralError, PreparedCollateral, collateral_amount};
use evolite_api::MasternodeKind;
use key_wallet::dashcore::blockdata::transaction::special_transaction::provider_registration::{
    ProviderMasternodeType, ProviderRegistrationPayload,
};
use key_wallet::dashcore::sign_message::{from_base64, is_signed_by_address, signed_msg_hash};
use key_wallet::dashcore::sml::masternode_list_entry::MasternodeNetInfo;
use key_wallet::dashcore::{
    Address, Network, OutPoint, PubkeyHash, ScriptBuf, Transaction,
    bls_sig_utils::{BLSPublicKey, BlsScheme},
    platform_node_id::PlatformNodeId,
};
use key_wallet::wallet::managed_wallet_info::ManagedWalletInfo;
use std::{collections::BTreeSet, net::SocketAddrV4};

#[cfg(test)]
mod tests;

#[derive(Clone)]
pub(super) struct EvoService {
    pub node_id: PlatformNodeId,
    pub p2p_port: u16,
    pub http_port: u16,
}

/// Public fields of a single-payout IPv4 registration. The wallet derives the keys separately.
#[derive(Clone)]
pub struct RegistrationFields {
    pub(super) wallet_id: [u8; 32],
    pub(super) collateral_script: ScriptBuf,
    pub(super) owner: PubkeyHash,
    pub(super) voting: PubkeyHash,
    pub(super) operator: BLSPublicKey,
    pub(super) operator_reward: u16,
    pub(super) payout: Address,
    pub(super) service: SocketAddrV4,
    pub(super) platform: Option<EvoService>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RegistrationError {
    Collateral(CollateralError),
    InvalidFeeInputs,
    InvalidKeys,
    InvalidPayout,
    InvalidService,
    InvalidCollateralSignature,
    WrongNetwork,
    WrongWallet,
    NoFreshAddress,
    AddressNotSaved,
    WrongCollateralAmount,
}

impl PreparedCollateral {
    /// Verify the wallet signer's compact message signature before attaching it to a v2 payload.
    pub fn with_testnet_signature(
        &self,
        mut payload: ProviderRegistrationPayload,
        signature_base64: &str,
    ) -> Result<ProviderRegistrationPayload, RegistrationError> {
        let invalid = RegistrationError::InvalidCollateralSignature;
        if payload.version != 2
            || payload.collateral_outpoint != self.outpoint
            || !payload.signature.is_empty()
            || !matches!(payload.service_address, MasternodeNetInfo::Legacy(_))
        {
            return Err(invalid);
        }
        let address = Address::from_script(&self.script, Network::Testnet).map_err(|_| invalid)?;
        let message = payload
            .payload_collateral_string(Network::Testnet)
            .map_err(|_| invalid)?;
        let signature = from_base64(signature_base64).map_err(|_| invalid)?;
        if !is_signed_by_address(&signature, &address, signed_msg_hash(&message))
            .map_err(|_| invalid)?
        {
            return Err(invalid);
        }
        payload.signature = signature.as_bytes().to_vec();
        Ok(payload)
    }
}

impl RegistrationFields {
    pub(super) fn from_keys(
        wallet_id: [u8; 32],
        collateral_script: ScriptBuf,
        keys: &super::RegistrationKeys,
        payout: Address,
        operator_reward: u16,
        service: SocketAddrV4,
        platform_ports: Option<(u16, u16)>,
    ) -> Result<Self, RegistrationError> {
        Self::from_keys_with_operator(
            wallet_id,
            collateral_script,
            keys,
            payout,
            operator_reward,
            service,
            platform_ports,
            None,
        )
    }

    #[allow(clippy::too_many_arguments, reason = "one explicit payload field per argument")]
    pub(super) fn from_keys_with_operator(
        wallet_id: [u8; 32],
        collateral_script: ScriptBuf,
        keys: &super::RegistrationKeys,
        payout: Address,
        operator_reward: u16,
        service: SocketAddrV4,
        platform_ports: Option<(u16, u16)>,
        operator: Option<BLSPublicKey>,
    ) -> Result<Self, RegistrationError> {
        let platform = match (keys.platform_node_id(), platform_ports) {
            (Some(node_id), Some((p2p_port, http_port))) => Some(EvoService {
                node_id,
                p2p_port,
                http_port,
            }),
            (None, None) => None,
            _ => return Err(RegistrationError::InvalidService),
        };
        Ok(Self {
            wallet_id,
            collateral_script,
            owner: keys.owner,
            voting: keys.voting,
            operator: operator.unwrap_or(keys.operator),
            payout,
            operator_reward,
            service,
            platform,
        })
    }

    /// Build the payload for a transaction whose inputs are already frozen in `fee_plan`.
    /// The caller has checked the collateral and the registry before.
    pub fn payload_for_plan(
        &self,
        prepared: &PreparedCollateral,
        fee_plan: &Transaction,
    ) -> Result<ProviderRegistrationPayload, RegistrationError> {
        self.payload(prepared, fee_plan)
    }

    /// The payload of an internal collateral output of `fee_plan`.
    pub fn internal_payload_for_plan(
        &self,
        prepared: &PreparedCollateral,
        fee_plan: &Transaction,
    ) -> Result<ProviderRegistrationPayload, RegistrationError> {
        self.payload(prepared, fee_plan)
    }

    /// Rebuild the external-collateral payload from the current wallet and the frozen fee plan.
    /// The caller checks activation, the verified list and the canonical preview before signing.
    pub fn unsigned_testnet_payload(
        &self,
        prepared: &PreparedCollateral,
        wallet: &ManagedWalletInfo,
        checked_height: u32,
        claimed: &BTreeSet<OutPoint>,
        fee_plan: &Transaction,
    ) -> Result<ProviderRegistrationPayload, RegistrationError> {
        if wallet.network() != Network::Testnet {
            return Err(RegistrationError::WrongNetwork);
        }
        prepared
            .confirmed_outpoint(wallet, checked_height, claimed)
            .map_err(RegistrationError::Collateral)?;
        self.payload(prepared, fee_plan)
    }

    fn payload(
        &self,
        prepared: &PreparedCollateral,
        fee_plan: &Transaction,
    ) -> Result<ProviderRegistrationPayload, RegistrationError> {
        let kind = self.validate(prepared)?;
        let mut fee_inputs = BTreeSet::new();
        if fee_plan.version != 3
            || fee_plan.input.is_empty()
            || fee_plan.input.iter().any(|i| {
                i.previous_output.is_null()
                    || i.previous_output == prepared.outpoint
                    || !fee_inputs.insert(i.previous_output)
            })
        {
            return Err(RegistrationError::InvalidFeeInputs);
        }
        let node_type = match kind {
            MasternodeKind::Regular => ProviderMasternodeType::Regular,
            MasternodeKind::Evonode => ProviderMasternodeType::HighPerformance,
        };
        Ok(ProviderRegistrationPayload::new(
            node_type,
            0,
            prepared.outpoint,
            self.service.into(),
            self.owner,
            self.operator,
            self.voting,
            self.operator_reward,
            self.payout.script_pubkey(),
            fee_plan.hash_inputs(),
            Vec::new(),
            self.platform.as_ref().map(|p| p.node_id),
            self.platform.as_ref().map(|p| p.p2p_port),
            self.platform.as_ref().map(|p| p.http_port),
        ))
    }

    pub(super) fn validate(
        &self,
        prepared: &PreparedCollateral,
    ) -> Result<MasternodeKind, RegistrationError> {
        if self.wallet_id != prepared.wallet_id || self.collateral_script != prepared.script {
            return Err(RegistrationError::Collateral(CollateralError::Unavailable));
        }
        let kind = if self.platform.is_some() {
            MasternodeKind::Evonode
        } else {
            MasternodeKind::Regular
        };
        if prepared.amount != collateral_amount(kind) {
            return Err(RegistrationError::WrongCollateralAmount);
        }
        let owner_script = ScriptBuf::new_p2pkh(&self.owner);
        let voting_script = ScriptBuf::new_p2pkh(&self.voting);
        let payout_script = self.payout.script_pubkey();
        if self.owner == PubkeyHash::all_zeros()
            || self.voting == PubkeyHash::all_zeros()
            || self.operator.to_bytes()[0] & 0x40 != 0 // IETF point at infinity
            || self.operator.as_scheme(BlsScheme::Modern).canonicalize().is_err()
            || prepared.script == owner_script
            || prepared.script == voting_script
        {
            return Err(RegistrationError::InvalidKeys);
        }
        if self.operator_reward > 10_000
            || self.payout.address_type().is_none()
            || payout_script == owner_script
            || payout_script == voting_script
            || !self
                .payout
                .as_unchecked()
                .is_valid_for_network(Network::Testnet)
        {
            return Err(RegistrationError::InvalidPayout);
        }
        let port = self.service.port();
        let ip = self.service.ip();
        if port == 0
            || port == 9999
            || ip.is_private()
            || ip.is_loopback()
            || ip.is_link_local()
            || ip.is_documentation()
            || ip.is_broadcast()
            || matches!(
                ip.octets(),
                [0, ..] | [100, 64..=127, ..] | [198, 18..=19, ..]
            )
        {
            return Err(RegistrationError::InvalidService);
        }
        if let Some(platform) = &self.platform
            && (platform.node_id.to_byte_array() == [0; 20]
                || matches!(platform.p2p_port, 0 | 9999)
                || matches!(platform.http_port, 0 | 9999)
                || platform.p2p_port == platform.http_port
                || port == platform.p2p_port
                || port == platform.http_port)
        {
            return Err(RegistrationError::InvalidService);
        }
        Ok(kind)
    }
}

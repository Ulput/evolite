//! Read-only review of the public fields for an already selected testnet output.

use super::{
    CollateralError, CollateralLookupError, PreparedCollateral, RegistrationError,
    RegistrationFields, RegistrationKeys,
};
use crate::chain::Chain;
use evolite_api::MasternodeKind;
use key_wallet::dashcore::{Address, Network, OutPoint, PubkeyHash};
use platform_wallet::{PlatformWallet, masternode::MasternodeListSummary};
use std::{
    collections::{BTreeMap, BTreeSet},
    net::SocketAddrV4,
    sync::Arc,
};

pub(crate) struct RegistrationCandidates {
    pub height: u32,
    pub outputs: BTreeMap<OutPoint, PreparedCollateral>,
    pub nodes: Vec<MasternodeListSummary>,
    pub owners: BTreeSet<PubkeyHash>,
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
    OperatorInUse,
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
        let platform_id = keys.platform_node_id().map(|id| id.to_byte_array());
        let mut partial_service_list = false;
        for node in self.nodes {
            partial_service_list |= node.has_extended_net_info || node.service_address.is_none();
            if node.operator_public_key == keys.operator.to_bytes() {
                return Err(RegistrationSummaryError::OperatorInUse);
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
mod tests {
    use super::*;
    use key_wallet::dashcore::{ScriptBuf, Txid, address::Payload};

    fn fixture(
        kind: MasternodeKind,
    ) -> (RegistrationCandidates, RegistrationInput, RegistrationKeys) {
        let wallet = crate::keys_from(&[19; 64]).unwrap();
        let keys = RegistrationKeys::from_wallet(&wallet, kind, 7).unwrap();
        let outpoint = OutPoint {
            txid: Txid::from_byte_array([3; 32]),
            vout: 2,
        };
        let input = RegistrationInput {
            wallet_id: wallet.compute_wallet_id(),
            kind,
            collateral: outpoint,
            provider_index: 7,
            service: "1.2.3.4:19999".parse().unwrap(),
            platform_ports: (kind == MasternodeKind::Evonode).then_some((26656, 443)),
            payout: Address::new(
                Network::Testnet,
                Payload::PubkeyHash(PubkeyHash::from_byte_array([5; 20])),
            ),
            operator_reward: 250,
        };
        let prepared = PreparedCollateral {
            wallet_id: input.wallet_id,
            outpoint,
            script: ScriptBuf::new_p2pkh(&PubkeyHash::from_byte_array([6; 20])),
            amount: super::super::collateral_amount(kind),
        };
        let candidates = RegistrationCandidates {
            height: 11,
            outputs: BTreeMap::from([(outpoint, prepared)]),
            nodes: Vec::new(),
            owners: BTreeSet::new(),
        };
        (candidates, input, keys)
    }

    fn node() -> MasternodeListSummary {
        MasternodeListSummary {
            pro_tx_hash: [1; 32],
            service_address: None,
            platform_http_port: None,
            operator_public_key: [0; 48],
            voting_key_id: [0; 20],
            platform_node_id: None,
            is_valid: false,
            is_evonode: false,
            has_extended_net_info: true,
        }
    }

    #[test]
    fn registration_summary_uses_selected_output_and_public_roles_without_a_fee_plan() {
        for kind in [MasternodeKind::Regular, MasternodeKind::Evonode] {
            let (mut candidates, input, keys) = fixture(kind);
            candidates.nodes.push(node());
            let expected = input.clone();
            let review = candidates.review(input, keys.clone()).unwrap();
            assert_eq!(review.input(), &expected);
            assert_eq!(review.keys(), &keys);
            assert_eq!(
                review.keys().platform_node_id().is_some(),
                kind == MasternodeKind::Evonode
            );
            assert_eq!(
                review.collateral_amount(),
                super::super::collateral_amount(kind)
            );
            assert_eq!(review.checked_height(), 11);
            assert!(review.has_unchecked_service_addresses());
        }
    }

    #[test]
    fn registration_summary_rechecks_collateral_service_and_payout_before_any_fee_plan() {
        let (c, mut i, keys) = fixture(MasternodeKind::Regular);
        i.collateral.vout += 1;
        assert_eq!(
            c.review(i, keys).unwrap_err(),
            RegistrationError::Collateral(CollateralError::Unavailable).into()
        );
        let (c, mut i, keys) = fixture(MasternodeKind::Regular);
        i.platform_ports = Some((26656, 443));
        assert_eq!(
            c.review(i, keys).unwrap_err(),
            RegistrationError::InvalidService.into()
        );
        let (c, mut i, keys) = fixture(MasternodeKind::Evonode);
        i.platform_ports = Some((443, 443));
        assert_eq!(
            c.review(i, keys).unwrap_err(),
            RegistrationError::InvalidService.into()
        );
        let (c, mut i, keys) = fixture(MasternodeKind::Regular);
        i.operator_reward = 10_001;
        assert_eq!(
            c.review(i, keys).unwrap_err(),
            RegistrationError::InvalidPayout.into()
        );
    }

    #[test]
    fn registration_summary_refuses_proven_registry_conflicts() {
        let (mut c, i, keys) = fixture(MasternodeKind::Regular);
        c.owners.insert(keys.owner);
        assert_eq!(
            c.review(i, keys).unwrap_err(),
            RegistrationSummaryError::OwnerInUse
        );
        let (mut c, i, keys) = fixture(MasternodeKind::Regular);
        c.nodes.push(MasternodeListSummary {
            operator_public_key: keys.operator.to_bytes(),
            ..node()
        });
        assert_eq!(
            c.review(i, keys).unwrap_err(),
            RegistrationSummaryError::OperatorInUse
        );
        let (mut c, i, keys) = fixture(MasternodeKind::Regular);
        c.nodes.push(MasternodeListSummary {
            service_address: Some("[::ffff:1.2.3.4]:19999".parse().unwrap()),
            ..node()
        });
        assert_eq!(
            c.review(i, keys).unwrap_err(),
            RegistrationSummaryError::ServiceInUse
        );
        let (mut c, i, keys) = fixture(MasternodeKind::Evonode);
        c.nodes.push(MasternodeListSummary {
            platform_node_id: keys.platform_node_id().map(|id| id.to_byte_array()),
            ..node()
        });
        assert_eq!(
            c.review(i, keys).unwrap_err(),
            RegistrationSummaryError::PlatformIdInUse
        );
    }
}

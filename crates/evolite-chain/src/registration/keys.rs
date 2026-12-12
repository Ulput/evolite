use super::RegistrationError;
use evolite_api::MasternodeKind;
use key_wallet::account::{AccountType, EdDSAAccount, derivation::AccountDerivation};
use key_wallet::dashcore::{
    Network, PubkeyHash, bls_sig_utils::BLSPublicKey, eddsa::EddsaSecretKey, hashes::Hash,
    platform_node_id::PlatformNodeId,
};
use key_wallet::managed_account::address_pool::AddressPoolType;

/// Public registration roles derived from the unlocked wallet at one DIP-9 index.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RegistrationKeys {
    pub owner: PubkeyHash,
    pub voting: PubkeyHash,
    pub operator: BLSPublicKey,
    pub platform_public_key: Option<[u8; 32]>,
}

impl RegistrationKeys {
    pub fn platform_node_id(&self) -> Option<PlatformNodeId> {
        self.platform_public_key
            .as_ref()
            .map(PlatformNodeId::from_ed25519_public_key)
    }

    pub fn from_wallet(
        wallet: &key_wallet::Wallet,
        kind: MasternodeKind,
        index: u32,
    ) -> Result<Self, RegistrationError> {
        if wallet.network != Network::Testnet {
            return Err(RegistrationError::WrongNetwork);
        }
        if index >= 1 << 31 || !wallet.has_seed() {
            return Err(RegistrationError::InvalidKeys);
        }

        let role_hash = |role| -> Result<PubkeyHash, RegistrationError> {
            let account = wallet
                .accounts
                .account_of_type(role)
                .ok_or(RegistrationError::InvalidKeys)?;
            let public = account
                .derive_public_key_at(AddressPoolType::Absent, index, None)
                .map_err(|_| RegistrationError::InvalidKeys)?;
            Ok(PubkeyHash::hash(&public.to_bytes()))
        };
        let owner = role_hash(AccountType::ProviderOwnerKeys)?;
        let voting = role_hash(AccountType::ProviderVotingKeys)?;
        let operator = wallet
            .accounts
            .bls_account_of_type(AccountType::ProviderOperatorKeys)
            .ok_or(RegistrationError::InvalidKeys)?
            .operator_public_key_at(index)
            .map_err(|_| RegistrationError::InvalidKeys)?;
        let platform_public_key = match kind {
            MasternodeKind::Regular => None,
            MasternodeKind::Evonode => {
                let seed = wallet
                    .wallet_seed_bytes()
                    .ok_or(RegistrationError::InvalidKeys)?;
                let secret =
                    EdDSAAccount::platform_node_key_at(seed.as_ref(), wallet.network, index)
                        .map_err(|_| RegistrationError::InvalidKeys)?;
                let public = EddsaSecretKey::from(&secret).public_key().to_bytes();
                Some(public)
            }
        };
        Ok(Self {
            owner,
            voting,
            operator: BLSPublicKey::from_bytes(operator.to_bytes()),
            platform_public_key,
        })
    }
}

use super::{
    CollateralError, PreparedCollateral, RegistrationError, RegistrationFields, RegistrationKeys,
};
use crate::chain::Chain;
use evolite_api::MasternodeKind;
use key_wallet::dashcore::{Address, Network, Transaction};
use platform_wallet::PlatformWallet;
use std::sync::{Arc, Weak};

#[cfg(test)]
mod tests;

/// One wizard instance. Cancellation drops its public plan but never reissues the address.
#[derive(Default)]
pub struct RegistrationSession {
    draft: Option<RegistrationDraft>,
    pending: Option<crate::chain::PendingAddressWrite>,
}

pub struct RegistrationDraft {
    wallet_id: [u8; 32],
    wallet: Weak<PlatformWallet>,
    kind: MasternodeKind,
    provider_index: u32,
    destination: Address,
    payout: Address,
    receive_index: u32,
    keys: RegistrationKeys,
}

impl RegistrationSession {
    pub fn cancel(&mut self) {
        self.draft = None;
        self.pending = None;
    }

    pub async fn prepare(
        &mut self,
        chain: &Chain,
        wallet: &PlatformWallet,
        unlocked: &key_wallet::Wallet,
        kind: MasternodeKind,
        provider_index: u32,
    ) -> Result<&RegistrationDraft, RegistrationError> {
        let id = wallet.wallet_id();
        if wallet.network() != Network::Testnet || unlocked.network != Network::Testnet {
            self.cancel();
            return Err(RegistrationError::WrongNetwork);
        }
        if !unlocked.has_seed() || id != unlocked.compute_wallet_id() {
            self.cancel();
            return Err(RegistrationError::WrongWallet);
        }
        let current = chain.wallet(&id).await;
        let Some(current) =
            current.filter(|w| Arc::ptr_eq(w.wallet_manager(), wallet.wallet_manager()))
        else {
            self.cancel();
            return Err(RegistrationError::WrongWallet);
        };
        if !self.draft.as_ref().is_some_and(|draft| {
            draft.matches_wallet(wallet)
                && draft.kind == kind
                && draft.provider_index == provider_index
        }) {
            self.cancel();
            let keys = RegistrationKeys::from_wallet(unlocked, kind, provider_index)?;
            let (destination, payout, receive_index, pending) =
                chain.issue_registration_address(wallet).await?;
            self.pending = Some(pending);
            self.draft = Some(RegistrationDraft {
                wallet_id: id,
                wallet: Arc::downgrade(&current),
                kind,
                provider_index,
                destination,
                payout,
                receive_index,
                keys,
            });
        }
        if let Some(pending) = &self.pending {
            pending.save().await?;
            self.pending = None;
        }
        self.draft.as_ref().ok_or(RegistrationError::NoFreshAddress)
    }
}

impl RegistrationDraft {
    fn matches_wallet(&self, wallet: &PlatformWallet) -> bool {
        self.wallet_id == wallet.wallet_id()
            && self
                .wallet
                .upgrade()
                .is_some_and(|w| Arc::ptr_eq(w.wallet_manager(), wallet.wallet_manager()))
    }

    /// The public fields displayed in the wizard, all from one provider index.
    pub fn keys(&self) -> &RegistrationKeys {
        &self.keys
    }

    pub fn provider_index(&self) -> u32 {
        self.provider_index
    }

    pub fn receive_index(&self) -> u32 {
        self.receive_index
    }

    pub fn kind(&self) -> MasternodeKind {
        self.kind
    }

    pub fn destination(&self) -> &Address {
        &self.destination
    }

    pub fn payout(&self) -> &Address {
        &self.payout
    }

    pub fn wallet_id(&self) -> [u8; 32] {
        self.wallet_id
    }

    /// Whether `wallet` is still the one this draft was made for.
    pub fn belongs_to(&self, wallet: &PlatformWallet) -> bool {
        self.matches_wallet(wallet)
    }

    /// Combine the user-entered service and payout with this draft's wallet roles.
    pub fn fields(
        &self,
        payout: Address,
        operator_reward: u16,
        service: std::net::SocketAddrV4,
        platform_ports: Option<(u16, u16)>,
    ) -> Result<RegistrationFields, RegistrationError> {
        self.fields_with_operator(payout, operator_reward, service, platform_ports, None)
    }

    /// [`Self::fields`] with a separate public operator key instead of the phrase's key.
    #[allow(clippy::too_many_arguments, reason = "one argument per field")]
    pub fn fields_with_operator(
        &self,
        payout: Address,
        operator_reward: u16,
        service: std::net::SocketAddrV4,
        platform_ports: Option<(u16, u16)>,
        operator: Option<key_wallet::dashcore::bls_sig_utils::BLSPublicKey>,
    ) -> Result<RegistrationFields, RegistrationError> {
        self.fields_with_operator_and_collateral(
            self.destination.script_pubkey(),
            payout,
            operator_reward,
            service,
            platform_ports,
            operator,
        )
    }

    /// [`Self::fields_with_operator`] with the collateral script chosen by the caller (an
    /// existing coin or a transfer address saved before a lock, restart or new draft).
    #[allow(clippy::too_many_arguments, reason = "one argument per field")]
    pub fn fields_with_operator_and_collateral(
        &self,
        collateral_script: key_wallet::dashcore::ScriptBuf,
        payout: Address,
        operator_reward: u16,
        service: std::net::SocketAddrV4,
        platform_ports: Option<(u16, u16)>,
        operator: Option<key_wallet::dashcore::bls_sig_utils::BLSPublicKey>,
    ) -> Result<RegistrationFields, RegistrationError> {
        RegistrationFields::from_keys_with_operator(
            self.wallet_id,
            collateral_script,
            &self.keys,
            payout,
            operator_reward,
            service,
            platform_ports,
            operator,
        )
    }

    /// Recheck the active wallet before creating the payment to this BIP44 destination.
    pub fn funding_target(
        &self,
        wallet: &PlatformWallet,
    ) -> Result<(&Address, u64), RegistrationError> {
        if wallet.network() != Network::Testnet || !self.matches_wallet(wallet) {
            return Err(RegistrationError::WrongWallet);
        }
        Ok((&self.destination, super::collateral_amount(self.kind)))
    }

    pub fn collateral_from_payment(
        &self,
        wallet: &PlatformWallet,
        payment: &Transaction,
    ) -> Result<PreparedCollateral, CollateralError> {
        let (destination, _) = self
            .funding_target(wallet)
            .map_err(|_| CollateralError::WrongWallet)?;
        PreparedCollateral::from_payment(self.wallet_id, self.kind, destination, payment)
    }

    /// Locate the payment output at `destination`, for a transfer whose address was saved before
    /// a lock, restart or new draft.
    pub fn collateral_from_payment_at(
        &self,
        wallet: &PlatformWallet,
        destination: &Address,
        payment: &Transaction,
    ) -> Result<PreparedCollateral, CollateralError> {
        self.funding_target(wallet)
            .map_err(|_| CollateralError::WrongWallet)?;
        PreparedCollateral::from_payment(self.wallet_id, self.kind, destination, payment)
    }
}

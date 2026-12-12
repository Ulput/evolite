use super::{
    CollateralError, PreparedCollateral, RegistrationError, RegistrationFields, RegistrationKeys,
    payload::EvoService,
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
            let (destination, receive_index, pending) =
                chain.issue_registration_address(wallet).await?;
            self.pending = Some(pending);
            self.draft = Some(RegistrationDraft {
                wallet_id: id,
                wallet: Arc::downgrade(&current),
                kind,
                provider_index,
                destination,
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

    /// Combine the user-entered service and payout with this draft's wallet roles.
    pub fn fields(
        &self,
        payout: Address,
        operator_reward: u16,
        service: std::net::SocketAddrV4,
        platform_ports: Option<(u16, u16)>,
    ) -> Result<RegistrationFields, RegistrationError> {
        let platform = match (self.keys.platform_node_id(), platform_ports) {
            (Some(node_id), Some((p2p_port, http_port))) => Some(EvoService {
                node_id,
                p2p_port,
                http_port,
            }),
            (None, None) => None,
            _ => return Err(RegistrationError::InvalidService),
        };
        Ok(RegistrationFields {
            wallet_id: self.wallet_id,
            collateral_script: self.destination.script_pubkey(),
            owner: self.keys.owner,
            voting: self.keys.voting,
            operator: self.keys.operator,
            payout,
            operator_reward,
            service,
            platform,
        })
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
}

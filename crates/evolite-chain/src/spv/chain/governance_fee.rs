//! Inputs of signed proposal payments are unavailable even before their first relay.

use super::Chain;
use crate::governance::proposal_fee::{Reserve, saved_reserve};
use key_wallet::dashcore::{Network, OutPoint};
use key_wallet::managed_account::managed_account_trait::ManagedAccountTrait;
use key_wallet::wallet::managed_wallet_info::ManagedWalletInfo;
use key_wallet::{AddressInfo, ManagedAccountType};
use platform_wallet::{PlatformWallet, changeset::AccountAddressPoolEntry};
use std::collections::HashSet;
use std::path::Path;

impl Chain {
    pub(super) fn load_proposal_reserve(&self, directory: Option<&Path>) {
        if crate::network::dash() == Network::Testnet {
            self.refresh_proposal_reserve(directory.and_then(saved_reserve));
        }
    }

    pub(crate) fn refresh_proposal_reserve(&self, reserve: Option<Reserve>) {
        let inputs = reserve.and_then(|(inputs, addresses)| {
            *self.proposal_change.write().ok()? = addresses;
            Some(inputs)
        });
        self.set_proposal_reserve(inputs);
    }

    /// The wallet pool and the proposal journal have different lifetimes. Save the
    /// public derivation before signing, including addresses past the initial gap.
    pub(crate) async fn persist_proposal_change(
        &self,
        info: &ManagedWalletInfo,
        entry: AddressInfo,
    ) -> bool {
        let Some(store) = self.persister.lock().ok().and_then(|p| p.clone()) else {
            return false;
        };
        let Some(account) = info.accounts.standard_bip44_accounts.get(&0) else {
            return false;
        };
        let kind = account.keys().managed_account_type();
        let ManagedAccountType::Standard {
            internal_addresses, ..
        } = kind
        else {
            return false;
        };
        let row = AccountAddressPoolEntry {
            account_type: kind.to_account_type(),
            pool_type: internal_addresses.pool_type,
            addresses: vec![entry],
        };
        super::registration::write_pool_snapshot(store, info.wallet_id, vec![row])
            .await
            .is_ok()
    }

    pub(super) async fn hold_proposal_change(&self, wallet: &PlatformWallet) {
        if wallet.network() != Network::Testnet {
            return;
        }
        let Some(addresses) = self.proposal_change.read().ok().map(|a| a.clone()) else {
            self.set_proposal_reserve(None);
            return;
        };
        if !addresses.is_empty() {
            self.hold_change_addresses(wallet, &addresses).await;
        }
    }

    /// Refresh under the spend queue, after committing or rolling back the journal.
    /// An unreadable journal protects every coin until it can be read again.
    pub(crate) fn set_proposal_reserve(&self, inputs: Option<HashSet<OutPoint>>) {
        if let Ok(mut held) = self.proposal_reserve.write() {
            *held = inputs;
        }
    }

    pub(crate) fn hold_proposal_inputs(&self, inputs: &[OutPoint]) -> bool {
        let Ok(mut guard) = self.proposal_reserve.write() else {
            return false;
        };
        let Some(held) = guard.as_mut() else {
            return false;
        };
        if inputs.is_empty() || inputs.iter().any(|point| held.contains(point)) {
            return false;
        }
        held.extend(inputs);
        true
    }
}

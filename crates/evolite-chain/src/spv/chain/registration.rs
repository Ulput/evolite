use super::{Chain, SqlitePersister};
use crate::registration::RegistrationError;
use key_wallet::{
    Address, KeySource, ManagedAccountType, Network, Wallet,
    gap_limit::DEFAULT_EXTERNAL_GAP_LIMIT,
    managed_account::managed_account_trait::ManagedAccountTrait,
    wallet::managed_wallet_info::{ManagedWalletInfo, wallet_info_interface::WalletInfoInterface},
};
use platform_wallet::{
    PlatformWallet,
    changeset::{AccountAddressPoolEntry, PlatformWalletChangeSet, PlatformWalletPersistence},
};
use std::{collections::BTreeSet, sync::Arc};

pub(super) async fn write_pool_snapshot(
    store: Arc<crate::store::Store<SqlitePersister>>,
    wallet_id: [u8; 32],
    pools: Vec<AccountAddressPoolEntry>,
) -> Result<(), String> {
    let changeset = PlatformWalletChangeSet {
        account_address_pools: pools,
        ..Default::default()
    };
    tokio::task::spawn_blocking(move || {
        store
            .store(wallet_id, changeset)
            .map_err(|e| format!("{e:?}"))
    })
    .await
    .map_err(|e| e.to_string())?
}

impl Chain {
    pub(crate) async fn issue_registration_address(
        &self,
        wallet: &PlatformWallet,
    ) -> Result<(Address, u32), RegistrationError> {
        let store = self
            .persister
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
            .ok_or(RegistrationError::AddressNotSaved)?;
        let (issued, pools) = {
            let mut manager = wallet.wallet_manager().write().await;
            let (held, info) = manager
                .get_wallet_and_info_mut(&wallet.wallet_id())
                .ok_or(RegistrationError::WrongWallet)?;
            let issued = issue(held, &mut info.core_wallet)?;
            (issued, crate::convert::pool_entries(&info.core_wallet))
        };
        if pools.is_empty() {
            return Err(RegistrationError::AddressNotSaved);
        }
        write_pool_snapshot(store, wallet.wallet_id(), pools)
            .await
            .map_err(|_| RegistrationError::AddressNotSaved)?;
        Ok(issued)
    }
}

fn issue(
    wallet: &Wallet,
    info: &mut ManagedWalletInfo,
) -> Result<(Address, u32), RegistrationError> {
    if wallet.network != Network::Testnet || info.network() != Network::Testnet {
        return Err(RegistrationError::WrongNetwork);
    }
    if wallet.compute_wallet_id() != info.wallet_id {
        return Err(RegistrationError::WrongWallet);
    }
    let xpub = wallet
        .accounts
        .standard_bip44_accounts
        .get(&0)
        .ok_or(RegistrationError::NoFreshAddress)?
        .account_xpub;
    let account = info
        .accounts_mut()
        .standard_bip44_accounts
        .get_mut(&0)
        .ok_or(RegistrationError::NoFreshAddress)?;
    let ManagedAccountType::Standard {
        external_addresses: pool,
        ..
    } = account.keys().managed_account_type()
    else {
        return Err(RegistrationError::NoFreshAddress);
    };
    let gap = pool.gap_limit.min(DEFAULT_EXTERNAL_GAP_LIMIT);
    let observed: BTreeSet<u32> = account
        .transactions()
        .values()
        .filter(|r| r.height().is_some_and(|h| h > 0))
        .flat_map(|r| r.transaction.output.iter())
        .chain(
            account
                .utxos
                .values()
                .filter(|u| u.is_confirmed && u.height > 0)
                .map(|u| &u.txout),
        )
        .filter_map(|output| pool.script_pubkey_index(&output.script_pubkey))
        .collect();
    // On a seed-only restore an issued address extends the scan only after it has a payment.
    let mut limit = gap;
    for index in observed {
        if index >= limit {
            break;
        }
        limit = index.saturating_add(1).saturating_add(gap);
    }
    let keys = account.keys_mut();
    let ManagedAccountType::Standard {
        external_addresses: pool,
        ..
    } = keys.managed_account_type_mut()
    else {
        return Err(RegistrationError::NoFreshAddress);
    };
    // The usual receive screen may already have handed out the first available address.
    let (_, entry) = pool
        .next_unused_multiple_with_info(2, &KeySource::Public(xpub), true)
        .into_iter()
        .nth(1)
        .ok_or(RegistrationError::NoFreshAddress)?;
    if entry.index >= limit || !pool.mark_index_used(entry.index) {
        return Err(RegistrationError::NoFreshAddress);
    }
    keys.bump_monitor_revision();
    Ok((entry.address, entry.index))
}

#[cfg(test)]
mod tests {
    use super::*;
    use key_wallet::dashcore::{OutPoint, TxOut, Txid, hashes::Hash};

    #[test]
    fn registration_cancellations_cannot_issue_beyond_the_seed_restore_gap() {
        let mut seed = zeroize::Zeroizing::new([0; 64]);
        getrandom::fill(seed.as_mut_slice()).unwrap();
        let wallet = crate::keys_from(&seed).unwrap();
        let mut info = ManagedWalletInfo::from_wallet(&wallet, 0);
        let keys = info
            .accounts_mut()
            .standard_bip44_accounts
            .get_mut(&0)
            .unwrap()
            .keys_mut();
        let ManagedAccountType::Standard {
            external_addresses, ..
        } = keys.managed_account_type_mut()
        else {
            panic!("expected BIP44 external pool")
        };
        external_addresses.gap_limit = 3;
        let (first, index) = issue(&wallet, &mut info).unwrap();
        assert_eq!(index, 1);
        assert_eq!(issue(&wallet, &mut info).unwrap().1, 2);
        assert_eq!(
            issue(&wallet, &mut info),
            Err(RegistrationError::NoFreshAddress)
        );

        let outpoint = OutPoint::new(Txid::from_byte_array([1; 32]), 0);
        let txout = TxOut {
            value: 1000,
            script_pubkey: first.script_pubkey(),
        };
        let mut coin = key_wallet::Utxo::new(outpoint, txout, first, 0, false);
        coin.is_instantlocked = true;
        info.accounts_mut()
            .standard_bip44_accounts
            .get_mut(&0)
            .unwrap()
            .utxos
            .insert(outpoint, coin);
        assert_eq!(
            issue(&wallet, &mut info),
            Err(RegistrationError::NoFreshAddress)
        );
        let coin = info
            .accounts_mut()
            .standard_bip44_accounts
            .get_mut(&0)
            .unwrap()
            .utxos
            .get_mut(&outpoint)
            .unwrap();
        coin.is_confirmed = true;
        coin.height = 1;
        assert_eq!(issue(&wallet, &mut info).unwrap().1, 3);
    }
}

//! The mixed-coin asset lock, handed to platform-wallet. The transaction and
//! its check are `crate::mixed_lock`; here the credit key, the signature, the registration and
//! the broadcast.
//!
//! The order is the architect's (М-2): the lock is built and signed, registered as tracked
//! (`recover_asset_lock_blocking`) BEFORE it is broadcast, then broadcast; the caller then hands
//! it on with `AssetLockFunding::FromExistingAssetLock`, and platform-wallet waits for its
//! InstantSend or ChainLock proof and resumes it after a cut. A broadcast that definitely did not
//! go is untracked again; one whose outcome is unclear stays.

use super::*;
use key_wallet::Utxo;
use key_wallet::account::AccountType;
use key_wallet::dashcore::Address;
use key_wallet::dashcore::OutPoint;
use key_wallet::managed_account::managed_account_trait::ManagedAccountTrait;
use key_wallet::wallet::managed_wallet_info::asset_lock_builder::AssetLockFundingType;
use key_wallet::wallet::managed_wallet_info::transaction_building::AccountTypePreference;
use platform_wallet::changeset::{
    AccountAddressPoolEntry, AccountRegistrationEntry, AssetLockChangeSet, PlatformWalletChangeSet,
    PlatformWalletPersistence,
};

/// What a mixed-coin lock pays for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MixedLockFor {
    /// A new identity in this DIP-9 slot (path M).
    Identity { slot: u32 },
    /// A top-up of the identity in this slot (UC-7).
    TopUp { slot: u32 },
    /// Shielding into the pool (UC-8).
    Pool,
}

impl MixedLockFor {
    fn funding_type(self) -> AssetLockFundingType {
        match self {
            Self::Identity { .. } => AssetLockFundingType::IdentityRegistration,
            Self::TopUp { .. } => AssetLockFundingType::IdentityTopUp,
            Self::Pool => AssetLockFundingType::AssetLockShieldedAddressTopUp,
        }
    }

    fn identity_index(self) -> u32 {
        match self {
            Self::Identity { slot } | Self::TopUp { slot } => slot,
            Self::Pool => 0,
        }
    }
}

/// A mixed-coin lock that went out.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MixedLock {
    /// The credit output, as platform-wallet tracks it (txid, 0).
    pub out_point: OutPoint,
    /// What the credit output holds, in duffs: the coins less the Core fee.
    pub credit: u64,
    /// The Core fee.
    pub fee: u64,
    /// The broadcast's outcome was proved (`false`: not known — never sent again).
    pub relayed: bool,
}

/// The account (CoinJoin 0) whose coins pay a mixed lock; also the `account_index` a tracked lock
/// funded from it carries.
const COINJOIN_ACCOUNT: u32 = 0;

impl Chain {
    /// Locks exactly `coins` (fully mixed denominations, chosen by the caller)
    /// for `purpose`, registers the lock as tracked and broadcasts it. `Err`: nothing went to the
    /// network, the coins are free and the lock untracked. Runs only inside the job that holds
    /// the identity's or the pool's busy flag: no «Continue» of a lock can run meanwhile, so no
    /// resume of platform-wallet's holds this outpoint while it may be untracked here (the
    /// architect's condition 2).
    pub async fn mixed_lock(
        &self,
        wallet: &PlatformWallet,
        keys: &key_wallet::Wallet,
        coins: &[Utxo],
        purpose: MixedLockFor,
    ) -> Result<MixedLock, String> {
        // No new asset lock while this wallet's funding keys are unchecked.
        self.require_funding_keys(wallet).await?;
        let credit_address = self.take_credit_address(wallet, keys, purpose).await?;
        let script = credit_address.script_pubkey();
        // The same lock built unsigned and checked first (its fee under the ceiling):
        // nothing is signed or reserved for a lock that would be refused.
        let (dry, _, _) = crate::mixed_lock::lock_builder(coins, script.clone())
            .build_unsigned_reserved()
            .map_err(|e| e.to_string())?;
        crate::mixed_lock::check_lock(&dry, coins, &script)?;
        let builder = crate::mixed_lock::lock_builder(coins, script.clone());
        let signed = wallet
            .core()
            .finalize_transaction_with_options(
                builder,
                &[AccountTypePreference::CoinJoin],
                COINJOIN_ACCOUNT,
                keys,
                true,
            )
            .await
            .map_err(|e| e.to_string())?;
        let credit = match crate::mixed_lock::check_lock(signed.transaction(), coins, &script) {
            Ok(credit) => credit,
            Err(why) => {
                // Not sent: the coins it reserved go back at once.
                wallet.core().abandon_transaction(&signed).await;
                return Err(why);
            }
        };
        let tx = signed.transaction().clone();
        let out_point = OutPoint::new(tx.txid(), 0);
        let fee = signed.fee();
        // Tracked before it can be seen anywhere (the architect, М-2). The call blocks on the
        // wallet's lock: off the async workers.
        let manager = wallet.asset_locks().clone();
        let (funding_type, identity_index) = (purpose.funding_type(), purpose.identity_index());
        let registered = tokio::task::spawn_blocking(move || {
            manager.recover_asset_lock_blocking(
                tx,
                credit,
                COINJOIN_ACCOUNT,
                funding_type,
                identity_index,
                out_point,
                None,
            );
        })
        .await;
        if registered.is_err() || !self.tracks_lock(wallet, &out_point).await {
            wallet.core().abandon_transaction(&signed).await;
            return Err("The lock could not be kept before sending: nothing was sent".into());
        }
        // On 5.1: our own send is never expired as a peer's frozen spend.
        self.mark_own(signed.transaction().txid());
        let dispatch = wallet.core().broadcast_finalized_transaction(&signed);
        #[cfg(test)]
        let dispatch = tests::dispatch(wallet, &signed, dispatch);
        match dispatch.await {
            Ok(_) => Ok(MixedLock {
                out_point,
                credit,
                fee,
                relayed: true,
            }),
            Err(platform_wallet::PlatformWalletError::TransactionBroadcastUnconfirmed(_)) => {
                Ok(MixedLock {
                    out_point,
                    credit,
                    fee,
                    relayed: false,
                })
            }
            // Definitely refused by the network: platform-wallet freed the coins.
            Err(e @ platform_wallet::PlatformWalletError::TransactionBroadcast(_)) => {
                self.untrack_unsent_lock(wallet, &out_point).await?;
                Err(e.to_string())
            }
            // Refused before anything was sent (condition 1: the coins freed here too).
            Err(
                e @ (platform_wallet::PlatformWalletError::StaleReservation
                | platform_wallet::PlatformWalletError::InputMidBroadcast { .. }),
            ) => {
                wallet.core().abandon_transaction(&signed).await;
                self.untrack_unsent_lock(wallet, &out_point).await?;
                Err(e.to_string())
            }
            // Anything else may have reached a node: held, never resent.
            Err(_) => Ok(MixedLock {
                out_point,
                credit,
                fee,
                relayed: false,
            }),
        }
    }

    /// Whether platform-wallet tracks the lock `out_point`.
    async fn tracks_lock(&self, wallet: &PlatformWallet, out_point: &OutPoint) -> bool {
        let manager = wallet.wallet_manager().read().await;
        manager
            .get_wallet_info(&wallet.wallet_id())
            .is_some_and(|info| info.tracked_asset_locks.contains_key(out_point))
    }

    /// A lock registered here that definitely did not go: its removal persisted first, then taken
    /// out of the wallet, under one write guard, so nothing resumes or restores it. Left alone if
    /// it moved past what the registration recorded (a proof seen): then it may have gone. Its
    /// credit address stays used (condition 3).
    async fn untrack_unsent_lock(
        &self,
        wallet: &PlatformWallet,
        out_point: &OutPoint,
    ) -> Result<(), String> {
        let store = self
            .persister
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
            .ok_or("The wallet's store is not open")?;
        let mut manager = wallet.wallet_manager().write().await;
        let info = manager
            .get_wallet_info_mut(&wallet.wallet_id())
            .ok_or(tr!("The wallet is not open"))?;
        let unsent = info
            .tracked_asset_locks
            .get(out_point)
            .is_some_and(|lock| lock.proof.is_none());
        if !unsent {
            return Ok(());
        }
        let mut removed = AssetLockChangeSet::default();
        removed.removed.insert(*out_point);
        store
            .store(
                wallet.wallet_id(),
                PlatformWalletChangeSet {
                    asset_locks: Some(removed),
                    ..Default::default()
                },
            )
            .map_err(|e| format!("{e:?}"))?;
        info.tracked_asset_locks.remove(out_point);
        Ok(())
    }

    /// The one-time key a lock for `purpose` credits: the funding account's next unused address,
    /// as platform-wallet takes it (so its resume and its reconstruction find the key the same
    /// way), marked used and its pool persisted before the lock exists. No race: only the job
    /// holding the identity's or the pool's busy flag takes one.
    async fn take_credit_address(
        &self,
        wallet: &PlatformWallet,
        keys: &key_wallet::Wallet,
        purpose: MixedLockFor,
    ) -> Result<Address, String> {
        if let MixedLockFor::TopUp { slot } = purpose {
            self.ensure_topup_account(wallet, keys, slot).await?;
        }
        let (address, kind, pools) = {
            let mut manager = wallet.wallet_manager().write().await;
            let (held, info) = manager
                .get_wallet_mut_and_info_mut(&wallet.wallet_id())
                .ok_or(tr!("The wallet is not open"))?;
            // The credit scripts of every lock platform-wallet tracks. A restart restores the
            // used state of funds accounts only (platform-wallet-storage `rehydrate.rs`), not of
            // these keys accounts: until a sync sees the lock's transaction again, «next unused»
            // could hand out a key a lock already credits. The tracked locks are persisted, so
            // they say which keys are taken.
            let credited: std::collections::BTreeSet<key_wallet::dashcore::ScriptBuf> = info
                .tracked_asset_locks
                .values()
                .filter_map(|lock| match &lock.transaction.special_transaction_payload {
                    Some(key_wallet::dashcore::blockdata::transaction::special_transaction::TransactionPayload::AssetLockPayloadType(p)) => Some(p.credit_outputs.clone()),
                    _ => None,
                })
                .flatten()
                .map(|out| out.script_pubkey)
                .collect();
            let accounts = &mut info.core_wallet.accounts;
            let (xpub, managed, kind) = match purpose {
                MixedLockFor::Identity { .. } => (
                    held.accounts
                        .identity_registration
                        .as_ref()
                        .map(|a| a.account_xpub),
                    accounts.identity_registration.as_mut(),
                    AccountType::IdentityRegistration,
                ),
                MixedLockFor::TopUp { slot } => (
                    held.accounts
                        .identity_topup
                        .get(&slot)
                        .map(|a| a.account_xpub),
                    accounts.identity_topup.get_mut(&slot),
                    AccountType::IdentityTopUp {
                        registration_index: slot,
                    },
                ),
                MixedLockFor::Pool => (
                    held.accounts
                        .asset_lock_shielded_address_topup
                        .as_ref()
                        .map(|a| a.account_xpub),
                    accounts.asset_lock_shielded_address_topup.as_mut(),
                    AccountType::AssetLockShieldedAddressTopUp,
                ),
            };
            let managed = managed.ok_or("The lock's funding account is missing")?;
            let mut address = managed.next_address(xpub.as_ref(), false)?;
            // A key a tracked lock already credits is marked used and passed over.
            let mut passed = 0;
            while credited.contains(&address.script_pubkey()) {
                managed.mark_address_used(&address);
                passed += 1;
                if passed > 1_000 {
                    return Err("No free key for the lock".into());
                }
                address = managed.next_address(xpub.as_ref(), false)?;
            }
            managed.mark_address_used(&address);
            let pools: Vec<AccountAddressPoolEntry> = managed
                .managed_account_type()
                .address_pools()
                .into_iter()
                .filter(|pool| !pool.addresses.is_empty())
                .map(|pool| AccountAddressPoolEntry {
                    account_type: kind,
                    pool_type: pool.pool_type,
                    addresses: pool.addresses.values().cloned().collect(),
                })
                .collect();
            (address, kind, pools)
        };
        let _ = kind;
        self.store_changeset(
            wallet,
            PlatformWalletChangeSet {
                account_address_pools: pools,
                ..Default::default()
            },
        )?;
        Ok(address)
    }

    /// The bound top-up account of slot `slot` (`identity_topup[slot]`), made when missing the
    /// way platform-wallet makes it at its first top-up and the refusal account is made here:
    /// its registration and pool persisted first, then both halves of the wallet (the xpub from
    /// the opened keys).
    pub(super) async fn ensure_topup_account(
        &self,
        wallet: &PlatformWallet,
        keys: &key_wallet::Wallet,
        slot: u32,
    ) -> Result<(), String> {
        use key_wallet::managed_account::managed_account_collection::ManagedAccountCollection;
        let kind = AccountType::IdentityTopUp {
            registration_index: slot,
        };
        let mut manager = wallet.wallet_manager().write().await;
        let (held, info) = manager
            .get_wallet_mut_and_info_mut(&wallet.wallet_id())
            .ok_or(tr!("The wallet is not open"))?;
        let has_account = held.accounts.identity_topup.contains_key(&slot);
        let has_managed = info.core_wallet.accounts.identity_topup.contains_key(&slot);
        if has_account && has_managed {
            return Ok(());
        }
        if keys.wallet_id != held.wallet_id {
            return Err("The keys are not this wallet's".into());
        }
        let account = match held.accounts.identity_topup.get(&slot) {
            Some(account) => account.clone(),
            None => {
                let path = kind
                    .derivation_path(held.network)
                    .map_err(|e| e.to_string())?;
                let xpub = keys
                    .derive_extended_public_key(&path)
                    .map_err(|e| e.to_string())?;
                key_wallet::Account::new(Some(held.wallet_id), kind, xpub, held.network)
                    .map_err(|e| e.to_string())?
            }
        };
        let mut one = key_wallet::AccountCollection::new();
        one.insert(account.clone()).map_err(|e| e.to_string())?;
        let managed = ManagedAccountCollection::from_account_collection(&one)
            .identity_topup
            .remove(&slot)
            .ok_or("The top-up account's addresses were not made")?;
        let pools = managed
            .managed_account_type()
            .address_pools()
            .into_iter()
            .map(|pool| AccountAddressPoolEntry {
                account_type: kind,
                pool_type: pool.pool_type,
                addresses: pool.addresses.values().cloned().collect(),
            })
            .collect();
        self.store_changeset(
            wallet,
            PlatformWalletChangeSet {
                account_registrations: vec![AccountRegistrationEntry {
                    account_type: kind,
                    account_xpub: account.account_xpub,
                }],
                account_address_pools: pools,
                ..Default::default()
            },
        )?;
        if !has_account {
            held.add_account(kind, Some(account.account_xpub))
                .map_err(|e| e.to_string())?;
        }
        if !has_managed {
            info.core_wallet
                .accounts
                .identity_topup
                .insert(slot, managed);
        }
        Ok(())
    }

    fn store_changeset(
        &self,
        wallet: &PlatformWallet,
        changeset: PlatformWalletChangeSet,
    ) -> Result<(), String> {
        let store = self
            .persister
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
            .ok_or("The wallet's store is not open")?;
        store
            .store(wallet.wallet_id(), changeset)
            .map_err(|e| format!("{e:?}"))
    }
}

#[cfg(test)]
mod tests {
    use super::super::addresses::tests::{close_store, open_on, store_paths};
    use super::*;
    use dpp::identity::state_transition::asset_lock_proof::chain::ChainAssetLockProof;
    use dpp::prelude::AssetLockProof;
    use key_wallet::dashcore::{PubkeyHash, TxOut, Txid};
    use key_wallet::wallet::managed_wallet_info::transaction_builder::BuilderError;
    use platform_wallet::{PlatformWalletError, TrackedAssetLock};
    use std::collections::BTreeSet;

    // Real CoinJoin inputs with paths the signer can derive. Keep one spare so
    // the availability check can distinguish "held" from a failed build.
    async fn fund(wallet: &PlatformWallet) -> [Utxo; 2] {
        let mut state = wallet.state_mut().await;
        let account = state
            .core_wallet
            .accounts
            .coinjoin_accounts
            .get_mut(&0)
            .unwrap();
        let addresses = account.keys().managed_account_type().all_addresses();
        [0u8, 1].map(|n| {
            let mut coin = fake_coin(70 + n);
            coin.address = addresses[usize::from(n)].clone();
            coin.txout.script_pubkey = coin.address.script_pubkey();
            account.utxos.insert(coin.outpoint, coin.clone());
            coin
        })
    }

    // Only the SDK's funding step sees reservations. Drain all free inputs in
    // an unsigned probe, releasing its own token before the lock can continue.
    async fn available(wallet: &PlatformWallet) -> BTreeSet<OutPoint> {
        let mut manager = wallet.wallet_manager().write().await;
        let (held, info) = manager
            .get_wallet_and_info_mut(&wallet.wallet_id())
            .unwrap();
        let funds = info
            .core_wallet
            .accounts
            .coinjoin_accounts
            .get_mut(&0)
            .unwrap();
        let script = funds.utxos.values().next().unwrap().address.script_pubkey();
        let (tx, _, token) = crate::mixed_lock::lock_builder(&[], script)
            .add_funding(funds, &held.accounts.coinjoin_accounts[&0])
            .build_unsigned_reserved()
            .expect("at least the spare is free");
        funds.release_reservation_if_owner(&tx, token.unwrap());
        tx.input.into_iter().map(|i| i.previous_output).collect()
    }

    #[derive(Clone, Copy)]
    enum Dispatch {
        Unstarted,
        Stale,
        Unclear,
    }

    struct Snapshot {
        lock: TrackedAssetLock,
        free: BTreeSet<OutPoint>,
    }

    tokio::task_local! {
        static DISPATCH: (Dispatch, std::sync::mpsc::Sender<Snapshot>);
    }

    // Observe the actual signed lock before dispatch. The store-only SDK has no
    // SPV client and rejects locally; the other two outcomes never poll it.
    pub(super) async fn dispatch(
        wallet: &PlatformWallet,
        signed: &platform_wallet::wallet::core::SignedCoreTransaction,
        send: impl std::future::Future<Output = Result<Txid, PlatformWalletError>>,
    ) -> Result<Txid, PlatformWalletError> {
        let Ok((reply, observations)) = DISPATCH.try_with(Clone::clone) else {
            return send.await;
        };
        let mut locks = wallet.asset_locks().list_tracked_locks().await;
        assert_eq!(locks.len(), 1, "tracked before dispatch");
        let lock = locks.pop().unwrap();
        assert_eq!(
            signed.funding_accounts(),
            &[AccountType::CoinJoin { index: 0 }]
        );
        assert!(signed.reservation_token().is_some());
        assert!(lock.transaction == *signed.transaction());
        assert_eq!(
            lock.out_point,
            OutPoint::new(signed.transaction().txid(), 0)
        );
        assert_eq!(lock.status, AssetLockStatus::Broadcast);
        assert!(lock.proof.is_none());
        observations
            .send(Snapshot {
                lock,
                free: available(wallet).await,
            })
            .unwrap();
        match reply {
            Dispatch::Unstarted => send.await,
            Dispatch::Stale => Err(PlatformWalletError::StaleReservation),
            Dispatch::Unclear => Err(PlatformWalletError::TransactionBroadcastUnconfirmed(
                "offline".into(),
            )),
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn mixed_lock_build_and_signing_refusals_leave_no_tracking_or_reservation() {
        let paths = store_paths("mixed-build-sign", true);
        let (chain, wallet, keys) = open_on(&paths).await;
        let [coin, spare] = fund(&wallet).await;
        let all = BTreeSet::from([coin.outpoint, spare.outpoint]);
        let purpose = MixedLockFor::Identity { slot: 2 };
        let mut waiting = coin.clone();
        waiting.is_confirmed = false;
        waiting.is_instantlocked = false;
        let (tx, rx) = std::sync::mpsc::channel();
        DISPATCH
            .scope((Dispatch::Unstarted, tx), async {
                assert_eq!(
                    chain.mixed_lock(&wallet, &keys, &[waiting], purpose).await,
                    Err(BuilderError::FundsAwaitingFinality {
                        waiting: coin.txout.value
                    }
                    .to_string())
                );
                assert!(wallet.asset_locks().list_tracked_locks().await.is_empty());
                assert_eq!(available(&wallet).await, all);
                let watch = keys.to_watch_only();
                assert_eq!(
                    chain.mixed_lock(&wallet, &watch, &[coin], purpose).await,
                    Err(PlatformWalletError::TransactionBuild(
                        BuilderError::WatchOnlyWallet.to_string()
                    )
                    .to_string())
                );
            })
            .await;
        assert!(rx.try_recv().is_err(), "neither failure reached dispatch");
        assert!(wallet.asset_locks().list_tracked_locks().await.is_empty());
        assert_eq!(available(&wallet).await, all);
        drop(wallet);
        close_store(&chain, &paths).await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn mixed_lock_tracks_the_funding_slot_and_releases_only_definite_refusals() {
        let paths = store_paths("mixed-dispatch", true);
        let (chain, wallet, keys) = open_on(&paths).await;
        let id = wallet.wallet_id();
        let [coin, spare] = fund(&wallet).await;
        let held = BTreeSet::from([spare.outpoint]);
        let free = BTreeSet::from([coin.outpoint, spare.outpoint]);
        let mut kept = None;
        for (purpose, funding, slot, reply) in [
            (
                MixedLockFor::Identity { slot: 3 },
                AssetLockFundingType::IdentityRegistration,
                3,
                Dispatch::Unstarted,
            ),
            (
                MixedLockFor::TopUp { slot: 7 },
                AssetLockFundingType::IdentityTopUp,
                7,
                Dispatch::Stale,
            ),
            (
                MixedLockFor::Pool,
                AssetLockFundingType::AssetLockShieldedAddressTopUp,
                0,
                Dispatch::Unclear,
            ),
        ] {
            let (tx, rx) = std::sync::mpsc::channel();
            let result = DISPATCH
                .scope(
                    (reply, tx),
                    chain.mixed_lock(&wallet, &keys, std::slice::from_ref(&coin), purpose),
                )
                .await;
            let Snapshot { lock, free: during } = rx.try_recv().expect("reached dispatch");
            assert!(rx.try_recv().is_err(), "one attempt");
            assert_eq!(during, held);
            assert_eq!(lock.account_index, 0);
            assert_eq!((lock.funding_type, lock.identity_index), (funding, slot));
            let inputs = &lock.transaction.input;
            assert_eq!(inputs.len(), 1);
            assert_eq!(inputs[0].previous_output, coin.outpoint);
            assert!(!inputs[0].script_sig.is_empty());
            let point = lock.out_point;
            let error = match reply {
                Dispatch::Unstarted => PlatformWalletError::TransactionBroadcast(
                    "SPV broadcast not sent: client not started".into(),
                ),
                Dispatch::Stale => PlatformWalletError::StaleReservation,
                Dispatch::Unclear => {
                    let sent = result.unwrap();
                    assert!(!sent.relayed);
                    assert_eq!(sent.out_point, point);
                    assert_eq!(sent.credit, lock.amount);
                    assert_eq!(sent.credit + sent.fee, coin.txout.value);
                    assert!(chain.tracks_lock(&wallet, &point).await);
                    assert_eq!(available(&wallet).await, held);
                    kept = Some(point);
                    continue;
                }
            };
            assert_eq!(result, Err(error.to_string()));
            assert!(!chain.tracks_lock(&wallet, &point).await);
            assert_eq!(available(&wallet).await, free);
        }
        drop(wallet);
        chain.close_store_for_test().await;
        let again = Chain::default();
        again.open_store_only(&paths).await.unwrap();
        let loaded = again.wallet(&id).await.unwrap();
        let locks = loaded.asset_locks().list_tracked_locks().await;
        assert_eq!(locks.len(), 1, "only the uncertain send survives restart");
        assert_eq!(Some(locks[0].out_point), kept);
        drop(loaded);
        close_store(&again, &paths).await;
    }

    /// The funding address a test lock credits, and whether it is marked used.
    async fn used(wallet: &PlatformWallet, purpose: MixedLockFor, address: &Address) -> bool {
        let manager = wallet.wallet_manager().read().await;
        let info = manager.get_wallet_info(&wallet.wallet_id()).unwrap();
        let accounts = &info.core_wallet.accounts;
        let managed = match purpose {
            MixedLockFor::Identity { .. } => accounts.identity_registration.as_ref(),
            MixedLockFor::TopUp { slot } => accounts.identity_topup.get(&slot),
            MixedLockFor::Pool => accounts.asset_lock_shielded_address_topup.as_ref(),
        }
        .unwrap();
        managed
            .managed_account_type()
            .address_pools()
            .into_iter()
            .flat_map(|pool| pool.addresses.values())
            .any(|info| {
                info.address == *address
                    && matches!(
                        info.state,
                        key_wallet::managed_account::address_pool::AddressState::Used
                    )
            })
    }

    /// Condition 3 and the architect's answer 1: the credit key is the funding account's next
    /// unused address, marked used at once (the next lock takes another), for each purpose.
    #[tokio::test(flavor = "multi_thread")]
    async fn each_lock_takes_a_fresh_used_address_of_its_account() {
        let paths = store_paths("mixed-lock-address", true);
        let (chain, wallet, keys) = open_on(&paths).await;
        for purpose in [
            MixedLockFor::Identity { slot: 0 },
            MixedLockFor::TopUp { slot: 2 },
            MixedLockFor::Pool,
        ] {
            let first = chain
                .take_credit_address(&wallet, &keys, purpose)
                .await
                .unwrap();
            let second = chain
                .take_credit_address(&wallet, &keys, purpose)
                .await
                .unwrap();
            assert_ne!(first, second, "{purpose:?}: a fresh one each time");
            assert!(
                used(&wallet, purpose, &first).await,
                "{purpose:?}: marked used"
            );
        }
        chain.stop().await;
    }

    /// The architect's answer 3: the bound top-up account of a slot is made when missing and is
    /// there after a restart. A restart does not bring back the used state of these keys
    /// accounts (platform-wallet-storage restores it for funds accounts only), so the key a
    /// registered lock credits is never handed out again: the tracked locks say which are taken.
    #[tokio::test(flavor = "multi_thread")]
    async fn after_a_restart_a_lock_never_takes_a_credited_key_again() {
        let paths = store_paths("mixed-lock-topup", true);
        let (chain, wallet, keys) = open_on(&paths).await;
        let id = wallet.wallet_id();
        let purpose = MixedLockFor::TopUp { slot: 4 };
        let taken = chain
            .take_credit_address(&wallet, &keys, purpose)
            .await
            .unwrap();
        register_to(&wallet, 30, taken.script_pubkey(), purpose, None).await;
        drop(wallet);
        chain.stop().await;

        let again = Chain::default();
        again
            .open_store_only(&paths)
            .await
            .expect("the store loads");
        let loaded = again.wallet(&id).await.expect("the wallet loads");
        let next = again
            .take_credit_address(&loaded, &keys, purpose)
            .await
            .unwrap();
        assert_ne!(next, taken, "the credited key is passed over");
        assert!(
            used(&loaded, purpose, &next).await,
            "the account is there, its key used"
        );
        again.stop().await;
    }

    fn fake_coin(n: u8) -> Utxo {
        let at = Address::new(
            key_wallet::Network::Testnet,
            key_wallet::dashcore::address::Payload::PubkeyHash(PubkeyHash::from_byte_array(
                [n; 20],
            )),
        );
        let mut u = Utxo::new(
            OutPoint::new(Txid::from_byte_array([n; 32]), 0),
            TxOut {
                value: 1_000_010,
                script_pubkey: at.script_pubkey(),
            },
            at,
            1_570_000,
            false,
        );
        u.is_confirmed = true;
        u
    }

    /// A lock as `mixed_lock` registers it, tracked before any broadcast.
    async fn register(wallet: &PlatformWallet, n: u8) -> OutPoint {
        let script = Address::new(
            key_wallet::Network::Testnet,
            key_wallet::dashcore::address::Payload::PubkeyHash(PubkeyHash::from_byte_array(
                [200; 20],
            )),
        )
        .script_pubkey();
        register_to(wallet, n, script, MixedLockFor::Identity { slot: 0 }, None).await
    }

    fn chain_proof(out_point: OutPoint) -> AssetLockProof {
        AssetLockProof::Chain(ChainAssetLockProof {
            core_chain_locked_height: 4201,
            out_point,
        })
    }

    /// The same, optionally persisting a proof for a specified credit output.
    async fn register_to(
        wallet: &PlatformWallet,
        n: u8,
        script: key_wallet::dashcore::ScriptBuf,
        purpose: MixedLockFor,
        proof_index: Option<u32>,
    ) -> OutPoint {
        register_as(
            wallet,
            n,
            script,
            purpose.funding_type(),
            purpose.identity_index(),
            proof_index,
        )
        .await
    }

    async fn register_as(
        wallet: &PlatformWallet,
        n: u8,
        script: key_wallet::dashcore::ScriptBuf,
        funding: AssetLockFundingType,
        index: u32,
        proof_index: Option<u32>,
    ) -> OutPoint {
        let coins: Vec<Utxo> = (n..n + 3).map(fake_coin).collect();
        let (tx, _, _) = crate::mixed_lock::lock_builder(&coins, script.clone())
            .build_unsigned_reserved()
            .unwrap();
        let credit = crate::mixed_lock::check_lock(&tx, &coins, &script).unwrap();
        let out_point = OutPoint::new(tx.txid(), 0);
        let manager = wallet.asset_locks().clone();
        tokio::task::spawn_blocking(move || {
            manager.recover_asset_lock_blocking(
                tx,
                credit,
                COINJOIN_ACCOUNT,
                funding,
                index,
                out_point,
                proof_index.map(|index| chain_proof(OutPoint::new(out_point.txid, index))),
            )
        })
        .await
        .unwrap();
        out_point
    }

    /// Store output 0 with a proof for output 1, then reload it through the real store.
    async fn reopened_foreign_proof(
        name: &str,
        purpose: MixedLockFor,
    ) -> (Chain, Arc<PlatformWallet>, OutPoint, key_wallet::Wallet) {
        let paths = store_paths(name, true);
        let (chain, wallet, keys) = open_on(&paths).await;
        let id = wallet.wallet_id();
        let address = chain
            .take_credit_address(&wallet, &keys, purpose)
            .await
            .unwrap();
        let saved = register_to(&wallet, 10, address.script_pubkey(), purpose, Some(1)).await;
        drop(wallet);
        chain.stop().await;
        let again = Chain::default();
        again.open_store_only(&paths).await.unwrap();
        let loaded = again.wallet(&id).await.expect("the original wallet");
        assert_foreign_proof(&loaded, saved).await;
        (again, loaded, saved, keys)
    }

    async fn assert_foreign_proof(wallet: &PlatformWallet, saved: OutPoint) {
        let locks = wallet.asset_locks().list_tracked_locks().await;
        assert_eq!(locks.len(), 1);
        assert_eq!(locks[0].out_point, saved);
        assert_eq!(locks[0].status, AssetLockStatus::ChainLocked);
        assert_eq!(
            locks[0].proof,
            Some(chain_proof(OutPoint::new(saved.txid, 1)))
        );
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn registration_rejects_a_foreign_proof_before_key_derivation() {
        let (chain, wallet, saved, _) = reopened_foreign_proof(
            "foreign-registration-proof",
            MixedLockFor::Identity { slot: 0 },
        )
        .await;
        let lock = chain.unfinished(&wallet).await.unwrap();
        assert_eq!(lock.out_point, saved);
        // The restored wallet has no private keys. Even without the guard, derivation
        // fails locally before registration can be submitted to Platform.
        let restored = wallet
            .wallet_manager()
            .read()
            .await
            .get_wallet(&wallet.wallet_id())
            .unwrap()
            .clone();
        let no_keys = identity::new_identity_keys(&restored, lock.identity_index)
            .err()
            .expect("the restored wallet cannot derive registration keys");
        let result = chain
            .create_identity_from_lock(
                &wallet,
                &restored,
                lock.identity_index,
                None,
                lock.out_point,
                0,
            )
            .await;
        assert_eq!(
            result,
            Err("Asset lock proof does not match the credit output".into())
        );
        assert_foreign_proof(&wallet, saved).await;
        // A matching proof must get past the guard to the local key check.
        {
            let mut manager = wallet.wallet_manager().write().await;
            let info = manager.get_wallet_info_mut(&wallet.wallet_id()).unwrap();
            info.tracked_asset_locks.get_mut(&saved).unwrap().proof = Some(chain_proof(saved));
        }
        assert_eq!(
            chain
                .create_identity_from_lock(&wallet, &restored, lock.identity_index, None, saved, 0)
                .await,
            Err(no_keys)
        );
        chain.stop().await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn recovery_rejects_proof_for_a_different_output() {
        let (chain, wallet, saved, keys) =
            reopened_foreign_proof("foreign-lock-proof", MixedLockFor::TopUp { slot: 0 }).await;
        // A missing identity stops the SDK locally, before any network request.
        // A matching or absent proof should reach that check.
        let missing = Identifier::from([7; 32]);
        assert_eq!(
            chain.unfinished_top_up(&wallet).await.unwrap().out_point,
            saved
        );
        assert_eq!(
            chain
                .top_up_from_lock(&wallet, &keys, &missing, saved)
                .await,
            Err("Asset lock proof does not match the credit output".into())
        );
        assert_foreign_proof(&wallet, saved).await;
        for out_point in [
            None,
            Some(saved),
            Some(OutPoint::new(Txid::from([9; 32]), 0)),
        ] {
            let proof = out_point.map(chain_proof);
            let status = if proof.is_some() {
                AssetLockStatus::ChainLocked
            } else {
                AssetLockStatus::Broadcast
            };
            {
                let mut manager = wallet.wallet_manager().write().await;
                let info = manager.get_wallet_info_mut(&wallet.wallet_id()).unwrap();
                let lock = info.tracked_asset_locks.get_mut(&saved).unwrap();
                lock.status = status.clone();
                lock.proof = proof.clone();
            }
            assert_eq!(
                chain.unfinished_top_up(&wallet).await.unwrap().out_point,
                saved
            );
            let result = chain
                .top_up_from_lock(&wallet, &keys, &missing, saved)
                .await;
            let expected = if out_point.is_none_or(|point| point == saved) {
                platform_wallet::PlatformWalletError::IdentityNotFound(missing).to_string()
            } else {
                "Asset lock proof does not match the credit output".into()
            };
            assert_eq!(result, Err(expected));
            let locks = wallet.asset_locks().list_tracked_locks().await;
            assert_eq!(locks.len(), 1);
            assert_eq!(locks[0].out_point, saved);
            assert_eq!(locks[0].status, status);
            assert_eq!(locks[0].proof, proof);
        }
        chain.stop().await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn pinned_recovery_rejects_an_address_proof_for_a_different_output() {
        let paths = store_paths("foreign-funding-proof", true);
        let (chain, wallet, keys) = open_on(&paths).await;
        let script = fake_coin(99).address.script_pubkey();
        let saved = register_as(
            &wallet,
            10,
            script,
            AssetLockFundingType::AssetLockAddressTopUp,
            0,
            Some(1),
        )
        .await;
        let open = chain.open_fund_locks(&wallet).await;
        assert_eq!(open.len(), 1);
        assert_eq!(open[0].out_point, saved);
        let to = PlatformAddress::P2pkh([42; 20]);
        assert_eq!(
            chain.fund_address(&wallet, &keys, to, saved).await,
            Err(ASSET_LOCK_PROOF_MISMATCH.into())
        );
        assert_foreign_proof(&wallet, saved).await;
        chain.stop().await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn pinned_recovery_rechecks_a_proof_replaced_during_the_address_balance_read() {
        let paths = store_paths("late-funding-proof", true);
        let (chain, wallet, keys) = open_on(&paths).await;
        let saved = register_as(
            &wallet,
            10,
            fake_coin(99).address.script_pubkey(),
            AssetLockFundingType::AssetLockAddressTopUp,
            0,
            Some(0),
        )
        .await;
        let to = PlatformAddress::P2pkh([42; 20]);
        let read = async {
            let mut manager = wallet.wallet_manager().write().await;
            let info = manager.get_wallet_info_mut(&wallet.wallet_id()).unwrap();
            let lock = info.tracked_asset_locks.get_mut(&saved).unwrap();
            assert_eq!(lock.proof, Some(chain_proof(saved)));
            lock.proof = Some(chain_proof(OutPoint::new(saved.txid, 1)));
            Some(0)
        };
        assert_eq!(
            chain
                .fund_address_with_balance(&wallet, &keys, to, saved, read)
                .await,
            Err(ASSET_LOCK_PROOF_MISMATCH.into())
        );
        assert_foreign_proof(&wallet, saved).await;
        chain.stop().await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn pinned_recovery_refuses_a_replacement_owner_after_reading_the_balance() {
        use dpp::identity::{Identity, v0::IdentityV0};
        let (chain, wallet, _, keys) =
            reopened_foreign_proof("owner-before", MixedLockFor::TopUp { slot: 0 }).await;
        let paths = store_paths("owner-after", true);
        let (other_chain, other, _) = open_on(&paths).await;
        assert_eq!(wallet.wallet_id(), other.wallet_id());
        let original = Identifier::from([7; 32]);
        let replacement = Identifier::from([8; 32]);
        for (store, id) in [(&wallet, original), (&other, replacement)] {
            let identity = Identity::V0(IdentityV0 {
                id,
                public_keys: BTreeMap::new(),
                balance: 123_000,
                revision: 1,
            });
            store
                .state_mut()
                .await
                .identity_manager
                .add_identity(identity, 0, store.wallet_id(), store.persister())
                .unwrap();
        }
        let lock = chain.unfinished_top_up(&wallet).await.unwrap();
        assert_eq!(
            chain.identity_in_slot(&wallet, lock.identity_index).await,
            Some(original)
        );
        assert_eq!(
            chain.identity_credits(&wallet, &original, false).await,
            Some(123_000)
        );
        // Replace the identity view between the core's balance read and the chain's recheck.
        {
            let mut before = wallet.state_mut().await;
            let mut after = other.state_mut().await;
            std::mem::swap(&mut before.identity_manager, &mut after.identity_manager);
        }
        assert_eq!(
            chain.identity_in_slot(&wallet, lock.identity_index).await,
            Some(replacement)
        );
        assert_eq!(
            chain.resume_top_up(&wallet, &keys, lock, &original).await,
            Err(top_up_identity_unknown_text().into())
        );
        // The new owner passes the check. The bad proof stops the test before any SDK write.
        assert_eq!(
            chain
                .resume_top_up(&wallet, &keys, lock, &replacement)
                .await,
            Err(ASSET_LOCK_PROOF_MISMATCH.into())
        );
        chain.stop().await;
        other_chain.stop().await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn pinned_recovery_never_substitutes_another_registration_in_the_same_slot() {
        let paths = store_paths("pinned-registration", true);
        let (chain, wallet, keys) = open_on(&paths).await;
        let purpose = MixedLockFor::Identity { slot: 0 };
        let address = chain
            .take_credit_address(&wallet, &keys, purpose)
            .await
            .unwrap();
        let a = register_to(&wallet, 10, address.script_pubkey(), purpose, Some(0)).await;
        let address = chain
            .take_credit_address(&wallet, &keys, purpose)
            .await
            .unwrap();
        let b = register_to(&wallet, 20, address.script_pubkey(), purpose, Some(0)).await;
        let first = chain.unfinished(&wallet).await.unwrap();
        let other = if first.out_point == a { b } else { a };
        let selected = Unfinished {
            out_point: other,
            ..first
        };
        let check = |target| chain.registration_to_resume(&wallet, target);
        assert_eq!(check(ResumeCreation::Lock(selected)).await, Ok(selected));
        assert!(
            check(ResumeCreation::NameOnly(first.identity_index))
                .await
                .is_err()
        );
        for changed in [
            Unfinished {
                identity_index: first.identity_index + 1,
                ..selected
            },
            Unfinished {
                amount: selected.amount + 1,
                ..selected
            },
            Unfinished {
                out_point: OutPoint::new(other.txid, 1),
                ..selected
            },
        ] {
            assert!(check(ResumeCreation::Lock(changed)).await.is_err());
        }
        {
            let mut manager = wallet.wallet_manager().write().await;
            let info = manager.get_wallet_info_mut(&wallet.wallet_id()).unwrap();
            info.tracked_asset_locks.get_mut(&other).unwrap().status = AssetLockStatus::Consumed;
        }
        assert!(check(ResumeCreation::Lock(selected)).await.is_err());
        assert_eq!(check(ResumeCreation::Lock(first)).await, Ok(first));
        chain.stop().await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn pinned_recovery_checks_top_up_role_slot_amount_and_chain_lock_state() {
        let paths = store_paths("pinned-top-up", true);
        let (chain, wallet, keys) = open_on(&paths).await;
        let purpose = MixedLockFor::TopUp { slot: 0 };
        let address = chain
            .take_credit_address(&wallet, &keys, purpose)
            .await
            .unwrap();
        let a = register_to(&wallet, 10, address.script_pubkey(), purpose, Some(0)).await;
        let address = chain
            .take_credit_address(&wallet, &keys, purpose)
            .await
            .unwrap();
        let b = register_to(&wallet, 20, address.script_pubkey(), purpose, Some(0)).await;
        let registration = register(&wallet, 30).await;
        let first = chain.unfinished_top_up(&wallet).await.unwrap();
        let other = if first.out_point == a { b } else { a };
        let selected = Unfinished {
            out_point: other,
            ..first
        };
        // No identity in this offline store. Only a current top-up reaches the owner check.
        let missing = Identifier::from([7; 32]);
        let resume = |lock| chain.resume_top_up(&wallet, &keys, lock, &missing);
        let stale = tr!("There is no stopped top-up any more").to_string();
        assert_eq!(
            resume(selected).await,
            Err(top_up_identity_unknown_text().into())
        );
        for changed in [
            Unfinished {
                out_point: registration,
                ..selected
            },
            Unfinished {
                out_point: OutPoint::new(other.txid, 1),
                ..selected
            },
            Unfinished {
                identity_index: 1,
                ..selected
            },
            Unfinished {
                amount: selected.amount + 1,
                ..selected
            },
            Unfinished {
                awaiting_chain_lock: true,
                ..selected
            },
        ] {
            assert_eq!(resume(changed).await, Err(stale.clone()));
        }
        assert!(
            chain
                .registration_to_resume(&wallet, ResumeCreation::Lock(selected))
                .await
                .is_err()
        );
        chain
            .top_up_notes
            .lock()
            .unwrap()
            .insert(other, TopUpNote::AwaitingChainLock);
        assert_eq!(resume(selected).await, Err(stale.clone()));
        let awaiting = Unfinished {
            awaiting_chain_lock: true,
            ..selected
        };
        assert_eq!(
            resume(awaiting).await,
            Err(top_up_identity_unknown_text().into())
        );
        chain
            .top_up_notes
            .lock()
            .unwrap()
            .insert(other, TopUpNote::Credited);
        assert_eq!(resume(awaiting).await, Err(stale));
        assert_eq!(
            resume(first).await,
            Err(top_up_identity_unknown_text().into())
        );
        chain.stop().await;
    }

    /// Condition 4: a lock that definitely did not go is untracked, its removal persisted, so
    /// after a restart it is neither resumed nor restored; another one, kept, is still there.
    #[tokio::test(flavor = "multi_thread")]
    async fn an_untracked_lock_stays_gone_after_a_restart() {
        let paths = store_paths("mixed-lock-untrack", true);
        let (chain, wallet, _) = open_on(&paths).await;
        let id = wallet.wallet_id();
        let kept = register(&wallet, 10).await;
        let gone = register(&wallet, 20).await;
        assert!(chain.tracks_lock(&wallet, &kept).await && chain.tracks_lock(&wallet, &gone).await);
        chain.untrack_unsent_lock(&wallet, &gone).await.unwrap();
        assert!(
            !chain.tracks_lock(&wallet, &gone).await,
            "untracked at once"
        );
        assert!(chain.tracks_lock(&wallet, &kept).await, "the other stays");
        drop(wallet);
        chain.stop().await;

        let again = Chain::default();
        again
            .open_store_only(&paths)
            .await
            .expect("the store loads");
        let loaded = again.wallet(&id).await.expect("the wallet loads");
        assert!(!again.tracks_lock(&loaded, &gone).await, "not restored");
        assert!(
            again.tracks_lock(&loaded, &kept).await,
            "a kept lock was persisted"
        );
        again.stop().await;
    }

    /// A mixed-coin lock is refused like any new asset lock
    /// while the wallet's funding keys could not be checked against the store, before a key is
    /// taken or a coin reserved.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_mixed_lock_waits_for_the_funding_keys_to_be_checked() {
        let paths = store_paths("mixed-lock-unchecked", true);
        let (chain, wallet, keys) = open_on(&paths).await;
        let store = chain.persister.lock().unwrap().take();
        chain.mark_funding_keys_used(&wallet).await;
        let coins: Vec<Utxo> = (40..43).map(fake_coin).collect();
        let refused = chain
            .mixed_lock(&wallet, &keys, &coins, MixedLockFor::Identity { slot: 0 })
            .await
            .unwrap_err();
        assert!(refused.contains("could not be checked"), "{refused}");
        *chain.persister.lock().unwrap() = store;
        chain.stop().await;
    }
}

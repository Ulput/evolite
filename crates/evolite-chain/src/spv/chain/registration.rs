use super::registration_claims::RegistrationClaims;
use super::{Chain, SqlitePersister};
use crate::registration::RegistrationCandidates;
use crate::registration::{CollateralLookupError, RegistrationError};
use key_wallet::dashcore::OutPoint;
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
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
};

// Unlike the high-level status override, this substitutes only the list source.
// Each query still has to pass the real sync and height checks.
#[cfg(any(test, feature = "test-support"))]
tokio::task_local! {
    static LIST_SOURCE: (Option<String>, std::cell::RefCell<Vec<String>>);
}

#[cfg(any(test, feature = "test-support"))]
impl Chain {
    pub async fn with_registration_source_for_test<T>(
        present: Option<String>,
        run: impl Future<Output = T>,
    ) -> (T, Vec<String>) {
        LIST_SOURCE
            .scope((present, Default::default()), async {
                let result = run.await;
                (result, LIST_SOURCE.with(|(_, calls)| calls.take()))
            })
            .await
    }
}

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

fn discard_claimed<T>(
    candidates: &mut BTreeMap<OutPoint, T>,
    missing: &mut BTreeSet<[u8; 32]>,
    registrations: impl IntoIterator<Item = ([u8; 32], key_wallet::dashcore::OutPoint, bool)>,
) -> Option<()> {
    let mut claimed = BTreeSet::new();
    for (hash, outpoint, pending) in registrations {
        if missing.remove(&hash) || pending {
            claimed.insert(outpoint);
        }
    }
    candidates.retain(|id, _| !claimed.contains(id));
    // A verified SML entry commits to its ProRegTx, but omits the collateral outpoint.
    (candidates.is_empty() || missing.is_empty()).then_some(())
}

pub(super) fn unresolved_error(
    claims: &RegistrationClaims,
    missing: &BTreeSet<[u8; 32]>,
) -> CollateralLookupError {
    if missing.iter().any(|hash| claims.can_attempt(*hash)) {
        CollateralLookupError::Resolving
    } else {
        CollateralLookupError::IncompleteHistory
    }
}

pub(super) fn registration_claim(
    tx: &key_wallet::dashcore::Transaction,
) -> Result<Option<([u8; 32], key_wallet::dashcore::OutPoint)>, CollateralLookupError> {
    use key_wallet::dashcore::consensus::Encodable;
    use key_wallet::dashcore::transaction::TransactionPayload;
    let Some(TransactionPayload::ProviderRegistrationPayloadType(payload)) =
        &tx.special_transaction_payload
    else {
        return Ok(None);
    };
    // Stored wallet records are decoded by serde, which does not check the wire format.
    payload
        .consensus_encode(&mut std::io::sink())
        .map_err(|_| CollateralLookupError::IncompleteHistory)?;
    let txid = tx.txid();
    let mut outpoint = payload.collateral_outpoint;
    if outpoint.txid.to_byte_array() == [0; 32] {
        outpoint.txid = txid;
    }
    Ok(Some((txid.to_byte_array(), outpoint)))
}

impl Chain {
    /// Read the wallet and checked Core height again on selection. This is a preview only.
    pub async fn registration_outpoints(
        &self,
        wallet: &PlatformWallet,
        kind: evolite_api::MasternodeKind,
    ) -> Result<Vec<String>, crate::registration::CollateralLookupError> {
        let candidates = self.registration_candidates(wallet, kind).await?.outputs;
        Ok(candidates.into_keys().map(|id| id.to_string()).collect())
    }

    pub(crate) async fn registration_candidates(
        &self,
        wallet: &PlatformWallet,
        kind: evolite_api::MasternodeKind,
    ) -> Result<RegistrationCandidates, CollateralLookupError> {
        use crate::registration::CollateralLookupError::NotSynced;
        let sync = self.status();
        let tip = sync.headers.ok_or(NotSynced)?.height;
        if wallet.network() != Network::Testnet
            || !crate::convert::coins_known(&sync, true)
            || !sync.masternodes.is_some_and(|s| s.done && s.height == tip)
        {
            return Err(NotSynced);
        }
        let list = self.masternode_list_summaries().await.ok_or(NotSynced)?;
        let sml: BTreeSet<_> = list.iter().map(|node| node.pro_tx_hash).collect();
        self.registration_claims.retain(&sml);
        if !sml.is_empty() {
            self.start_registration_claims().await;
        }
        let mut missing = sml;
        let stored = self.stored_history();
        let manager = wallet.wallet_manager().read().await;
        let (_, info) = manager
            .get_wallet_and_info(&wallet.wallet_id())
            .ok_or(NotSynced)?;
        let held = self
            .collateral_outpoints
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        let mut candidates = RegistrationCandidates {
            height: tip,
            outputs: crate::registration::owned_collateral_candidates(
                &info.core_wallet,
                kind,
                tip,
                &held,
            ),
            nodes: list.into_iter().map(Into::into).collect(),
            owners: BTreeSet::new(),
        };
        let guards = self.collateral();
        candidates
            .outputs
            .retain(|point, _| !guards.reserved(point));
        if candidates.outputs.is_empty() {
            return Ok(candidates);
        }

        let accounts = info.core_wallet.accounts.all_accounts();
        let records = accounts
            .iter()
            .flat_map(|account| account.transactions().values())
            .chain(stored.iter());
        let mut registrations = Vec::new();
        for record in records {
            if let Some((hash, outpoint)) = registration_claim(&record.transaction)? {
                let pending = record.context.block_info().is_none();
                if (missing.contains(&hash) || pending) && let Some(key_wallet::dashcore::transaction::TransactionPayload::ProviderRegistrationPayloadType(payload)) = &record.transaction.special_transaction_payload {
                    candidates.record_registration(payload, pending && !missing.contains(&hash));
                }
                registrations.push((hash, outpoint, pending));
            }
        }
        // Entries absent from history are resolved from the verified cache when present; the
        // background task fills the rest, and an unresolved entry keeps availability unverified.
        for hash in missing.iter().copied().collect::<Vec<_>>() {
            if let Some(claim) = self.registration_claims.claim(hash) {
                candidates.record_registration(&claim.payload, false);
                registrations.push((hash, claim.outpoint, false));
            }
        }
        if discard_claimed(&mut candidates.outputs, &mut missing, registrations).is_none() {
            return Err(unresolved_error(&self.registration_claims, &missing));
        }
        let after = self.status();
        if !crate::convert::coins_known(&after, true)
            || after.headers.ok_or(NotSynced)?.height != tip
            || !after.masternodes.is_some_and(|s| s.done && s.height == tip)
        {
            return Err(NotSynced);
        }
        Ok(candidates)
    }

    pub(crate) async fn issue_registration_address(
        &self,
        wallet: &PlatformWallet,
    ) -> Result<(Address, Address, u32, PendingAddressWrite), RegistrationError> {
        let store = self
            .persister
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
            .ok_or(RegistrationError::AddressNotSaved)?;
        let (address, payout, index, row) = {
            let mut manager = wallet.wallet_manager().write().await;
            let (held, info) = manager
                .get_wallet_and_info_mut(&wallet.wallet_id())
                .ok_or(RegistrationError::WrongWallet)?;
            issue_with_payout(held, &mut info.core_wallet)?
        };
        Ok((
            address,
            payout,
            index,
            PendingAddressWrite {
                store,
                wallet_id: wallet.wallet_id(),
                row,
            },
        ))
    }

    /// Resolve a confirmed free collateral output to the prepared payment, rechecking the
    /// active wallet and the checked list as at selection.
    pub async fn registration_prepared_collateral(
        &self,
        wallet: &PlatformWallet,
        kind: evolite_api::MasternodeKind,
        outpoint: OutPoint,
    ) -> Result<crate::registration::PreparedCollateral, CollateralLookupError> {
        #[cfg(any(test, feature = "test-support"))]
        if let Some(prepared) = self
            .registration_prepared_for_test
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
        {
            return if prepared.outpoint() == outpoint {
                Ok(prepared)
            } else {
                Err(CollateralLookupError::IncompleteHistory)
            };
        }
        let mut candidates = self.registration_candidates(wallet, kind).await?.outputs;
        candidates
            .remove(&outpoint)
            .ok_or(CollateralLookupError::IncompleteHistory)
    }

    /// Whether the checked masternode list has `id` (a ProRegTx txid string), with its kind
    /// and service address. No wallet is touched.
    pub async fn registration_listed(
        &self,
        id: &str,
    ) -> Result<Option<(evolite_api::MasternodeKind, Option<String>)>, CollateralLookupError> {
        #[cfg(any(test, feature = "test-support"))]
        if let Some(listed) = self
            .registration_listed_for_test
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
        {
            return Ok(listed);
        }
        let sync = self.status();
        let tip = sync.headers.ok_or(CollateralLookupError::NotSynced)?.height;
        if !crate::convert::coins_known(&sync, true)
            || !sync.masternodes.is_some_and(|s| s.done && s.height == tip)
        {
            return Err(CollateralLookupError::NotSynced);
        }
        #[cfg(any(test, feature = "test-support"))]
        if let Ok(found) = LIST_SOURCE.try_with(|(present, calls)| {
            calls.borrow_mut().push(id.to_owned());
            present.as_deref() == Some(id)
        }) {
            return Ok(found.then_some((evolite_api::MasternodeKind::Regular, None)));
        }
        let list = self
            .manager()
            .await
            .map_err(|_| CollateralLookupError::NotSynced)?
            .spv()
            .masternode_list_summaries()
            .await
            .ok_or(CollateralLookupError::NotSynced)?;
        Ok(list
            .into_iter()
            .find(|s| crate::voting::pro_tx_of(s.pro_tx_hash).to_string() == id)
            .map(|s| {
                (
                    if s.is_evonode {
                        evolite_api::MasternodeKind::Evonode
                    } else {
                        evolite_api::MasternodeKind::Regular
                    },
                    s.service_address.map(|a| a.to_string()),
                )
            }))
    }

    /// Broadcasts a freshly signed registration on the common Core send path.
    pub async fn send_registration(
        &self,
        wallet: &PlatformWallet,
        signed: &platform_wallet::SignedCoreTransaction,
    ) -> crate::registration::RegistrationSend {
        self.mark_own(signed.transaction().txid());
        match wallet.core().broadcast_finalized_transaction(signed).await {
            Ok(_) => crate::registration::RegistrationSend::Sent,
            Err(platform_wallet::PlatformWalletError::TransactionBroadcastUnconfirmed(_)) => {
                crate::registration::RegistrationSend::Unknown
            }
            Err(error) => crate::registration::RegistrationSend::Rejected(error.to_string()),
        }
    }

    /// Broadcasts the same saved signed bytes again (a resend): same txid, no new inputs.
    pub async fn send_registration_raw(
        &self,
        wallet: &PlatformWallet,
        transaction: &key_wallet::dashcore::Transaction,
    ) -> crate::registration::RegistrationSend {
        self.mark_own(transaction.txid());
        match wallet.core().broadcast_transaction(transaction).await {
            Ok(_) => crate::registration::RegistrationSend::Sent,
            Err(platform_wallet::PlatformWalletError::TransactionBroadcastUnconfirmed(_)) => {
                crate::registration::RegistrationSend::Unknown
            }
            Err(error) => crate::registration::RegistrationSend::Rejected(error.to_string()),
        }
    }
}

/// Keep the same marked row across a failed or interrupted SQLite upsert.
pub(crate) struct PendingAddressWrite {
    store: Arc<crate::store::Store<SqlitePersister>>,
    wallet_id: [u8; 32],
    row: AccountAddressPoolEntry,
}

impl PendingAddressWrite {
    pub(crate) async fn save(&self) -> Result<(), RegistrationError> {
        write_pool_snapshot(self.store.clone(), self.wallet_id, vec![self.row.clone()])
            .await
            .map_err(|_| RegistrationError::AddressNotSaved)
    }
}

#[cfg(test)]
fn issue(
    wallet: &Wallet,
    info: &mut ManagedWalletInfo,
) -> Result<(Address, u32, AccountAddressPoolEntry), RegistrationError> {
    let (address, _, index, row) = issue_with_payout(wallet, info)?;
    Ok((address, index, row))
}

fn issue_with_payout(
    wallet: &Wallet,
    info: &mut ManagedWalletInfo,
) -> Result<(Address, Address, u32, AccountAddressPoolEntry), RegistrationError> {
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
    let account_type = keys.managed_account_type().to_account_type();
    let ManagedAccountType::Standard {
        external_addresses: pool,
        ..
    } = keys.managed_account_type_mut()
    else {
        return Err(RegistrationError::NoFreshAddress);
    };
    // The usual receive screen may already have handed out the first available address.
    let mut next = pool.next_unused_multiple_with_info(2, &KeySource::Public(xpub), true);
    if next.len() < 2 {
        return Err(RegistrationError::NoFreshAddress);
    }
    let (payout, _) = next.remove(0);
    let (_, entry) = next.remove(0);
    if entry.index >= limit || !pool.mark_index_used(entry.index) {
        return Err(RegistrationError::NoFreshAddress);
    }
    let used = pool
        .info_at_index(entry.index)
        .ok_or(RegistrationError::NoFreshAddress)?
        .clone();
    let row = AccountAddressPoolEntry {
        account_type,
        pool_type: pool.pool_type,
        addresses: vec![used],
    };
    keys.bump_monitor_revision();
    Ok((entry.address, payout, entry.index, row))
}

#[cfg(test)]
#[path = "vectors/registration_v1.rs"]
mod historical;

#[cfg(test)]
mod tests {
    use super::*;
    use key_wallet::dashcore::{OutPoint, TxOut, Txid};

    #[tokio::test]
    async fn offline_registration_incomplete_list_is_not_evidence_of_absence() {
        let chain = Chain::default();
        let id = "ab".repeat(32);
        for list in [
            None,
            Some((88, false)),
            Some((87, true)),
            Some((89, true)),
            Some((88, true)),
        ] {
            chain.set_status(|s| {
                s.headers = Some(crate::sync::Stage {
                    height: 88,
                    target: 88,
                    done: true,
                });
                s.wallet_synced = Some(88);
                s.wallet_at_tip = Some(88);
                s.masternodes = list.map(|(height, done)| crate::sync::Stage {
                    height,
                    target: 88,
                    done,
                });
            });
            let (result, calls) = Chain::with_registration_source_for_test(
                Some(id.clone()),
                chain.registration_listed(&id),
            )
            .await;
            if list == Some((88, true)) {
                assert_eq!(calls, [id.clone()]);
                assert!(matches!(
                    result,
                    Ok(Some((evolite_api::MasternodeKind::Regular, None)))
                ));
            } else {
                assert!(calls.is_empty());
                assert!(matches!(result, Err(CollateralLookupError::NotSynced)));
            }
        }
    }

    fn registration_vector() -> key_wallet::dashcore::Transaction {
        let hex = include_str!("vectors/pro_reg_tx_v3_one_payout.hex").trim();
        let bytes: Vec<u8> = (0..hex.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap())
            .collect();
        key_wallet::dashcore::consensus::deserialize(&bytes).unwrap()
    }

    #[test]
    fn registration_extracts_both_kinds_of_claim_from_provider_transactions() {
        use key_wallet::dashcore::transaction::TransactionPayload;
        let mut tx = registration_vector();
        // Internal collateral in a Core-mined devnet registration, index 0.
        let original: Txid = "20814c480e94dce7f3fe3f3370ec6bacd1fdc4f446f17aa7de7886be0b5d07c2"
            .parse()
            .unwrap();
        assert_eq!(
            registration_claim(&tx),
            Ok(Some((
                original.to_byte_array(),
                OutPoint {
                    txid: original,
                    vout: 0
                }
            )))
        );
        let external = OutPoint {
            txid: Txid::from_byte_array([23; 32]),
            vout: 1,
        };
        let Some(TransactionPayload::ProviderRegistrationPayloadType(ref mut payload)) =
            tx.special_transaction_payload
        else {
            panic!("expected a registration")
        };
        payload.collateral_outpoint = external;
        assert_ne!(tx.txid(), original);
        assert_eq!(
            registration_claim(&tx),
            Ok(Some((tx.txid().to_byte_array(), external)))
        );
        tx.special_transaction_payload = None;
        assert_eq!(registration_claim(&tx), Ok(None));
    }

    #[test]
    fn registration_incomplete_v3_history_returns_typed_error() {
        use key_wallet::dashcore::transaction::TransactionPayload;

        for missing_payouts in [true, false] {
            let mut tx = registration_vector();
            let Some(TransactionPayload::ProviderRegistrationPayloadType(payload)) =
                &mut tx.special_transaction_payload
            else {
                panic!("expected a registration");
            };
            if missing_payouts {
                payload.payouts = None;
            } else {
                payload.shared_collateral = None;
            }
            assert_eq!(
                registration_claim(&tx),
                Err(CollateralLookupError::IncompleteHistory)
            );
        }
    }

    #[test]
    fn registration_requires_all_active_proreg_payloads_and_excludes_pending_claims() {
        let known = OutPoint {
            txid: Txid::from_byte_array([10; 32]),
            vout: 0,
        };
        let pending = OutPoint {
            txid: Txid::from_byte_array([11; 32]),
            vout: 0,
        };
        let free = OutPoint {
            txid: Txid::from_byte_array([12; 32]),
            vout: 0,
        };
        let mut ids = BTreeMap::from([(known, ()), (pending, ()), (free, ())]);
        let reg = ([1; 32], known, false);
        let unconfirmed = ([3; 32], pending, true);
        let mut listed = BTreeSet::from([[1; 32], [2; 32]]);
        assert_eq!(
            discard_claimed(&mut ids, &mut listed, [reg, unconfirmed]),
            None
        );
        assert_eq!(ids, BTreeMap::from([(free, ())]));
        assert_eq!(listed, BTreeSet::from([[2; 32]]));
        assert_eq!(
            discard_claimed(&mut ids, &mut listed, [([2; 32], known, false)]),
            Some(())
        );
        assert_eq!(ids, BTreeMap::from([(free, ())]));
    }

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
        let (first, index, _) = issue(&wallet, &mut info).unwrap();
        assert_eq!(index, 1);
        assert_eq!(issue(&wallet, &mut info).unwrap().1, 2);
        assert!(matches!(
            issue(&wallet, &mut info),
            Err(RegistrationError::NoFreshAddress)
        ));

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
        assert!(matches!(
            issue(&wallet, &mut info),
            Err(RegistrationError::NoFreshAddress)
        ));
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

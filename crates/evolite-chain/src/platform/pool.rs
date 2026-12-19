//! The shielded pool (Orchard) on platform-wallet: connecting the wallet's pool, what is
//! in it, and the moves in, inside and out. Built only with the `pool` feature; without it every
//! move answers "not in this build" and the snapshot shows no pool.
//!
//! The pool's viewing keys go to the store on the first connection (the phrase is needed then);
//! spending keys are derived from the seed for each move and dropped after it. Proofs are built
//! on this computer: tens of seconds of CPU, on a blocking thread so the loop goes on.

use crate::chain::Chain;
use evolite_api::Activity;
use platform_wallet::PlatformWallet;
use std::path::Path;

/// The pool as the snapshot shows it.
#[derive(Clone)]
pub struct PoolView {
    /// Spendable credits (notes reserved by a move in flight are not counted).
    pub credits: u64,
    pub notes: u32,
    /// The wallet's private address (`tdash1…`, Orchard), account 0.
    pub address: String,
    /// Unix seconds of the last completed read of the pool on Platform.
    pub checked_at: Option<i64>,
    /// Newest first.
    pub operations: Vec<Activity>,
    /// The pool's scan failed [`FAILED_PASSES`] times in a row with no success
    /// in this run — the kind of the last failure; the screens say so instead of «not known».
    pub failing: Option<&'static str>,
    /// The nullifiers of every spent note of the pool — what proves a withdrawal
    /// document came out of it (`pool_payout::classify`).
    pub spent: Vec<[u8; 32]>,
    /// Each operation's spent nullifiers as its entry keeps them (a restored spend's
    /// are the links of our change), by the operation's id: the row a proved withdrawal is.
    pub spent_by_operation: std::collections::HashMap<u64, Vec<[u8; 32]>>,
    /// Each operation's note tags (`evolite_local::pool_history::tag`), by its id
    /// — never the notes' commitments themselves. Empty before the pool was connected this run.
    pub tags: std::collections::HashMap<u64, Vec<evolite_local::pool_history::Tag>>,
    /// The tags are there — the key was (the wallet unlocked since the pool
    /// connected); without it the pool's history ties lines by id only.
    pub keyed: bool,
    /// The operations are every one of the pool's, from a pass of the scan that
    /// ended in this run (not the last lines of a busy store, not cut at the shown limit), with
    /// the tags: what the pool's history may drop the old empty lines by.
    pub complete: bool,
}

/// How many failed passes in a row say the pool cannot be read, not «not yet».
pub const FAILED_PASSES: u32 = 3;

/// Why a pool move did not end in a clear yes.
#[derive(Debug)]
pub enum PoolError {
    /// Handed to the network, but its result could not be proved: it may have gone. Never
    /// resent; the next read of the pool shows what happened.
    #[cfg_attr(not(feature = "pool"), allow(dead_code))]
    Unconfirmed,
    Failed(String),
}

/// What an identity creation from the pool whose result was not proved left
/// armed in platform-wallet: the notes it spends (their nullifiers), the anchor its proof was
/// built on, its activity row and the identity id that row derived. While they stay armed,
/// platform-wallet's pass after each scan judges them: a landing spends them; an anchor Platform
/// has pruned proves the transition can never execute, and frees them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PendingCreate {
    pub identity_id: [u8; 32],
    pub activity: [u8; 32],
    pub anchor: [u8; 32],
    pub nullifiers: Vec<[u8; 32]>,
}

/// Where the notes of a [`PendingCreate`] stand in the wallet's pool store.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CreateNotes {
    /// All spent: the transition landed (its identity follows).
    Spent,
    /// Still reserved with the transition's anchor: not decided yet.
    Armed,
    /// Unspent and not reserved: freed — by platform-wallet's proof that the anchor is gone
    /// (in this run), or by a restart (nothing proved).
    Released,
    /// A note is not in the store (a rescan from scratch): nothing to say.
    Unknown,
}

impl PoolError {
    #[cfg(feature = "pool")]
    fn of(error: platform_wallet::PlatformWalletError) -> Self {
        match error {
            platform_wallet::PlatformWalletError::ShieldedSpendUnconfirmed { .. } => {
                Self::Unconfirmed
            }
            other => Self::Failed(other.to_string()),
        }
    }
}

impl From<String> for PoolError {
    fn from(text: String) -> Self {
        Self::Failed(text)
    }
}

impl From<&str> for PoolError {
    fn from(text: &str) -> Self {
        Self::Failed(text.to_owned())
    }
}

/// Whether `text` is a private (Orchard) address; never in a build without the pool.
pub fn is_private_address(text: &str) -> bool {
    #[cfg(feature = "pool")]
    return dpp::address_funds::OrchardAddress::from_bech32m_string(text).is_ok();
    #[cfg(not(feature = "pool"))]
    {
        let _ = text;
        false
    }
}

/// A shield from Core that did not finish: the lock platform-wallet tracks for the pool, made
/// here and not yet taken by Platform.
async fn unfinished_lock(wallet: &PlatformWallet) -> Option<platform_wallet::TrackedAssetLock> {
    wallet
        .asset_locks()
        .list_tracked_locks()
        .await
        .into_iter()
        .find(|l| {
            l.funding_type == platform_wallet::AssetLockFundingType::AssetLockShieldedAddressTopUp
                && !l.status.is_consumed()
                // Found on chain, not made here: whether Platform took it is unknown.
                && l.status != platform_wallet::AssetLockStatus::RecoveredFromChain
        })
}

impl Chain {
    /// How many duffs an unfinished shield from Core has locked, if one is waiting.
    pub async fn unfinished_pool_shield(&self, wallet: &PlatformWallet) -> Option<u64> {
        unfinished_lock(wallet).await.map(|l| l.amount)
    }

    /// The asset locks made for the pool, finished or not, by their Core transaction (txid) with
    /// the duffs each locked: the history names them "Shielded from Core", with the locked amount.
    pub async fn pool_locks(
        &self,
        wallet: &PlatformWallet,
    ) -> std::collections::HashMap<String, u64> {
        wallet
            .asset_locks()
            .list_tracked_locks()
            .await
            .into_iter()
            .filter(|l| {
                l.funding_type
                    == platform_wallet::AssetLockFundingType::AssetLockShieldedAddressTopUp
            })
            .map(|l| (l.out_point.txid.to_string(), l.amount))
            .collect()
    }
}

/// What the person sees when this build has no pool.
#[cfg(not(feature = "pool"))]
const NO_POOL: &str = tr!("This build of evolite has no private pool");

/// `read`, noted in `last`; `last` as it is when `read` takes longer than `wait`.
#[cfg(feature = "pool")]
async fn read_or_last<T: Clone>(
    last: &std::sync::Mutex<Option<T>>,
    wait: std::time::Duration,
    read: impl std::future::Future<Output = Option<T>>,
) -> Option<T> {
    match tokio::time::timeout(wait, read).await {
        Ok(value) => {
            *last.lock().unwrap_or_else(|e| e.into_inner()) = value.clone();
            value
        }
        Err(_) => last.lock().unwrap_or_else(|e| e.into_inner()).clone(),
    }
}

/// A read for wallet `id` is only that wallet's: another's last read is not shown (a switch).
#[cfg(feature = "pool")]
fn view_of<K: PartialEq, V>(read: Option<(K, V)>, id: &K) -> Option<V> {
    read.filter(|(wallet, _)| wallet == id)
        .map(|(_, view)| view)
}

/// The notes and operations of a read that found the store busy: this wallet's last ones, not
/// none, which would stay on screen for the whole scan. No last read: none.
#[cfg(feature = "pool")]
fn last_lines<K: PartialEq>(
    last: &std::sync::Mutex<Option<(K, PoolView)>>,
    id: &K,
) -> (u32, Vec<Activity>) {
    match &*last.lock().unwrap_or_else(|e| e.into_inner()) {
        Some((wallet, view)) if wallet == id => (view.notes, view.operations.clone()),
        _ => (0, Vec::new()),
    }
}

/// The spent nullifiers of a read that could not read them (the store busy or failing): this
/// wallet's last ones, not none. With none, the pool's withdrawals would read «from Platform» in
/// that snapshot and «from the pool» in the next. No last read: none, as the first snapshot of a
/// run.
#[cfg(feature = "pool")]
#[allow(clippy::type_complexity)]
fn last_spent<K: PartialEq>(
    last: &std::sync::Mutex<Option<(K, PoolView)>>,
    id: &K,
) -> (Vec<[u8; 32]>, std::collections::HashMap<u64, Vec<[u8; 32]>>) {
    match &*last.lock().unwrap_or_else(|e| e.into_inner()) {
        Some((wallet, view)) if wallet == id => {
            (view.spent.clone(), view.spent_by_operation.clone())
        }
        _ => Default::default(),
    }
}

/// The one Orchard account evolite uses.
#[cfg(feature = "pool")]
const ACCOUNT: u32 = 0;

#[cfg(feature = "pool")]
mod imp {
    use super::*;
    use evolite_api::{ActivityKind, Chain as Layer, Proof};
    use platform_wallet::wallet::shielded::{
        CachedOrchardProver, ShieldedActivityEntry, ShieldedActivityKind, ShieldedActivityStatus,
        ShieldedBalanceSource, ShieldedDirection, ShieldedLocalBalanceState, ShieldedStore,
        SubwalletId, sort_activity_for_display,
    };
    use std::sync::Arc;

    /// The pool read as the journal says it — the ledger's state and its account's
    /// numbers, and the unspent notes of the same read (`None`: the store was busy).
    pub fn pool_record(
        state: Result<&ShieldedLocalBalanceState, ()>,
        unspent: Option<(u32, u64)>,
    ) -> crate::diag::Record {
        let ledger = match state {
            Ok(ShieldedLocalBalanceState::Ready(_)) => "ready",
            Ok(ShieldedLocalBalanceState::RestoreIncomplete) => "restore_incomplete",
            Ok(ShieldedLocalBalanceState::Unbound) => "unbound",
            Err(()) => "error",
        };
        let account = match state {
            Ok(ShieldedLocalBalanceState::Ready(snapshot)) => snapshot.accounts.get(&ACCOUNT),
            _ => None,
        };
        crate::diag::Record::PoolRead {
            ledger,
            has_account: account.is_some(),
            spendable: account.map(|a| a.spendable_credits),
            unspent: unspent.map(|(n, _)| n),
            unspent_sum: unspent.map(|(_, sum)| sum),
            last_scanned: account.and_then(|a| a.last_scanned_index),
            source: match account.map(|a| a.source) {
                Some(ShieldedBalanceSource::ScannedThisSession) => "scanned",
                Some(ShieldedBalanceSource::Restored) => "restored",
                Some(ShieldedBalanceSource::NoHistory) => "none",
                None => "",
            },
            notes: if unspent.is_some() { "fresh" } else { "cache" },
        }
    }

    /// The last pool read written to the journal: one line a change, not one a snapshot. Kept
    /// as the journal writes it — sums rough (review Could): no exact amount in memory.
    static LAST_POOL_RECORD: std::sync::Mutex<Option<String>> = std::sync::Mutex::new(None);

    fn note_pool_read(record: crate::diag::Record) {
        let rough = |c: Option<u64>| c.map(|c| crate::diag::rough((c / 1000) as i64));
        let line = match &record {
            crate::diag::Record::PoolRead {
                ledger,
                has_account,
                spendable,
                unspent,
                unspent_sum,
                last_scanned,
                source,
                notes,
            } => format!(
                "{ledger}|{has_account}|{:?}|{unspent:?}|{:?}|{last_scanned:?}|{source}|{notes}",
                rough(*spendable),
                rough(*unspent_sum)
            ),
            other => format!("{other:?}"),
        };
        let mut last = LAST_POOL_RECORD.lock().unwrap_or_else(|e| e.into_inner());
        if last.as_deref() != Some(line.as_str()) {
            *last = Some(line);
            crate::diag::record(record);
        }
    }

    /// History rows read for the screen.
    const SHOWN_OPERATIONS: usize = 50;

    /// How long a snapshot waits for the pool's reads. A scan holds the pool's store for seconds
    /// (the first one for minutes): the snapshot, and with it every line of the history, does not
    /// wait behind it.
    const POOL_READ_WAIT: std::time::Duration = std::time::Duration::from_millis(200);

    /// The account's spendable credits by the store's ledger, and when the pool was read: the
    /// time of this run's last SUCCESSFUL pass of the wallet (`passed`), and only
    /// while the ledger is ready with the wallet's account. Anything else
    /// is not known — no time, and the screens say «not known yet»: platform-wallet stamps a
    /// failed pass too, and a pool bound without notes on disk is «ready» with 0 before any
    /// scan.
    pub fn read_ledger(
        state: Option<&ShieldedLocalBalanceState>,
        passed: Option<u64>,
    ) -> (u64, Option<i64>) {
        match (state, passed) {
            (Some(ShieldedLocalBalanceState::Ready(snapshot)), Some(at)) => {
                match snapshot.accounts.get(&ACCOUNT) {
                    Some(account) => (account.spendable_credits, Some(at as i64)),
                    None => (0, None),
                }
            }
            _ => (0, None),
        }
    }

    /// After a pass that failed on something passing (the reporter tells
    /// `retry`), one pass [`EARLY_PASS`] later instead of the regular minute; one per telling
    /// (a `Notify` keeps one), none while a pass runs (`sync_now` skips). Ends with the scan.
    fn early_passes(
        retry: Arc<tokio::sync::Notify>,
        sync: std::sync::Weak<platform_wallet::manager::shielded_sync::ShieldedSyncManager>,
    ) {
        tokio::spawn(async move {
            loop {
                retry.notified().await;
                tokio::time::sleep(EARLY_PASS).await;
                let Some(sync) = sync.upgrade() else { return };
                if !sync.is_running() {
                    return;
                }
                let _ = sync.sync_now(true).await;
            }
        });
    }

    /// How long after a pass that failed on something passing the early one is.
    const EARLY_PASS: std::time::Duration = std::time::Duration::from_secs(30);

    /// The kind the screens give when the pool's scan failed
    /// [`FAILED_PASSES`] times in a row since its last success; `None` before that. Whether a
    /// balance is known or not — a known one is then from an earlier pass, and
    /// the screens say so under it.
    /// Or [`WAITED_PASSES`] in a row that failed on something passing (the
    /// connection, a node behind, SPV's quorums not ready), counted apart in `waited`.
    pub fn failing(
        failed: Option<&(u32, &'static str)>,
        waited: Option<&(u32, &'static str)>,
    ) -> Option<&'static str> {
        failed
            .filter(|(n, _)| *n >= FAILED_PASSES)
            .or(waited.filter(|(n, _)| *n >= WAITED_PASSES))
            .map(|(_, kind)| *kind)
    }

    /// Passes in a row failed on something passing before the pool says it
    /// could not be read (the architect: 6; a pass runs every minute or so).
    pub const WAITED_PASSES: u32 = 6;

    /// The Core fee rate of a withdrawal from the pool, duffs a byte (the network minimum).
    const CORE_FEE_PER_BYTE: u32 = 1;

    /// Where the notes of `pending` stand in `store`.
    pub fn create_notes<S: ShieldedStore>(
        store: &S,
        id: SubwalletId,
        pending: &PendingCreate,
    ) -> Result<CreateNotes, S::Error> {
        let notes = store.get_all_notes(id)?;
        let mut spent = 0;
        for nullifier in &pending.nullifiers {
            match notes.iter().find(|note| note.nullifier == *nullifier) {
                None => return Ok(CreateNotes::Unknown),
                Some(note) if note.is_spent => spent += 1,
                Some(_) => {}
            }
        }
        if spent == pending.nullifiers.len() {
            return Ok(CreateNotes::Spent);
        }
        let armed = store.stale_pending_spends(id)?;
        let is_armed = pending.nullifiers.iter().any(|nullifier| {
            armed
                .iter()
                .any(|(n, anchor, _, _)| n == nullifier && *anchor == pending.anchor)
        });
        Ok(if is_armed {
            CreateNotes::Armed
        } else {
            CreateNotes::Released
        })
    }

    impl Chain {
        /// Right after an unproved creation from the pool, what it left armed
        /// (see [`PendingCreate`]): the newest pending `IdentityCreate` row and the reservations
        /// linked to it. `None` when there is none to read.
        pub async fn pending_identity_create(
            &self,
            wallet: &PlatformWallet,
        ) -> Option<PendingCreate> {
            let coordinator = self.coordinator().await.ok()?;
            let id = SubwalletId::new(wallet.wallet_id(), ACCOUNT);
            let store = coordinator.store().read().await;
            let row = store
                .get_activity(id, 0, usize::MAX)
                .ok()?
                .into_iter()
                .filter(|entry| entry.status == ShieldedActivityStatus::Pending)
                .filter(|entry| matches!(entry.kind, ShieldedActivityKind::IdentityCreate { .. }))
                .max_by_key(|entry| entry.created_at_ms)?;
            let ShieldedActivityKind::IdentityCreate { identity_id } = row.kind else {
                return None;
            };
            let mine: Vec<_> = store
                .stale_pending_spends(id)
                .ok()?
                .into_iter()
                .filter(|(_, _, activity, _)| *activity == Some(row.id))
                .collect();
            let anchor = mine.first()?.1;
            Some(PendingCreate {
                identity_id,
                activity: row.id,
                anchor,
                nullifiers: mine
                    .into_iter()
                    .map(|(nullifier, _, _, _)| nullifier)
                    .collect(),
            })
        }

        /// [`create_notes`] in the wallet's own pool store; `None` while the pool
        /// is not connected.
        pub async fn pending_create_notes(
            &self,
            wallet: &PlatformWallet,
            pending: &PendingCreate,
        ) -> Option<CreateNotes> {
            let coordinator = self.coordinator().await.ok()?;
            let id = SubwalletId::new(wallet.wallet_id(), ACCOUNT);
            let store = coordinator.store().read().await;
            create_notes(&*store, id, pending).ok()
        }

        /// Connects the wallet's pool: the network-wide note store at `db` (once per run), the
        /// wallet's viewing keys (from the store, else from `seed`, which then saves them),
        /// and the background scan. Needs the masternode lists (proofs). Idempotent.
        pub async fn connect_pool(
            &self,
            wallet: &PlatformWallet,
            seed: &[u8],
            db: &Path,
        ) -> Result<(), String> {
            let manager = self.manager().await?;
            manager
                .configure_shielded(db)
                .await
                .map_err(|e| e.to_string())?;
            let coordinator = manager
                .shielded_coordinator()
                .await
                .ok_or(tr!("the pool is not set up"))?;
            if wallet.shielded_default_address(ACCOUNT).await.is_none()
                && !wallet
                    .bind_shielded_from_persisted(&[ACCOUNT], &coordinator)
                    .await
                    .map_err(|e| e.to_string())?
            {
                wallet
                    .bind_shielded(seed, &[ACCOUNT], &coordinator)
                    .await
                    .map_err(|e| e.to_string())?;
            }
            // The key of the note tags, while the seed is here.
            self.pool_tag_keys
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .insert(
                    wallet.wallet_id(),
                    evolite_local::pool_history::tag_key(seed),
                );
            let sync = manager.shielded_sync_arc();
            if !sync.is_running() {
                sync.set_interval(std::time::Duration::from_secs(60));
                Arc::clone(&sync).start();
                early_passes(self.pool_retry.clone(), Arc::downgrade(&sync));
            }
            Ok(())
        }

        /// What the snapshot shows; `None` while the pool is not connected. Local reads only. One
        /// that waits behind a scan holding the store gives up after [`POOL_READ_WAIT`]: the last
        /// read is shown instead.
        pub async fn pool_view(&self, wallet: &PlatformWallet) -> Option<PoolView> {
            let id = wallet.wallet_id();
            let read = async { self.read_pool_view(wallet).await.map(|view| (id, view)) };
            super::view_of(
                super::read_or_last(&self.last_pool, POOL_READ_WAIT, read).await,
                &id,
            )
        }

        async fn read_pool_view(&self, wallet: &PlatformWallet) -> Option<PoolView> {
            let manager = self.manager().await.ok()?;
            let coordinator = manager.shielded_coordinator().await?;
            let raw = wallet.shielded_default_address(ACCOUNT).await?;
            let address = dpp::address_funds::OrchardAddress::from_raw_bytes(&raw)
                .ok()?
                .to_bech32m_string(crate::network::dash());
            let state = coordinator.local_balance_snapshot(wallet.wallet_id()).await;
            // This run's last successful pass of this wallet, not the last pass.
            let status = self.status();
            let (credits, checked_at) = read_ledger(
                state.as_ref().ok(),
                status.pool_passed.get(&wallet.wallet_id()).copied(),
            );
            let failing = failing(
                status.pool_failed.get(&wallet.wallet_id()),
                status.pool_waited.get(&wallet.wallet_id()),
            );
            let id = SubwalletId::new(wallet.wallet_id(), ACCOUNT);
            let mut unspent: Option<(u32, u64)> = None;
            let tag_key = self
                .pool_tag_keys
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .get(&wallet.wallet_id())
                .cloned();
            let keyed = tag_key.is_some();
            let mut tags = std::collections::HashMap::new();
            let mut complete = false;
            let last = || {
                let (notes, operations) = super::last_lines(&self.last_pool, &wallet.wallet_id());
                let (spent, by_operation) = super::last_spent(&self.last_pool, &wallet.wallet_id());
                (notes, operations, spent, by_operation)
            };
            let (notes, operations, spent, spent_by_operation) = match coordinator
                .store()
                .try_read()
            {
                // A store that could not be read is not «no
                // notes, no operations»: the last lines stay, as with a busy store.
                Ok(store) => match (
                    store.get_unspent_notes(id),
                    store.get_activity(id, 0, SHOWN_OPERATIONS),
                ) {
                    (Ok(found), Ok(entries)) => {
                        // Every spent note's nullifier, and each operation's own. Not
                        // read: the last ones (review, Should).
                        let spent = match store.get_all_notes(id) {
                            Ok(all) => all
                                .iter()
                                .filter(|n| n.is_spent)
                                .map(|n| n.nullifier)
                                .collect(),
                            Err(_) => super::last_spent(&self.last_pool, &wallet.wallet_id()).0,
                        };
                        let mut spent_by_operation = std::collections::HashMap::new();
                        for e in &entries {
                            if !e.spent_nullifiers.is_empty() {
                                let mut key = [0u8; 8];
                                key.copy_from_slice(&e.id[..8]);
                                spent_by_operation
                                    .insert(u64::from_le_bytes(key), e.spent_nullifiers.clone());
                            }
                        }
                        // The notes' tags by operation; all of them only from a
                        // pass that ended and a list not cut at the shown limit.
                        if let Some(key) = tag_key.as_deref() {
                            for e in &entries {
                                let mut short = [0u8; 8];
                                short.copy_from_slice(&e.id[..8]);
                                tags.insert(
                                    u64::from_le_bytes(short),
                                    e.note_cmxs
                                        .iter()
                                        .map(|cmx| evolite_local::pool_history::tag(key, cmx))
                                        .collect::<Vec<_>>(),
                                );
                            }
                            complete = checked_at.is_some() && entries.len() < SHOWN_OPERATIONS;
                        }
                        // The same read's count and sum, for the journal.
                        unspent = Some((
                            found.len() as u32,
                            found.iter().fold(0u64, |s, n| s.saturating_add(n.value)),
                        ));
                        (
                            found.len() as u32,
                            operations(entries),
                            spent,
                            spent_by_operation,
                        )
                    }
                    _ => last(),
                },
                Err(_) => last(),
            };
            note_pool_read(pool_record(state.as_ref().map_err(|_| ()), unspent));
            Some(PoolView {
                credits,
                notes,
                address,
                checked_at,
                operations,
                failing,
                spent,
                spent_by_operation,
                tags,
                keyed,
                complete,
            })
        }

        /// The note tags' keys go with the lock (and so with a wallet's removal,
        /// which locks first): wiped as they drop.
        pub fn forget_pool_tags(&self) {
            self.pool_tag_keys
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .clear();
        }

        /// Shields `credits` from the identity the interface shows (its TRANSFER key signs);
        /// the note goes to the wallet's own private address.
        pub async fn shield_from_identity(
            &self,
            wallet: &PlatformWallet,
            keys: &key_wallet::Wallet,
            me: &dpp::prelude::Identifier,
            credits: u64,
        ) -> Result<(), PoolError> {
            let coordinator = self.coordinator().await?;
            let (identity, signer) = Self::signing(wallet, keys, me).await?;
            let id = dpp::identity::accessors::IdentityGettersV0::id(&identity);
            prove(async move {
                wallet
                    .shielded_shield_from_identity(
                        &coordinator,
                        ACCOUNT,
                        &id,
                        credits,
                        &signer,
                        &CachedOrchardProver::new(),
                    )
                    .await
                    .map(|_| ())
                    .map_err(PoolError::of)
            })
            .await?;
            let _ = wallet.identity().refresh_identity(&id).await;
            self.read_pool_now().await;
            Ok(())
        }

        /// Shields `credits` from the wallet's Platform addresses (account 0): platform-wallet
        /// picks the inputs; each is signed with its key derived from `keys`.
        pub async fn shield_from_platform_address(
            &self,
            wallet: &PlatformWallet,
            keys: &key_wallet::Wallet,
            credits: u64,
        ) -> Result<(), PoolError> {
            let coordinator = self.coordinator().await?;
            let signer = platform_address_signer(wallet, keys).await?;
            prove(async move {
                wallet
                    .shielded_shield_from_account(
                        &coordinator,
                        ACCOUNT,
                        PAYMENT_ACCOUNT,
                        credits,
                        &signer,
                        &CachedOrchardProver::new(),
                    )
                    .await
                    .map_err(PoolError::of)
            })
            .await?;
            self.read_pool_now().await;
            Ok(())
        }

        /// «Shield again»: what Platform returned to the refusal account
        /// (DIP-17 account 1) for a refused identity from the pool goes back into the pool —
        /// all platform-wallet's planner can take, less the fee reserve it keeps on the first
        /// input. The credits shielded; `Failed` when there is nothing to shield.
        pub async fn shield_refund(
            &self,
            wallet: &PlatformWallet,
            keys: &key_wallet::Wallet,
        ) -> Result<u64, PoolError> {
            let refusal = crate::spv::chain::addresses::REFUSAL_ACCOUNT;
            let coordinator = self.coordinator().await?;
            let plan = wallet
                .shielded_shield_preflight(refusal)
                .await
                .map_err(PoolError::of)?;
            let credits = plan.max_shieldable_credits;
            if !plan.can_shield || credits == 0 {
                return Err(PoolError::Failed(plan.reason.unwrap_or_else(|| {
                    tr!("Nothing was returned to put back into the pool").to_owned()
                })));
            }
            let signer =
                crate::spv::chain::addresses::address_signer_of(wallet, keys, refusal).await?;
            prove(async move {
                wallet
                    .shielded_shield_from_account(
                        &coordinator,
                        ACCOUNT,
                        refusal,
                        credits,
                        &signer,
                        &CachedOrchardProver::new(),
                    )
                    .await
                    .map_err(PoolError::of)
            })
            .await?;
            self.read_pool_now().await;
            Ok(credits)
        }

        /// Takes `credits` out of the pool to `to` (a Platform address, `tdash1…`).
        pub async fn unshield(
            &self,
            wallet: &PlatformWallet,
            seed: &[u8],
            to: &str,
            credits: u64,
        ) -> Result<(), PoolError> {
            let coordinator = self.coordinator().await?;
            prove(async move {
                wallet
                    .shielded_unshield_to(
                        &coordinator,
                        seed,
                        ACCOUNT,
                        to,
                        credits,
                        &CachedOrchardProver::new(),
                    )
                    .await
                    .map_err(PoolError::of)
            })
            .await?;
            self.read_pool_now().await;
            Ok(())
        }

        /// A private transfer of `credits` to another private address (`tdash1…`, Orchard).
        pub async fn pool_transfer(
            &self,
            wallet: &PlatformWallet,
            seed: &[u8],
            to: &str,
            credits: u64,
        ) -> Result<(), PoolError> {
            let coordinator = self.coordinator().await?;
            let to = dpp::address_funds::OrchardAddress::from_bech32m_string(to)
                .map_err(|e| e.to_string())?
                .to_raw_bytes();
            prove(async move {
                wallet
                    .shielded_transfer_to(
                        &coordinator,
                        seed,
                        ACCOUNT,
                        &to,
                        credits,
                        [0u8; 36],
                        &CachedOrchardProver::new(),
                    )
                    .await
                    .map_err(PoolError::of)
            })
            .await?;
            self.read_pool_now().await;
            Ok(())
        }

        /// Takes `credits` out of the pool to a Core address: Platform pays it out with the
        /// next withdrawal batch, minutes later, like a credit withdrawal.
        pub async fn pool_withdraw(
            &self,
            wallet: &PlatformWallet,
            seed: &[u8],
            to: &str,
            credits: u64,
        ) -> Result<(), PoolError> {
            let coordinator = self.coordinator().await?;
            prove(async move {
                wallet
                    .shielded_withdraw_to(
                        &coordinator,
                        seed,
                        ACCOUNT,
                        to,
                        credits,
                        CORE_FEE_PER_BYTE,
                        &CachedOrchardProver::new(),
                    )
                    .await
                    .map_err(PoolError::of)
            })
            .await?;
            self.read_pool_now().await;
            Ok(())
        }

        /// Shields `duffs` of Core funds: an asset lock (proved by InstantSend or ChainLock),
        /// whose value less Platform's fee becomes a note at the wallet's own private address.
        /// A lock that an earlier try left unfinished is finished instead and no new one is made,
        /// whatever `duffs` says: its money is already locked.
        pub async fn shield_from_core(
            &self,
            wallet: &PlatformWallet,
            keys: &key_wallet::Wallet,
            duffs: u64,
        ) -> Result<(), PoolError> {
            let coordinator = self.coordinator().await?;
            let raw = wallet
                .shielded_default_address(ACCOUNT)
                .await
                .ok_or(tr!("The private pool is not connected yet"))?;
            let address = dpp::address_funds::OrchardAddress::from_raw_bytes(&raw)
                .map_err(|e| e.to_string())?;
            let funding = match unfinished_lock(wallet).await {
                Some(lock) => platform_wallet::AssetLockFunding::FromExistingAssetLock {
                    out_point: lock.out_point,
                    consume_invitation_voucher: false,
                },
                None => {
                    // No new asset lock while the funding keys are unchecked.
                    self.require_funding_keys(wallet).await?;
                    platform_wallet::AssetLockFunding::FromWalletBalance {
                        amount_duffs: duffs,
                        account_index: 0,
                    }
                }
            };
            let signer = crate::identity::AssetLockSigner(keys.clone());
            // Only final coins (SPV item 3).
            self.with_final_coins(
                wallet,
                false,
                prove(async move {
                    wallet
                        .shielded_fund_from_asset_lock(
                            &coordinator,
                            funding,
                            vec![(address, None)],
                            &signer,
                            &CachedOrchardProver::new(),
                            None,
                            0,
                            None,
                            None,
                            None,
                        )
                        .await
                        .map_err(PoolError::of)
                }),
            )
            .await?;
            self.read_pool_now().await;
            Ok(())
        }

        /// Shields the mixed-coin lock `out_point` ([`Self::mixed_lock`]
        /// made it for the pool) into the wallet's pool: everything it credits, less Platform's
        /// fee. A shield cut short is finished from the same lock (`unfinished_pool_shield`).
        pub async fn shield_from_lock(
            &self,
            wallet: &PlatformWallet,
            keys: &key_wallet::Wallet,
            out_point: key_wallet::dashcore::OutPoint,
        ) -> Result<(), PoolError> {
            let coordinator = self.coordinator().await?;
            let raw = wallet
                .shielded_default_address(ACCOUNT)
                .await
                .ok_or(tr!("The private pool is not connected yet"))?;
            let address = dpp::address_funds::OrchardAddress::from_raw_bytes(&raw)
                .map_err(|e| e.to_string())?;
            let funding = platform_wallet::AssetLockFunding::FromExistingAssetLock {
                out_point,
                consume_invitation_voucher: false,
            };
            let signer = crate::identity::AssetLockSigner(keys.clone());
            prove(async move {
                wallet
                    .shielded_fund_from_asset_lock(
                        &coordinator,
                        funding,
                        vec![(address, None)],
                        &signer,
                        &CachedOrchardProver::new(),
                        None,
                        0,
                        None,
                        None,
                        None,
                    )
                    .await
                    .map_err(PoolError::of)
            })
            .await?;
            self.read_pool_now().await;
            Ok(())
        }

        /// Takes `credits` out of the pool into the credits of `identity`: the identity gets
        /// `credits`, Platform's fee comes from the notes on top.
        pub async fn top_up_from_pool(
            &self,
            wallet: &PlatformWallet,
            seed: &[u8],
            identity: &dpp::prelude::Identifier,
            credits: u64,
        ) -> Result<(), PoolError> {
            let coordinator = self.coordinator().await?;
            prove(async move {
                wallet
                    .shielded_identity_top_up_from_pool(
                        &coordinator,
                        seed,
                        ACCOUNT,
                        identity,
                        credits,
                        &CachedOrchardProver::new(),
                    )
                    .await
                    .map(|_| ())
                    .map_err(PoolError::of)
            })
            .await?;
            let _ = wallet.identity().refresh_identity(identity).await;
            self.read_pool_now().await;
            Ok(())
        }

        /// An identity created privately from the pool, in DIP-9 slot `index` with
        /// that slot's keys: the notes pay `exit` (credits, one of the network's exits), the
        /// identity gets it minus the fee, the change stays in the pool. `refusal`: the fresh
        /// Platform address the money goes to if Platform refuses the creation. Returns the
        /// new identity's id (base58) and its credits, proved (`None`: that read failed). [`PoolError::Unconfirmed`]: it went out and its result
        /// is not proved — never sent again; the identity is looked for by its slot.
        #[allow(clippy::too_many_arguments)]
        pub async fn create_identity_from_pool(
            &self,
            wallet: &PlatformWallet,
            seed: &[u8],
            keys: &key_wallet::Wallet,
            index: u32,
            exit: u64,
            refusal: dpp::address_funds::PlatformAddress,
        ) -> Result<(String, Option<u64>), PoolError> {
            use dpp::platform_value::string_encoding::Encoding;
            use dpp::state_transition::public_key_in_creation::IdentityPublicKeyInCreation;
            let coordinator = self.coordinator().await?;
            let new_keys = crate::identity::new_identity_keys(keys, index)?;
            let mut signer = crate::key_signer::KeySigner::default();
            signer.add_identity_public_keys(new_keys.iter().cloned());
            let public: Vec<_> = new_keys
                .into_iter()
                .map(|(key, _)| {
                    let creation = IdentityPublicKeyInCreation::from(&key);
                    (key, creation)
                })
                .collect();
            let id = prove(async move {
                wallet
                    .shielded_identity_create_from_pool(
                        &coordinator,
                        seed,
                        ACCOUNT,
                        index,
                        public,
                        exit,
                        refusal,
                        &signer,
                        &CachedOrchardProver::new(),
                    )
                    .await
                    .map_err(PoolError::of)
            })
            .await?;
            let _ = wallet.identity().refresh_identity(&id).await;
            // Its credits, proved: the exit less them is the fee taken.
            let credits = wallet.identity().refresh_identity_balance(&id).await.ok();
            self.read_pool_now().await;
            Ok((id.to_string(Encoding::Base58), credits))
        }

        async fn coordinator(
            &self,
        ) -> Result<Arc<platform_wallet::wallet::shielded::NetworkShieldedCoordinator>, String>
        {
            self.manager()
                .await?
                .shielded_coordinator()
                .await
                .ok_or_else(|| tr!("The private pool is not connected yet").to_owned())
        }
    }

    /// Runs a move that builds an Orchard proof on a blocking thread of this runtime: the proof
    /// takes the CPU for tens of seconds and must not hold a worker the loop needs.
    async fn prove<F, T>(work: F) -> Result<T, PoolError>
    where
        F: std::future::Future<Output = Result<T, PoolError>>,
    {
        let handle = tokio::runtime::Handle::current();
        tokio::task::block_in_place(move || handle.block_on(work))
    }

    impl Chain {
        /// Reads the pool on Platform now, after a move: the change note and the spent ones
        /// show at once instead of at the next background pass.
        pub async fn read_pool_now(&self) {
            if let Ok(manager) = self.manager().await {
                let _ = manager.shielded_sync().sync_now(true).await;
            }
        }
    }

    /// The Platform payment account evolite receives on (`tdash1…`, DIP-17 account 0).
    const PAYMENT_ACCOUNT: u32 = 0;

    /// A signer of the wallet's Platform addresses: every address of the payment account that
    /// platform-wallet knows, with its private key derived from `keys` (dropped with the signer).
    async fn platform_address_signer(
        wallet: &PlatformWallet,
        keys: &key_wallet::Wallet,
    ) -> Result<crate::key_signer::KeySigner, String> {
        crate::spv::chain::addresses::address_signer(wallet, keys).await
    }

    /// The Core address an output script pays, on this network.
    fn core_address_of(script: &[u8]) -> Option<String> {
        let script = key_wallet::dashcore::ScriptBuf::from_bytes(script.to_vec());
        key_wallet::dashcore::Address::from_script(&script, crate::network::dash())
            .ok()
            .map(|a| a.to_string())
    }

    /// The rows newest first, as platform-wallet orders them for display: notes found by the
    /// scan have no time (`created_at_ms` 0, "time unknown") and come after the dated rows, in
    /// chain order by `min_note_position` — the same on every device. The
    /// history's sort by time keeps that order among them.
    pub fn operations(mut entries: Vec<ShieldedActivityEntry>) -> Vec<Activity> {
        sort_activity_for_display(&mut entries);
        entries.iter().filter_map(operation).collect()
    }

    /// One history row as the screen shows it; failed and abandoned moves are left out.
    fn operation(entry: &ShieldedActivityEntry) -> Option<Activity> {
        let proof = match entry.status {
            ShieldedActivityStatus::Confirmed => Proof::Proved,
            ShieldedActivityStatus::Pending => Proof::Sending,
            _ => return None,
        };
        let duffs = crate::identity::credits_as_duffs(entry.amount);
        let fee = entry.fee.map(crate::identity::credits_as_duffs);
        let (kind, amount) = match (&entry.kind, entry.direction) {
            (ShieldedActivityKind::Shield | ShieldedActivityKind::ShieldFromAssetLock, _)
            | (ShieldedActivityKind::ShieldFromIdentity { .. }, _) => {
                (ActivityKind::Shielded { from: None }, duffs)
            }
            (_, ShieldedDirection::In) => (ActivityKind::PoolReceived, duffs),
            // Into an identity of ours — its creation or a top-up, by its id.
            (
                ShieldedActivityKind::IdentityCreate { identity_id }
                | ShieldedActivityKind::IdentityTopUp { identity_id },
                _,
            ) => (
                ActivityKind::PoolToIdentity {
                    identity: dpp::prelude::Identifier::from(*identity_id)
                        .to_string(dpp::platform_value::string_encoding::Encoding::Base58),
                    creates: matches!(entry.kind, ShieldedActivityKind::IdentityCreate { .. }),
                },
                // default-ok: a live entry knows its fee; without one only what moved
                -(duffs + fee.unwrap_or(0)),
            ),
            // To our own private address: only the fee leaves.
            (_, ShieldedDirection::SelfTransfer) => (
                ActivityKind::SelfTransfer { moved: 0 },
                // default-ok: a restored line: its fee is not known, shown without
                -fee.unwrap_or_default(),
            ),
            // default-ok: a restored line: its fee is not known, shown without
            (_, ShieldedDirection::Out) => (ActivityKind::PoolSent, -(duffs + fee.unwrap_or(0))),
        };
        let mut id = [0u8; 8];
        id.copy_from_slice(&entry.id[..8]);
        // The source of a shield, which only the scan knows.
        let (mut layers, flow) = crate::layers::of(&kind, Layer::Platform);
        layers |= match entry.kind {
            ShieldedActivityKind::ShieldFromAssetLock => evolite_api::layer::CORE,
            ShieldedActivityKind::ShieldFromIdentity { .. } => evolite_api::layer::IDENTITY,
            ShieldedActivityKind::Shield => evolite_api::layer::PLATFORM_ADDRESS,
            _ => 0,
        };
        Some(Activity {
            id: u64::from_le_bytes(id),
            kind,
            chain: Layer::Platform,
            at: (entry.created_at_ms / 1000) as i64,
            amount,
            proof,
            txid: None,
            fee,
            block: entry.block_height.map(|h| h as u32),
            // A withdrawal to Core names its address (the live entry keeps the
            // output's script), so the core can tell one to the wallet's own Core balance.
            address: match entry.kind {
                ShieldedActivityKind::Withdrawal => {
                    entry.counterparty.as_deref().and_then(core_address_of)
                }
                _ => None,
            },
            layers,
            flow,
            key: format!("pool:{:016x}", u64::from_le_bytes(id)),
            detail: None,
            note: None,
            rate: None,
            tax_transfer: false,
        })
    }
}

#[cfg(all(test, feature = "pool"))]
mod pool_record_tests {
    use super::imp::pool_record;
    use platform_wallet::wallet::shielded::{
        ShieldedBalanceSource, ShieldedLocalAccountBalance, ShieldedLocalBalanceSnapshot,
        ShieldedLocalBalanceState,
    };

    /// The journal's pool line — the ledger as it is, the same read's notes; a busy
    /// store says so, an unready ledger has no numbers. Numbers only.
    #[test]
    fn a_pool_read_is_written_by_its_numbers() {
        let ready = ShieldedLocalBalanceState::Ready(ShieldedLocalBalanceSnapshot {
            accounts: [(
                0,
                ShieldedLocalAccountBalance {
                    spendable_credits: 0,
                    last_scanned_index: Some(4_200),
                    source: ShieldedBalanceSource::ScannedThisSession,
                },
            )]
            .into(),
        });
        use crate::diag::Record;
        assert_eq!(
            pool_record(Ok(&ready), Some((8, 10_671_340_000))),
            Record::PoolRead {
                ledger: "ready",
                has_account: true,
                spendable: Some(0),
                unspent: Some(8),
                unspent_sum: Some(10_671_340_000),
                last_scanned: Some(4_200),
                source: "scanned",
                notes: "fresh",
            }
        );
        assert_eq!(
            pool_record(Ok(&ShieldedLocalBalanceState::RestoreIncomplete), None),
            Record::PoolRead {
                ledger: "restore_incomplete",
                has_account: false,
                spendable: None,
                unspent: None,
                unspent_sum: None,
                last_scanned: None,
                source: "",
                notes: "cache",
            }
        );
        assert!(matches!(
            pool_record(Err(()), None),
            Record::PoolRead {
                ledger: "error",
                ..
            }
        ));
        // Ready without the wallet's account: said so, no numbers of it.
        let empty = ShieldedLocalBalanceState::Ready(ShieldedLocalBalanceSnapshot::default());
        assert!(matches!(
            pool_record(Ok(&empty), Some((8, 1))),
            Record::PoolRead {
                has_account: false,
                spendable: None,
                ..
            }
        ));
    }

    /// The architect: a ledger Ready without the wallet's account is not a known
    /// 0 — no time, so the screens say «not known yet»; with it, its credits and the time.
    /// Mutant: `map_or(0, …)` with the time — the 0 shown as known.
    #[test]
    fn a_ledger_without_the_account_is_not_known() {
        use super::imp::read_ledger;
        let empty = ShieldedLocalBalanceState::Ready(ShieldedLocalBalanceSnapshot::default());
        assert_eq!(read_ledger(Some(&empty), Some(1_800)), (0, None));
        let ready = ShieldedLocalBalanceState::Ready(ShieldedLocalBalanceSnapshot {
            accounts: [(
                0,
                ShieldedLocalAccountBalance {
                    spendable_credits: 5,
                    last_scanned_index: None,
                    source: ShieldedBalanceSource::ScannedThisSession,
                },
            )]
            .into(),
        });
        assert_eq!(read_ledger(Some(&ready), Some(1_800)), (5, Some(1_800)));
        // No successful pass in this run — not known, whatever the ledger says;
        // a successful one makes it known, with its time. Mutant: the time of any pass.
        assert_eq!(
            read_ledger(Some(&ready), None),
            (0, None),
            "failed passes only"
        );
        // (3): 3 failures in a row since the last success say why; before them, not. (B):
        // known or not — the four cases (unknown/known × under/at 3) are the screen's, in
        // shielded.rs `pool_line` / `stale_line`.
        use super::imp::failing;
        assert_eq!(failing(Some(&(3, "timeout")), None), Some("timeout"));
        assert_eq!(failing(Some(&(2, "timeout")), None), None, "not yet");
        assert_eq!(
            failing(Some(&(5, "proof")), None),
            Some("proof"),
            "after a success too"
        );
        assert_eq!(failing(None, None), None);
        // What passes by itself, to 6.
        assert_eq!(failing(None, Some(&(5, "network"))), None, "not yet");
        assert_eq!(failing(None, Some(&(6, "stale_node"))), Some("stale_node"));
        assert_eq!(
            failing(Some(&(1, "proof")), Some(&(6, "network"))),
            Some("network"),
            "either threshold"
        );
    }

    /// The remaining ledger and source names: unbound, restored, and no history.
    #[test]
    fn a_pool_read_names_unbound_restored_and_no_history() {
        let unbound = ShieldedLocalBalanceState::Unbound;
        assert!(matches!(
            pool_record(Ok(&unbound), None),
            crate::diag::Record::PoolRead {
                ledger: "unbound",
                has_account: false,
                notes: "cache",
                ..
            }
        ));
        let ready = |source| {
            ShieldedLocalBalanceState::Ready(ShieldedLocalBalanceSnapshot {
                accounts: [(
                    0,
                    ShieldedLocalAccountBalance {
                        spendable_credits: 7,
                        last_scanned_index: None,
                        source,
                    },
                )]
                .into(),
            })
        };
        assert!(matches!(
            pool_record(Ok(&ready(ShieldedBalanceSource::Restored)), Some((2, 3))),
            crate::diag::Record::PoolRead {
                source: "restored",
                notes: "fresh",
                ..
            }
        ));
        assert!(matches!(
            pool_record(Ok(&ready(ShieldedBalanceSource::NoHistory)), None),
            crate::diag::Record::PoolRead {
                source: "none",
                notes: "cache",
                ..
            }
        ));
    }
}

#[cfg(all(test, feature = "pool"))]
mod display_order_tests {
    use super::imp::operations;
    use platform_wallet::wallet::shielded::{
        ShieldedActivityEntry, ShieldedActivityKind, ShieldedActivityStatus, ShieldedDirection,
    };

    fn found(n: u8, position: Option<u64>) -> ShieldedActivityEntry {
        ShieldedActivityEntry {
            id: [n; 32],
            kind: ShieldedActivityKind::Received,
            direction: ShieldedDirection::In,
            amount: 1_000_000 * u64::from(n),
            fee: None,
            counterparty: None,
            memo: None,
            block_height: None,
            status: ShieldedActivityStatus::Confirmed,
            created_at_ms: 0,
            min_note_position: position,
            note_cmxs: Vec::new(),
            spent_nullifiers: Vec::new(),
        }
    }

    /// Notes the scan found have no time: "time unknown" (0, not 1970), after the
    /// dated rows, later in the chain first, the history's sort by time keeping that order.
    #[test]
    fn undated_notes_come_last_in_chain_order() {
        let dated = ShieldedActivityEntry {
            created_at_ms: 1_700_000_000_000,
            ..found(9, None)
        };
        let rows = operations(vec![
            found(1, Some(10)),
            found(2, None),
            dated,
            found(3, Some(30)),
        ]);
        let mut history = rows.clone();
        history.sort_by_key(|a| std::cmp::Reverse(a.at));
        // Credits shown as duffs (1 000 credits each).
        let amounts: Vec<_> = history.iter().map(|a| (a.at, a.amount)).collect();
        assert_eq!(
            amounts,
            vec![(1_700_000_000, 9_000), (0, 3_000), (0, 1_000), (0, 2_000)]
        );
        assert_eq!(rows, history);
    }
}

#[cfg(not(feature = "pool"))]
impl Chain {
    pub async fn connect_pool(&self, _: &PlatformWallet, _: &[u8], _: &Path) -> Result<(), String> {
        Err(NO_POOL.into())
    }

    pub fn forget_pool_tags(&self) {}

    pub async fn pool_view(&self, _: &PlatformWallet) -> Option<PoolView> {
        None
    }

    pub async fn shield_from_platform_address(
        &self,
        _: &PlatformWallet,
        _: &key_wallet::Wallet,
        _: u64,
    ) -> Result<(), PoolError> {
        Err(NO_POOL.into())
    }

    pub async fn shield_from_identity(
        &self,
        _: &PlatformWallet,
        _: &key_wallet::Wallet,
        _: &dpp::prelude::Identifier,
        _: u64,
    ) -> Result<(), PoolError> {
        Err(NO_POOL.into())
    }

    pub async fn unshield(
        &self,
        _: &PlatformWallet,
        _: &[u8],
        _: &str,
        _: u64,
    ) -> Result<(), PoolError> {
        Err(NO_POOL.into())
    }

    pub async fn pool_transfer(
        &self,
        _: &PlatformWallet,
        _: &[u8],
        _: &str,
        _: u64,
    ) -> Result<(), PoolError> {
        Err(NO_POOL.into())
    }

    pub async fn pool_withdraw(
        &self,
        _: &PlatformWallet,
        _: &[u8],
        _: &str,
        _: u64,
    ) -> Result<(), PoolError> {
        Err(NO_POOL.into())
    }

    pub async fn shield_from_core(
        &self,
        _: &PlatformWallet,
        _: &key_wallet::Wallet,
        _: u64,
    ) -> Result<(), PoolError> {
        Err(NO_POOL.into())
    }

    pub async fn top_up_from_pool(
        &self,
        _: &PlatformWallet,
        _: &[u8],
        _: &dpp::prelude::Identifier,
        _: u64,
    ) -> Result<(), PoolError> {
        Err(NO_POOL.into())
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn create_identity_from_pool(
        &self,
        _: &PlatformWallet,
        _: &[u8],
        _: &key_wallet::Wallet,
        _: u32,
        _: u64,
        _: dpp::address_funds::PlatformAddress,
    ) -> Result<(String, Option<u64>), PoolError> {
        Err(NO_POOL.into())
    }

    pub async fn shield_refund(
        &self,
        _: &PlatformWallet,
        _: &key_wallet::Wallet,
    ) -> Result<u64, PoolError> {
        Err(NO_POOL.into())
    }

    pub async fn shield_from_lock(
        &self,
        _: &PlatformWallet,
        _: &key_wallet::Wallet,
        _: key_wallet::dashcore::OutPoint,
    ) -> Result<(), PoolError> {
        Err(NO_POOL.into())
    }

    pub async fn pending_identity_create(&self, _: &PlatformWallet) -> Option<PendingCreate> {
        None
    }

    pub async fn pending_create_notes(
        &self,
        _: &PlatformWallet,
        _: &PendingCreate,
    ) -> Option<CreateNotes> {
        None
    }
}

/// The pool's fees, in duffs, from Platform's own formulas at `version` — the ones its builders
/// carve from the notes and its consensus checks — for a bundle of two Orchard actions (one or
/// two notes spent). Shielding from addresses is metered by Platform; its formula gives the floor.
#[cfg(feature = "pool")]
pub fn set_fees(fees: &mut evolite_api::Fees, version: &dpp::version::PlatformVersion) {
    use dpp::shielded::{
        compute_minimum_shielded_fee, compute_shielded_identity_balance_write_fee,
        compute_shielded_identity_create_fee, compute_shielded_identity_top_up_fee,
        compute_shielded_unshield_fee, compute_shielded_withdrawal_fee,
    };
    // Rounded up: a fee is never shown smaller than it is.
    let duffs = |credits: Result<u64, dpp::ProtocolError>| {
        credits.ok().map(|c| c.div_ceil(1000) as evolite_api::Duffs)
    };
    const ACTIONS: usize = 2;
    if let Some(fee) = duffs(compute_minimum_shielded_fee(ACTIONS, version)) {
        fees.pool_transfer = fee;
        fees.shield_from_address = fee;
        // What platform-wallet keeps on the first address (`shield_fee_reserve_credits`).
        fees.shield_reserve = 2 * fee;
    }
    if let Some(fee) = duffs(compute_shielded_identity_balance_write_fee(
        ACTIONS, version,
    )) {
        fees.shield = fee;
    }
    if let Some(fee) = duffs(compute_shielded_unshield_fee(ACTIONS, version)) {
        fees.unshield = fee;
    }
    if let Some(fee) = duffs(compute_shielded_withdrawal_fee(ACTIONS, version)) {
        fees.pool_withdrawal = fee;
    }
    if let Some(fee) = duffs(compute_shielded_identity_top_up_fee(ACTIONS, version)) {
        fees.pool_top_up = fee;
    }
    // Creating an identity from the pool — its six keys, two actions — and the exits
    // the network takes now (a fixed set, so every exit of a size looks alike). Platform's
    // formula is the floor; Drive charges the new identity's processing and storage on top when
    // it runs it.
    if let Some(fee) = duffs(compute_shielded_identity_create_fee(
        ACTIONS,
        crate::identity::NEW_IDENTITY_KEY_COUNT,
        version,
    )) {
        // The floor, and the upper estimate with nothing measured; the core puts the
        // network's measurements in (`evolite_local::pool_fees`).
        fees.pool_identity_create_floor = fee;
        fees.pool_identity_create = evolite_local::pool_fees::upper(fee, &[]);
    }
    fees.pool_identity_exits = version
        .drive_abci
        .validation_and_processing
        .event_constants
        .shielded_identity_create_denominations
        .iter()
        .map(|credits| (credits / 1000) as evolite_api::Duffs)
        .collect();
    // A shield from Core: the base fee plus the asset lock's processing cost, both taken from
    // the lock (platform-wallet's `shield_from_asset_lock_pool_fee`).
    let lock_cost = version
        .dpp
        .state_transitions
        .identities
        .asset_locks
        .required_asset_lock_duff_balance_for_processing_start_for_address_funding;
    if let Ok(base) = compute_minimum_shielded_fee(ACTIONS, version) {
        fees.shield_from_core =
            base.div_ceil(1000) as evolite_api::Duffs + lock_cost as evolite_api::Duffs;
    }
}

/// The fees at protocol `version`, for the tests.
#[cfg(all(test, feature = "pool"))]
#[allow(clippy::unwrap_used, reason = "test code")]
fn fees_at(version: u32) -> evolite_api::Fees {
    let mut fees = crate::convert::fees(0);
    set_fees(
        &mut fees,
        dpp::version::PlatformVersion::get(version).unwrap(),
    );
    fees
}

#[cfg(not(feature = "pool"))]
pub fn set_fees(_: &mut evolite_api::Fees, _: &dpp::version::PlatformVersion) {}

#[cfg(all(test, feature = "pool"))]
mod tests {
    #![allow(clippy::expect_used, reason = "tests")]
    use super::*;

    /// The floor is the formula's, and the fee shown with nothing
    /// measured is 2.5 times it — above what testnet took (257,687 on T-1, 336,000 on
    /// 2026-11-25).
    #[test]
    fn the_identity_from_the_pool_fee_covers_what_testnet_took() {
        // Testnet's own protocol, as measured there.
        let version = crate::network::version_known(evolite_api::Network::Testnet);
        let mut fees = crate::convert::fees(0);
        set_fees(&mut fees, version);
        let floor = dpp::shielded::compute_shielded_identity_create_fee(
            2,
            crate::identity::NEW_IDENTITY_KEY_COUNT,
            version,
        )
        .unwrap()
        .div_ceil(1000) as evolite_api::Duffs;
        assert_eq!(fees.pool_identity_create_floor, floor);
        assert_eq!(fees.pool_identity_create, (floor * 25 + 9) / 10);
        assert!(
            fees.pool_identity_create >= 336_000,
            "{}",
            fees.pool_identity_create
        );
    }
    use evolite_api::{ActivityKind, Chain as Layer, Proof};

    const WAIT: std::time::Duration = std::time::Duration::from_millis(30);

    /// At most this: a read that never ends must not take the test with it.
    async fn bounded<T>(work: impl std::future::Future<Output = T>) -> T {
        tokio::time::timeout(std::time::Duration::from_secs(5), work)
            .await
            .expect("waited behind the read")
    }

    fn a_line(id: u64) -> Activity {
        Activity {
            id,
            kind: ActivityKind::PoolSent,
            chain: Layer::Platform,
            at: 1_000,
            amount: -1_000,
            proof: Proof::Proved,
            txid: None,
            fee: None,
            block: None,
            address: None,
            layers: evolite_api::layer::POOL,
            flow: evolite_api::Flow::Out,
            key: String::new(),
            detail: None,
            note: None,
            rate: None,
            tax_transfer: false,
        }
    }

    fn a_view(notes: u32, operations: Vec<Activity>) -> PoolView {
        PoolView {
            credits: 5,
            notes,
            address: "tdash1".to_owned(),
            checked_at: None,
            operations,
            failing: None,
            spent: Vec::new(),
            spent_by_operation: Default::default(),
            tags: Default::default(),
            keyed: false,
            complete: false,
        }
    }

    /// The store busy, a read keeps the wallet's last notes and lines.
    #[test]
    fn a_busy_store_keeps_the_wallets_last_notes_and_lines() {
        let last = std::sync::Mutex::new(Some((1u8, a_view(3, vec![a_line(9)]))));
        assert_eq!(last_lines(&last, &1), (3, vec![a_line(9)]));
    }

    /// The store busy, a read keeps the wallet's
    /// last spent nullifiers, so a pool withdrawal does not read «from Platform» for one
    /// snapshot; another wallet's, or none read yet, give none.
    #[test]
    fn a_busy_store_keeps_the_wallets_last_spent_nullifiers() {
        let mut view = a_view(3, vec![a_line(9)]);
        view.spent = vec![[7; 32]];
        view.spent_by_operation.insert(5, vec![[7; 32]]);
        let last = std::sync::Mutex::new(Some((1u8, view)));
        let (spent, by_operation) = last_spent(&last, &1);
        assert_eq!(spent, vec![[7; 32]]);
        assert_eq!(by_operation.get(&5), Some(&vec![[7; 32]]));
        assert!(last_spent(&last, &2).0.is_empty(), "another wallet's");
        let none = std::sync::Mutex::new(None::<(u8, PoolView)>);
        assert!(last_spent(&none, &1).0.is_empty());
    }

    #[test]
    fn a_busy_store_with_no_last_read_of_the_wallet_has_none() {
        let none = std::sync::Mutex::new(None::<(u8, PoolView)>);
        assert_eq!(last_lines(&none, &1), (0, Vec::new()));
        let other = std::sync::Mutex::new(Some((2u8, a_view(3, vec![a_line(9)]))));
        assert_eq!(last_lines(&other, &1), (0, Vec::new()), "another wallet's");
    }

    /// P3: what `pool_view` does with the read. `pool_view` itself needs a connected
    /// pool (a [`PlatformWallet`]), so the filter is apart.
    #[test]
    fn another_wallets_last_read_is_not_shown() {
        assert_eq!(view_of(Some((2u8, 7)), &1), None);
        assert_eq!(view_of(Some((1u8, 7)), &1), Some(7));
        assert_eq!(view_of(None::<(u8, u32)>, &1), None);
    }

    /// A scan held the store and the snapshot stood 4 s, or more, behind it.
    #[tokio::test]
    async fn the_snapshot_does_not_wait_behind_a_read_of_the_pool() {
        let last = std::sync::Mutex::new(Some(7));
        let shown = bounded(read_or_last(&last, WAIT, std::future::pending())).await;
        assert_eq!(shown, Some(7), "what was read last");
        assert_eq!(*last.lock().unwrap(), Some(7), "and it is kept");
    }

    #[tokio::test]
    async fn nothing_read_yet_and_a_read_that_waits_is_nothing() {
        let last = std::sync::Mutex::new(None::<u32>);
        assert_eq!(
            bounded(read_or_last(&last, WAIT, std::future::pending())).await,
            None
        );
    }

    #[tokio::test]
    async fn a_read_in_time_is_shown_and_kept() {
        let last = std::sync::Mutex::new(Some(7));
        assert_eq!(read_or_last(&last, WAIT, async { Some(9) }).await, Some(9));
        assert_eq!(*last.lock().unwrap(), Some(9));
        // Not connected any more: none is shown, not the old one.
        assert_eq!(read_or_last(&last, WAIT, async { None }).await, None);
        assert_eq!(*last.lock().unwrap(), None);
    }

    /// A pass stamped after it failed does not make a ledger that is not ready a read
    /// 0; a ready one — an empty pool too — is read at the pass's time.
    #[test]
    fn the_pool_is_read_only_when_its_ledger_is_ready() {
        use platform_wallet::wallet::shielded::{
            ShieldedLocalAccountBalance, ShieldedLocalBalanceSnapshot, ShieldedLocalBalanceState,
        };
        let stamp = Some(1_793_000_000);
        for state in [
            None,
            Some(ShieldedLocalBalanceState::Unbound),
            Some(ShieldedLocalBalanceState::RestoreIncomplete),
        ] {
            assert_eq!(
                imp::read_ledger(state.as_ref(), stamp),
                (0, None),
                "{state:?}"
            );
        }
        let ready = |credits| {
            let mut snapshot = ShieldedLocalBalanceSnapshot::default();
            snapshot.accounts.insert(
                ACCOUNT,
                ShieldedLocalAccountBalance {
                    spendable_credits: credits,
                    last_scanned_index: Some(0),
                    ..Default::default()
                },
            );
            ShieldedLocalBalanceState::Ready(snapshot)
        };
        assert_eq!(
            imp::read_ledger(Some(&ready(0)), stamp),
            (0, Some(1_793_000_000))
        );
        assert_eq!(
            imp::read_ledger(Some(&ready(250_000)), stamp),
            (250_000, Some(1_793_000_000))
        );
        // Ready before the first successful pass of this run: not known — no
        // notes are kept on disk, so a «ready» amount before a scan is no amount.
        assert_eq!(imp::read_ledger(Some(&ready(7)), None), (0, None));
    }

    /// What testnet charged on 2026-10-31 (protocol 15): an unshield of 0.005 DASH took
    /// 120 223 duffs, a withdrawal to Core 226 480 — the formulas give the same.
    #[test]
    fn pool_fees_are_what_platform_charges() {
        let fees = fees_at(15);
        // The base fee plus the asset lock's 50 000 duffs of processing.
        assert_eq!(fees.shield_from_core, 164_140);
        assert_eq!(fees.pool_top_up, 114_360);
        assert_eq!(fees.unshield, 120_223);
        assert_eq!(fees.pool_withdrawal, 226_480);
        assert_eq!(fees.pool_transfer, 114_140);
        assert_eq!(fees.shield, 149_760);
        assert_eq!(fees.shield_reserve, 2 * fees.shield_from_address);
    }
}

/// On each network a private (Orchard) address and a Platform
/// address share the prefix (`tdash1` / `dash1`). [`evolite_api::address::kind`] says only «this
/// network's»; which of the two it is, the core asks dpp ([`is_private_address`]) and the screens
/// tell by length (`evolite-ui` `shielded::is_private_address`: longer than 64). Real addresses of
/// both kinds, on both networks, agree with both.
#[cfg(all(test, feature = "pool"))]
mod address_kind_tests {
    #![allow(clippy::expect_used, reason = "tests")]
    use dpp::address_funds::{OrchardAddress, PlatformAddress};
    use evolite_api::address::{AddressKind, kind};

    /// A real Orchard address: the first raw bytes dpp takes as one.
    fn orchard() -> OrchardAddress {
        (0u8..=255)
            .find_map(|seed| {
                let raw = std::array::from_fn(|i| seed.wrapping_add(i as u8).wrapping_mul(31));
                OrchardAddress::from_raw_bytes(&raw).ok()
            })
            .expect("an Orchard address")
    }

    #[test]
    fn a_private_and_a_platform_address_are_told_apart_on_both_networks() {
        let private = orchard();
        for (dash, ours, other) in [
            (
                key_wallet::Network::Testnet,
                evolite_api::Network::Testnet,
                evolite_api::Network::Mainnet,
            ),
            (
                key_wallet::Network::Mainnet,
                evolite_api::Network::Mainnet,
                evolite_api::Network::Testnet,
            ),
        ] {
            let private = private.to_bech32m_string(dash);
            for platform in [
                PlatformAddress::P2pkh([7; 20]),
                PlatformAddress::P2sh([9; 20]),
            ] {
                let platform = platform.to_bech32m_string(dash);
                assert!(super::is_private_address(&private), "{private}");
                assert!(!super::is_private_address(&platform), "{platform}");
                // The screens' rule.
                assert!(private.len() > 64, "{private}");
                assert!(platform.len() <= 64, "{platform}");
                for address in [&private, &platform] {
                    assert_eq!(kind(address, ours), AddressKind::Platform, "{address}");
                    assert_eq!(
                        kind(address, other),
                        AddressKind::WrongNetwork { found: ours },
                        "{address}"
                    );
                }
            }
        }
    }
}

/// Where an unproved creation's notes stand, on platform-wallet's own store.
#[cfg(all(test, feature = "pool"))]
mod pending_create_tests {
    #![allow(clippy::unwrap_used, reason = "tests")]
    use super::imp::create_notes;
    use super::{CreateNotes, PendingCreate};
    use platform_wallet::wallet::shielded::{
        InMemoryShieldedStore, ShieldedNote, ShieldedStore, SubwalletId,
    };

    const ANCHOR: [u8; 32] = [7; 32];
    const ACTIVITY: [u8; 32] = [9; 32];

    fn id() -> SubwalletId {
        SubwalletId::new([1; 32], 0)
    }

    fn note(n: u8) -> ShieldedNote {
        ShieldedNote {
            position: u64::from(n),
            cmx: [n; 32],
            nullifier: [n; 32],
            block_height: 10,
            is_spent: false,
            value: 1_000_000,
            note_data: Vec::new(),
        }
    }

    fn pending() -> PendingCreate {
        PendingCreate {
            identity_id: [3; 32],
            activity: ACTIVITY,
            anchor: ANCHOR,
            nullifiers: vec![[21; 32], [22; 32]],
        }
    }

    /// A store with the creation's two notes and another, the two armed as platform-wallet
    /// arms them after an unproved send.
    fn armed_store() -> InMemoryShieldedStore {
        let mut store = InMemoryShieldedStore::new();
        for n in [21, 22, 23] {
            store.save_note(id(), &note(n)).unwrap();
        }
        for n in [21u8, 22] {
            store.mark_pending(id(), &[n; 32]).unwrap();
            store
                .set_pending_spend(id(), &[n; 32], ANCHOR, ACTIVITY, None)
                .unwrap();
        }
        store
    }

    /// Armed: not decided. Freed (the pruned-anchor release): released. Spent: landed.
    #[test]
    fn the_notes_say_armed_released_or_spent() {
        let mut store = armed_store();
        assert_eq!(
            create_notes(&store, id(), &pending()).unwrap(),
            CreateNotes::Armed
        );
        for n in [21u8, 22] {
            store.clear_pending(id(), &[n; 32]).unwrap();
        }
        assert_eq!(
            create_notes(&store, id(), &pending()).unwrap(),
            CreateNotes::Released
        );
        for n in [21u8, 22] {
            store.mark_spent(id(), &[n; 32]).unwrap();
        }
        assert_eq!(
            create_notes(&store, id(), &pending()).unwrap(),
            CreateNotes::Spent
        );
    }

    /// A creation from the pool cut short by a restart. platform-wallet 5.1's
    /// own record (`PendingRedrive`, in its file store) keeps the notes reserved across it —
    /// evolite arms nothing again: the plate reads «waiting» (Armed) after the restart as before
    /// it, and once the transition is proved (its notes spent), Spent. The store keeps the
    /// record and its reservations, not the notes: those come back with the pool's rescan, and
    /// until then the read is Unknown (never «not delivered»).
    #[test]
    fn a_restart_keeps_the_reservation_in_platform_wallets_own_record() {
        use platform_wallet::wallet::shielded::FileBackedShieldedStore;
        use platform_wallet::wallet::shielded::store::PendingRedrive;
        let dir = std::env::temp_dir().join(format!("evolite-pv15-redrive-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("pool.sqlite");
        {
            let mut store = FileBackedShieldedStore::open_path(&path, 100).unwrap();
            for n in [21, 22, 23] {
                store.save_note(id(), &note(n)).unwrap();
            }
            // As platform-wallet's spend does: the reservation, its anchor, then the record.
            for n in [21u8, 22] {
                store.mark_pending(id(), &[n; 32]).unwrap();
                store
                    .set_pending_spend(id(), &[n; 32], ANCHOR, ACTIVITY, Some(100))
                    .unwrap();
            }
            store
                .arm_redrive(
                    id(),
                    PendingRedrive {
                        activity_id: ACTIVITY,
                        anchor: ANCHOR,
                        nullifiers: vec![[21; 32], [22; 32]],
                        st_bytes: vec![1],
                        attempts: 0,
                        anchor_height: Some(100),
                        identity_nonce_finalized: false,
                        identity_user_abandoned: false,
                    },
                )
                .unwrap();
            assert_eq!(
                create_notes(&store, id(), &pending()).unwrap(),
                CreateNotes::Armed
            );
        }
        // The restart: the store opened again, the notes not read back yet.
        let mut store = FileBackedShieldedStore::open_path(&path, 100).unwrap();
        assert_eq!(
            create_notes(&store, id(), &pending()).unwrap(),
            CreateNotes::Unknown,
            "before the rescan"
        );
        for n in [21, 22, 23] {
            store.save_note(id(), &note(n)).unwrap();
        }
        assert_eq!(
            create_notes(&store, id(), &pending()).unwrap(),
            CreateNotes::Armed,
            "still reserved — by platform-wallet's own record"
        );
        for n in [21u8, 22] {
            store.mark_spent(id(), &[n; 32]).unwrap();
        }
        assert_eq!(
            create_notes(&store, id(), &pending()).unwrap(),
            CreateNotes::Spent
        );
        drop(store);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Platform-wallet freed the reservation while evolite was not
    /// running (its record cleared: the anchor pruned) — the first read after the restart says
    /// Released, with no reservation ever seen held in this run; the core then proves the slot
    /// empty before «not delivered». The notes come back with the pool's rescan (the store
    /// does not keep them); before it, Unknown.
    #[test]
    fn a_release_during_downtime_reads_released_after_the_restart() {
        use platform_wallet::wallet::shielded::FileBackedShieldedStore;
        let dir =
            std::env::temp_dir().join(format!("evolite-pv15-released-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("pool.sqlite");
        {
            let mut store = FileBackedShieldedStore::open_path(&path, 100).unwrap();
            for n in [21, 22, 23] {
                store.save_note(id(), &note(n)).unwrap();
            }
            // Freed with the notes unspent, as platform-wallet frees a pruned anchor's spend.
            for n in [21u8, 22] {
                store.clear_pending(id(), &[n; 32]).unwrap();
            }
        }
        let mut store = FileBackedShieldedStore::open_path(&path, 100).unwrap();
        assert_eq!(
            create_notes(&store, id(), &pending()).unwrap(),
            CreateNotes::Unknown,
            "before the rescan"
        );
        for n in [21, 22, 23] {
            store.save_note(id(), &note(n)).unwrap();
        }
        assert_eq!(
            create_notes(&store, id(), &pending()).unwrap(),
            CreateNotes::Released
        );
        drop(store);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A note the store no longer has (a rescan from scratch): nothing to say.
    #[test]
    fn a_missing_note_is_unknown() {
        let mut store = InMemoryShieldedStore::new();
        store.save_note(id(), &note(21)).unwrap();
        assert_eq!(
            create_notes(&store, id(), &pending()).unwrap(),
            CreateNotes::Unknown
        );
    }
}

#[cfg(all(test, feature = "pool"))]
mod to_identity_tests {
    use super::imp::operations;
    use evolite_api::ActivityKind;
    use platform_wallet::wallet::shielded::{
        ShieldedActivityEntry, ShieldedActivityKind, ShieldedActivityStatus, ShieldedDirection,
    };

    fn out(kind: ShieldedActivityKind) -> ShieldedActivityEntry {
        ShieldedActivityEntry {
            id: [7; 32],
            kind,
            direction: ShieldedDirection::Out,
            amount: 2_770_720_000,
            fee: Some(229_280_000),
            counterparty: None,
            memo: None,
            block_height: Some(739_352),
            status: ShieldedActivityStatus::Confirmed,
            created_at_ms: 1_795_608_049_000,
            min_note_position: None,
            note_cmxs: Vec::new(),
            spent_nullifiers: Vec::new(),
        }
    }

    /// An identity's creation and top-up from the pool name the identity (by its id,
    /// base58), not «Sent privately»; what left the pool is the exit, the fee in it.
    #[test]
    fn into_an_identity_names_it() {
        let id = [3u8; 32];
        let base58 = dpp::prelude::Identifier::from(id)
            .to_string(dpp::platform_value::string_encoding::Encoding::Base58);
        let created = operations(vec![out(ShieldedActivityKind::IdentityCreate {
            identity_id: id,
        })]);
        assert_eq!(
            created[0].kind,
            ActivityKind::PoolToIdentity {
                identity: base58.clone(),
                creates: true
            }
        );
        assert_eq!(created[0].amount, -3_000_000);
        let topped = operations(vec![out(ShieldedActivityKind::IdentityTopUp {
            identity_id: id,
        })]);
        assert_eq!(
            topped[0].kind,
            ActivityKind::PoolToIdentity {
                identity: base58,
                creates: false
            }
        );
        assert_eq!(
            topped[0].layers,
            evolite_api::layer::POOL | evolite_api::layer::IDENTITY
        );
    }
}

#[cfg(all(test, feature = "pool"))]
mod offline_pool_tests {
    #![allow(clippy::expect_used, clippy::unwrap_used, reason = "tests")]
    use super::imp::operations;
    use super::*;
    use dpp::address_funds::{OrchardAddress, PlatformAddress};
    use dpp::prelude::Identifier;
    use evolite_api::{ActivityKind, Chain as Layer, Flow, Proof};
    use key_wallet::dashcore::{OutPoint, ScriptBuf, Txid};
    use platform_wallet::PlatformWalletError;
    use platform_wallet::wallet::shielded::{
        ShieldedActivityEntry, ShieldedActivityKind, ShieldedActivityStatus, ShieldedDirection,
        ShieldedNote, ShieldedStore, SubwalletId,
    };
    use platform_wallet_storage::sqlite::SqlitePersister;
    use std::path::{Path, PathBuf};
    use std::sync::Arc;
    use std::time::Duration;

    const PHRASE: &str = "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about";
    const OTHER_PHRASE: &str =
        "legal winner thank year wave sausage worth useful legal winner thank yellow";

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "evolite-pool-offline-{name}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn paths_under(dir: &Path) -> crate::chain::ChainPaths {
        crate::chain::ChainPaths {
            spv: dir.join("spv").join("testnet"),
            store: dir
                .join("wallets")
                .join("testnet")
                .join("platform-wallet.db"),
            core_node: dir.join("core-node.txt"),
            held_since: dir.join("held-since.json"),
        }
    }

    fn notes_for(n: u8) -> ShieldedNote {
        ShieldedNote {
            position: u64::from(n),
            cmx: [n; 32],
            nullifier: [n; 32],
            block_height: 10,
            is_spent: false,
            value: 1_000_000,
            note_data: Vec::new(),
        }
    }

    fn activity(
        id: [u8; 32],
        kind: ShieldedActivityKind,
        status: ShieldedActivityStatus,
        created_at_ms: u64,
    ) -> ShieldedActivityEntry {
        ShieldedActivityEntry {
            id,
            kind,
            direction: ShieldedDirection::In,
            amount: 1_500_000,
            fee: None,
            counterparty: None,
            memo: None,
            block_height: Some(5),
            status,
            created_at_ms,
            min_note_position: None,
            note_cmxs: vec![[1; 32]],
            spent_nullifiers: vec![[7; 32]],
        }
    }

    fn row(
        kind: ShieldedActivityKind,
        direction: ShieldedDirection,
        status: ShieldedActivityStatus,
        amount: u64,
        fee: Option<u64>,
    ) -> ShieldedActivityEntry {
        ShieldedActivityEntry {
            id: [3; 32],
            kind,
            direction,
            amount,
            fee,
            counterparty: None,
            memo: None,
            block_height: Some(42),
            status,
            created_at_ms: 1_700_000_000_123,
            min_note_position: None,
            note_cmxs: Vec::new(),
            spent_nullifiers: Vec::new(),
        }
    }

    fn orchard_address() -> String {
        (0u8..=255)
            .find_map(|seed| {
                let raw = std::array::from_fn(|i| seed.wrapping_add(i as u8).wrapping_mul(31));
                OrchardAddress::from_raw_bytes(&raw).ok()
            })
            .expect("an Orchard address")
            .to_bech32m_string(crate::network::dash())
    }

    fn refused<T>(result: Result<T, PoolError>, needle: Option<&str>) {
        match result {
            Err(PoolError::Failed(text)) => {
                if let Some(needle) = needle {
                    assert!(text.contains(needle), "{text}");
                } else {
                    assert!(!text.is_empty(), "a refusal says why");
                }
            }
            Err(PoolError::Unconfirmed) => panic!("unexpected unconfirmed"),
            Ok(_) => panic!("unexpected success"),
        }
    }

    async fn open_chain(name: &str) -> (Chain, Arc<PlatformWallet>, PathBuf) {
        let dir = temp_dir(name);
        let paths = paths_under(&dir);
        let chain = Chain::default();
        chain.open_store_only(&paths).await.expect("store opens");
        let seed = crate::seed_from(PHRASE, "").unwrap();
        let (_, wallet) = chain.open_wallet(&seed, 0).await.expect("wallet opens");
        (chain, wallet, dir)
    }

    async fn bound_pool(
        name: &str,
    ) -> (
        Chain,
        Arc<PlatformWallet>,
        key_wallet::Wallet,
        zeroize::Zeroizing<[u8; 64]>,
        PathBuf,
    ) {
        let dir = temp_dir(name);
        let paths = paths_under(&dir);
        let chain = Chain::default();
        chain.open_store_only(&paths).await.expect("store opens");
        let seed = crate::seed_from(PHRASE, "").unwrap();
        let raw: &[u8; 64] = &seed;
        let (_id, wallet) = chain.open_wallet(raw, 0).await.expect("wallet opens");
        let manager = chain.manager().await.expect("manager");
        let db = dir.join("shielded-pool.db");
        manager
            .configure_shielded(&db)
            .await
            .expect("shielded store");
        let coordinator = manager.shielded_coordinator().await.expect("coordinator");
        wallet
            .bind_shielded(raw, &[0], &coordinator)
            .await
            .expect("shielded bind");
        drop(coordinator);
        drop(manager);
        let keys = crate::keys_of(PHRASE).unwrap();
        (chain, wallet, keys, seed, dir)
    }

    async fn started_sync(
        chain: &Chain,
    ) -> (
        Arc<platform_wallet::PlatformWalletManager<crate::store::Store<SqlitePersister>>>,
        Arc<platform_wallet::manager::shielded_sync::ShieldedSyncManager>,
    ) {
        let manager = chain.manager().await.expect("manager");
        let sync = manager.shielded_sync_arc();
        sync.set_interval(Duration::from_secs(3600));
        Arc::clone(&sync).start();
        let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
        while sync.last_sync_unix_seconds().is_none() {
            assert!(
                tokio::time::Instant::now() < deadline,
                "the empty sync loop reports a completed pass"
            );
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        (manager, sync)
    }

    #[test]
    fn a_pool_error_names_the_sdk_failure_or_unconfirmed() {
        let unconfirmed = PoolError::of(PlatformWalletError::ShieldedSpendUnconfirmed {
            operation: "shield",
            reason: "timeout".into(),
        });
        assert!(matches!(unconfirmed, PoolError::Unconfirmed));
        let built = PoolError::of(PlatformWalletError::ShieldedBuildError("bad build".into()));
        assert!(
            matches!(&built, PoolError::Failed(text) if text.contains("bad build")),
            "{built:?}"
        );
        let from_str = PoolError::from("text");
        assert!(
            matches!(&from_str, PoolError::Failed(text) if text == "text"),
            "{from_str:?}"
        );
        let from_owned = PoolError::from("owned".to_owned());
        assert!(
            matches!(&from_owned, PoolError::Failed(text) if text == "owned"),
            "{from_owned:?}"
        );
    }

    #[test]
    fn pool_operations_keep_received_and_shield_proof_states() {
        let id = u64::from_le_bytes([3; 8]);
        let key = format!("pool:{id:016x}");
        let received = operations(vec![row(
            ShieldedActivityKind::Received,
            ShieldedDirection::In,
            ShieldedActivityStatus::Confirmed,
            2_500_000,
            Some(100_000),
        )])
        .remove(0);
        assert_eq!(received.id, id);
        assert_eq!(received.key, key);
        assert_eq!(received.kind, ActivityKind::PoolReceived);
        assert_eq!(received.amount, 2_500);
        assert_eq!(received.fee, Some(100));
        assert_eq!(received.at, 1_700_000_000);
        assert_eq!(received.block, Some(42));
        assert_eq!(received.chain, Layer::Platform);
        assert_eq!(received.proof, Proof::Proved);
        assert_eq!(
            (received.layers, received.flow),
            (evolite_api::layer::POOL, Flow::In)
        );

        let pending = operations(vec![row(
            ShieldedActivityKind::Received,
            ShieldedDirection::In,
            ShieldedActivityStatus::Pending,
            1_000,
            None,
        )]);
        assert_eq!(pending[0].proof, Proof::Sending);
        assert!(
            operations(vec![row(
                ShieldedActivityKind::Received,
                ShieldedDirection::In,
                ShieldedActivityStatus::Failed,
                1_000,
                None,
            )])
            .is_empty()
        );
        assert!(
            operations(vec![row(
                ShieldedActivityKind::Received,
                ShieldedDirection::In,
                ShieldedActivityStatus::Unknown,
                1_000,
                None,
            )])
            .is_empty()
        );

        for (kind, layer) in [
            (
                ShieldedActivityKind::Shield,
                evolite_api::layer::PLATFORM_ADDRESS,
            ),
            (
                ShieldedActivityKind::ShieldFromAssetLock,
                evolite_api::layer::CORE,
            ),
            (
                ShieldedActivityKind::ShieldFromIdentity {
                    identity_id: [4; 32],
                },
                evolite_api::layer::IDENTITY,
            ),
        ] {
            let shield = operations(vec![row(
                kind,
                ShieldedDirection::In,
                ShieldedActivityStatus::Confirmed,
                1_000_000,
                None,
            )])
            .remove(0);
            assert_eq!(shield.kind, ActivityKind::Shielded { from: None });
            assert_eq!(shield.amount, 1_000);
            assert_eq!(shield.layers, evolite_api::layer::POOL | layer);
            assert_eq!(shield.flow, Flow::Between);
        }
    }

    #[test]
    fn pool_operations_keep_sent_self_transfer_top_up_and_withdrawal() {
        let sent = operations(vec![row(
            ShieldedActivityKind::Sent,
            ShieldedDirection::Out,
            ShieldedActivityStatus::Confirmed,
            2_000_000,
            Some(250_000),
        )])
        .remove(0);
        assert_eq!(sent.kind, ActivityKind::PoolSent);
        assert_eq!(sent.amount, -2_250);
        assert_eq!(
            (sent.layers, sent.flow),
            (evolite_api::layer::POOL, Flow::Out)
        );

        let own = operations(vec![row(
            ShieldedActivityKind::ShieldedSpend,
            ShieldedDirection::SelfTransfer,
            ShieldedActivityStatus::Confirmed,
            2_000_000,
            Some(250_000),
        )])
        .remove(0);
        assert_eq!(own.kind, ActivityKind::SelfTransfer { moved: 0 });
        assert_eq!(own.amount, -250);
        assert_eq!(own.flow, Flow::Between);
        let bare = operations(vec![row(
            ShieldedActivityKind::ShieldedSpend,
            ShieldedDirection::SelfTransfer,
            ShieldedActivityStatus::Confirmed,
            2_000_000,
            None,
        )])
        .remove(0);
        assert_eq!(bare.amount, 0);

        let identity = [9u8; 32];
        let top_up = operations(vec![row(
            ShieldedActivityKind::IdentityTopUp {
                identity_id: identity,
            },
            ShieldedDirection::Out,
            ShieldedActivityStatus::Confirmed,
            3_000_000,
            Some(200_000),
        )])
        .remove(0);
        assert_eq!(
            top_up.kind,
            ActivityKind::PoolToIdentity {
                identity: Identifier::from(identity)
                    .to_string(dpp::platform_value::string_encoding::Encoding::Base58),
                creates: false,
            }
        );
        assert_eq!(top_up.amount, -3_200);
        assert_eq!(
            top_up.layers,
            evolite_api::layer::POOL | evolite_api::layer::IDENTITY
        );

        let hash = [7u8; 20];
        let mut script = vec![0x76, 0xa9, 0x14];
        script.extend_from_slice(&hash);
        script.extend_from_slice(&[0x88, 0xac]);
        let expected = key_wallet::dashcore::Address::from_script(
            &ScriptBuf::from_bytes(script.clone()),
            crate::network::dash(),
        )
        .expect("a P2PKH address")
        .to_string();
        let mut withdrawal = row(
            ShieldedActivityKind::Withdrawal,
            ShieldedDirection::Out,
            ShieldedActivityStatus::Confirmed,
            1_000_000,
            None,
        );
        withdrawal.counterparty = Some(script);
        let paid = operations(vec![withdrawal]).remove(0);
        assert_eq!(paid.kind, ActivityKind::PoolSent);
        assert_eq!(paid.address.as_deref(), Some(expected.as_str()));
        assert_eq!(paid.flow, Flow::Out);
        let mut bad_withdrawal = row(
            ShieldedActivityKind::Withdrawal,
            ShieldedDirection::Out,
            ShieldedActivityStatus::Confirmed,
            1_000_000,
            None,
        );
        bad_withdrawal.counterparty = Some(vec![0x6a]);
        assert_eq!(operations(vec![bad_withdrawal]).remove(0).address, None);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn reads_need_a_started_manager_and_an_unbound_wallet_has_no_view() {
        let (chain, wallet, dir) = open_chain("no-view").await;
        assert!(chain.pool_view(&wallet).await.is_none());
        chain.read_pool_now().await;
        Chain::default().read_pool_now().await;
        let manager = chain.manager().await.expect("manager");
        manager
            .configure_shielded(dir.join("shielded-pool.db"))
            .await
            .expect("shielded store");
        assert!(
            chain.pool_view(&wallet).await.is_none(),
            "an unbound wallet has no default address"
        );
        drop(manager);
        chain.let_store_go().await;
        let _ = std::fs::remove_dir_all(dir);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn connect_pool_refuses_an_unstarted_chain_and_a_repointed_store() {
        let dir = temp_dir("connect-refusals");
        let paths = paths_under(&dir);
        let chain = Chain::default();
        chain.open_store_only(&paths).await.expect("store opens");
        let seed = crate::seed_from(PHRASE, "").unwrap();
        let raw: &[u8; 64] = &seed;
        let (_, wallet) = chain.open_wallet(raw, 0).await.expect("wallet opens");
        let db = dir.join("shielded-pool.db");
        assert_eq!(
            Chain::default()
                .connect_pool(&wallet, raw, &db)
                .await
                .expect_err("not started"),
            "the chain is not started"
        );
        let manager = chain.manager().await.expect("manager");
        manager.configure_shielded(&db).await.expect("first store");
        let other = dir.join("other-pool.db");
        let Err(err) = chain.connect_pool(&wallet, raw, &other).await else {
            panic!("a second path is refused");
        };
        assert!(err.contains("refusing to repoint at"), "{err}");
        drop(wallet);
        drop(manager);
        chain.let_store_go().await;
        let _ = std::fs::remove_dir_all(dir);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn connect_pool_binds_by_seed_then_by_persisted_keys_and_reads_the_view() {
        let dir = temp_dir("connect-success");
        let paths = paths_under(&dir);
        let db = dir.join("shielded-pool.db");
        let seed = crate::seed_from(PHRASE, "").unwrap();
        let raw: &[u8; 64] = &seed;
        let chain = Chain::default();
        chain.open_store_only(&paths).await.expect("store opens");
        let (wallet_id, wallet) = chain.open_wallet(raw, 0).await.expect("wallet opens");
        let (manager, sync) = started_sync(&chain).await;
        chain
            .connect_pool(&wallet, raw, &db)
            .await
            .expect("first connection");
        chain
            .connect_pool(&wallet, raw, &db)
            .await
            .expect("idempotent second connection");
        assert!(wallet.shielded_default_address(0).await.is_some());
        let view = chain.pool_view(&wallet).await.expect("a connected view");
        assert!(view.keyed, "the tag key is kept with the seed");
        assert!(view.tags.is_empty());
        assert!(!view.complete, "no successful pass is stamped");
        assert_eq!(view.credits, 0);
        assert!(view.checked_at.is_none());

        let tag = evolite_local::pool_history::tag_key(raw);
        assert_eq!(*tag, *evolite_local::pool_history::tag_key(raw));
        sync.stop();
        drop(sync);
        drop(wallet);
        drop(manager);
        chain.let_store_go().await;

        let again = Chain::default();
        again.open_store_only(&paths).await.expect("store reopens");
        let (same_id, reopened) = again.open_wallet(raw, 0).await.expect("wallet reopens");
        assert_eq!(same_id, wallet_id);
        let (manager2, sync2) = started_sync(&again).await;
        again
            .connect_pool(&reopened, raw, &db)
            .await
            .expect("rebind from persisted viewing keys");
        again
            .connect_pool(&reopened, raw, &db)
            .await
            .expect("idempotent after persisted rebind");
        assert!(
            reopened.shielded_default_address(0).await.is_some(),
            "bound without the seed"
        );
        sync2.stop();
        drop(sync2);
        drop(reopened);
        drop(manager2);
        again.let_store_go().await;
        let _ = std::fs::remove_dir_all(dir);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_pool_view_reads_the_seeded_notes_activity_tags_and_failure() {
        let dir = temp_dir("view-seeded");
        let paths = paths_under(&dir);
        let db = dir.join("shielded-pool.db");
        let seed = crate::seed_from(PHRASE, "").unwrap();
        let raw: &[u8; 64] = &seed;
        let chain = Chain::default();
        chain.open_store_only(&paths).await.expect("store opens");
        let (wallet_id, wallet) = chain.open_wallet(raw, 0).await.expect("wallet opens");
        let (manager, sync) = started_sync(&chain).await;
        chain
            .connect_pool(&wallet, raw, &db)
            .await
            .expect("connection");
        let coordinator = manager.shielded_coordinator().await.expect("coordinator");
        let entry_id = [0xABu8; 32];
        let entry = activity(
            entry_id,
            ShieldedActivityKind::Received,
            ShieldedActivityStatus::Confirmed,
            1_500_000,
        );
        {
            let store = coordinator.store();
            let mut store = store.write().await;
            let sub = SubwalletId::new(wallet_id, 0);
            let mut first = notes_for(21);
            first.value = 1_000_000;
            store.save_note(sub, &first).unwrap();
            let mut second = notes_for(22);
            second.value = 2_000_000;
            store.save_note(sub, &second).unwrap();
            store.save_note(sub, &notes_for(23)).unwrap();
            assert!(store.mark_spent(sub, &[23; 32]).unwrap());
            store.save_activity(sub, &entry).unwrap();
        }
        coordinator.mark_hydrated(wallet_id, true).await;
        chain.set_status(|s| {
            s.pool_passed.insert(wallet_id, 1_700_000_000);
            s.pool_failed.insert(wallet_id, (3, "timeout"));
        });
        let view = chain.pool_view(&wallet).await.expect("a view");
        assert_eq!(view.credits, 3_000_000);
        assert_eq!(view.notes, 2);
        assert_eq!(view.checked_at, Some(1_700_000_000));
        assert_eq!(view.failing, Some("timeout"));
        assert_eq!(view.spent, vec![[23; 32]]);
        let op_id = u64::from_le_bytes([
            entry_id[0],
            entry_id[1],
            entry_id[2],
            entry_id[3],
            entry_id[4],
            entry_id[5],
            entry_id[6],
            entry_id[7],
        ]);
        assert_eq!(view.spent_by_operation.get(&op_id), Some(&vec![[7; 32]]));
        assert!(view.keyed);
        assert!(view.complete);
        let tag_key = *evolite_local::pool_history::tag_key(raw);
        assert_eq!(
            view.tags.get(&op_id),
            Some(&vec![evolite_local::pool_history::tag(&tag_key, &[1; 32])])
        );
        assert!(view.operations.iter().any(|a| a.id == op_id));
        assert!(view.address.starts_with(crate::network::platform_hrp()));

        let store = coordinator.store();
        let mut store = store.write().await;
        let sub = SubwalletId::new(wallet_id, 0);
        store.mark_spent(sub, &[21; 32]).unwrap();
        drop(store);
        let fewer = chain.pool_view(&wallet).await.expect("a view");
        assert_eq!(fewer.credits, 2_000_000);
        assert_eq!(fewer.notes, 1);

        chain.forget_pool_tags();
        let plain = chain.pool_view(&wallet).await.expect("a view");
        assert!(!plain.keyed);
        assert!(plain.tags.is_empty());
        assert!(!plain.complete);

        drop(coordinator);
        sync.stop();
        drop(sync);
        drop(wallet);
        drop(manager);
        chain.let_store_go().await;
        let _ = std::fs::remove_dir_all(dir);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn pending_creations_name_the_newest_row_and_its_reserved_notes() {
        let (chain, wallet, dir) = open_chain("pending-create").await;
        assert!(chain.pending_identity_create(&wallet).await.is_none());
        let pending = PendingCreate {
            identity_id: [0x55; 32],
            activity: [0x31; 32],
            anchor: [0xAA; 32],
            nullifiers: vec![[0x61; 32], [0x62; 32]],
        };
        assert!(
            chain
                .pending_create_notes(&wallet, &pending)
                .await
                .is_none()
        );
        let manager = chain.manager().await.expect("manager");
        manager
            .configure_shielded(dir.join("shielded-pool.db"))
            .await
            .expect("shielded store");
        let coordinator = manager.shielded_coordinator().await.expect("coordinator");
        let sub = SubwalletId::new(wallet.wallet_id(), 0);
        {
            let store = coordinator.store();
            let mut store = store.write().await;
            store.save_note(sub, &notes_for(0x61)).unwrap();
            store.save_note(sub, &notes_for(0x62)).unwrap();
            store
                .save_activity(
                    sub,
                    &activity(
                        [0x30; 32],
                        ShieldedActivityKind::IdentityCreate {
                            identity_id: [0x54; 32],
                        },
                        ShieldedActivityStatus::Pending,
                        1_000,
                    ),
                )
                .unwrap();
        }
        assert!(
            chain.pending_identity_create(&wallet).await.is_none(),
            "a pending row with no anchored reservation is not armed"
        );
        {
            let store = coordinator.store();
            let mut store = store.write().await;
            store
                .save_activity(
                    sub,
                    &activity(
                        [0x31; 32],
                        ShieldedActivityKind::IdentityCreate {
                            identity_id: [0x55; 32],
                        },
                        ShieldedActivityStatus::Pending,
                        2_000,
                    ),
                )
                .unwrap();
            store
                .save_activity(
                    sub,
                    &activity(
                        [0x32; 32],
                        ShieldedActivityKind::Received,
                        ShieldedActivityStatus::Pending,
                        3_000,
                    ),
                )
                .unwrap();
            store
                .save_activity(
                    sub,
                    &activity(
                        [0x33; 32],
                        ShieldedActivityKind::IdentityCreate {
                            identity_id: [0x56; 32],
                        },
                        ShieldedActivityStatus::Confirmed,
                        4_000,
                    ),
                )
                .unwrap();
            for n in [0x61u8, 0x62] {
                assert!(store.mark_pending(sub, &[n; 32]).unwrap());
                store
                    .set_pending_spend(sub, &[n; 32], [0xAA; 32], [0x31; 32], Some(100))
                    .unwrap();
            }
            assert!(store.mark_pending(sub, &[0x63; 32]).unwrap());
            store
                .set_pending_spend(sub, &[0x63; 32], [0xAA; 32], [0x30; 32], Some(100))
                .unwrap();
        }
        let found = chain
            .pending_identity_create(&wallet)
            .await
            .expect("a pending creation");
        assert_eq!(found.identity_id, [0x55; 32]);
        assert_eq!(found.activity, [0x31; 32]);
        assert_eq!(found.anchor, [0xAA; 32]);
        assert_eq!(found.nullifiers.len(), 2);
        assert!(found.nullifiers.contains(&[0x61; 32]));
        assert!(found.nullifiers.contains(&[0x62; 32]));
        assert_eq!(
            chain.pending_create_notes(&wallet, &found).await,
            Some(CreateNotes::Armed)
        );
        {
            let store = coordinator.store();
            let mut store = store.write().await;
            for n in [0x61u8, 0x62] {
                store.mark_spent(sub, &[n; 32]).unwrap();
            }
        }
        assert_eq!(
            chain.pending_create_notes(&wallet, &found).await,
            Some(CreateNotes::Spent)
        );
        drop(coordinator);
        drop(wallet);
        drop(manager);
        chain.let_store_go().await;
        let _ = std::fs::remove_dir_all(dir);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn every_pool_move_refuses_an_unconnected_or_unstarted_chain() {
        let (chain, wallet, dir) = open_chain("moves-unconnected").await;
        assert!(chain.unfinished_pool_shield(&wallet).await.is_none());
        assert!(chain.pool_locks(&wallet).await.is_empty());
        assert!(
            Chain::default()
                .unfinished_pool_shield(&wallet)
                .await
                .is_none()
        );
        assert!(Chain::default().pool_locks(&wallet).await.is_empty());
        let seed = crate::seed_from(PHRASE, "").unwrap();
        let raw: &[u8; 64] = &seed;
        let keys = crate::keys_of(PHRASE).unwrap();
        let id = Identifier::from([5u8; 32]);
        let platform = PlatformAddress::P2pkh([7; 20]).to_bech32m_string(crate::network::dash());
        let orchard = orchard_address();
        let refusal = PlatformAddress::P2pkh([8; 20]);
        let outpoint = OutPoint::new(Txid::from_byte_array([9; 32]), 0);
        let not_connected = Some("The private pool is not connected yet");
        refused(
            chain.shield_from_identity(&wallet, &keys, &id, 1_000).await,
            not_connected,
        );
        refused(
            chain
                .shield_from_platform_address(&wallet, &keys, 1_000)
                .await,
            not_connected,
        );
        refused(chain.shield_refund(&wallet, &keys).await, not_connected);
        refused(
            chain.unshield(&wallet, raw, &platform, 1_000).await,
            not_connected,
        );
        refused(
            chain.pool_transfer(&wallet, raw, &orchard, 1_000).await,
            not_connected,
        );
        refused(
            chain
                .pool_withdraw(&wallet, raw, "yMrDQWqicXKL8xdJg23oYVVqKNtm5AwvXQ", 1_000)
                .await,
            not_connected,
        );
        refused(
            chain.shield_from_core(&wallet, &keys, 1_000).await,
            not_connected,
        );
        refused(
            chain.shield_from_lock(&wallet, &keys, outpoint).await,
            not_connected,
        );
        refused(
            chain.top_up_from_pool(&wallet, raw, &id, 1_000).await,
            not_connected,
        );
        refused(
            chain
                .create_identity_from_pool(&wallet, raw, &keys, 0, 1_000_000, refusal)
                .await,
            not_connected,
        );

        let unstarted = Chain::default();
        refused(
            unstarted.unshield(&wallet, raw, &platform, 1_000).await,
            Some("the chain is not started"),
        );
        let manager = chain.manager().await.expect("manager");
        let db = dir.join("shielded-pool.db");
        manager.configure_shielded(&db).await.expect("coordinator");
        refused(
            chain.shield_from_core(&wallet, &keys, 1_000).await,
            not_connected,
        );
        refused(
            chain.shield_from_lock(&wallet, &keys, outpoint).await,
            not_connected,
        );
        drop(manager);
        drop(wallet);
        chain.let_store_go().await;
        let _ = std::fs::remove_dir_all(dir);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn bound_moves_refuse_early_before_building_a_proof() {
        let (chain, wallet, keys, seed, dir) = bound_pool("moves-bound").await;
        let raw: &[u8; 64] = &seed;
        let other = crate::seed_from(OTHER_PHRASE, "").unwrap();
        let wrong: &[u8; 64] = &other;
        let id = Identifier::from([5u8; 32]);
        let orchard = orchard_address();
        let refusal = PlatformAddress::P2pkh([8; 20]);
        let outpoint = OutPoint::new(Txid::from_byte_array([9; 32]), 0);

        refused(
            chain.shield_from_identity(&wallet, &keys, &id, 1_000).await,
            Some("The wallet has no identity"),
        );
        refused(
            chain.shield_from_platform_address(&wallet, &keys, 0).await,
            None,
        );
        refused(chain.shield_refund(&wallet, &keys).await, None);
        refused(
            chain
                .unshield(&wallet, raw, "not-a-platform-address", 1_000)
                .await,
            None,
        );
        refused(
            chain
                .pool_transfer(&wallet, raw, "not-an-orchard-address", 1_000)
                .await,
            None,
        );
        refused(
            chain.pool_transfer(&wallet, wrong, &orchard, 1_000).await,
            None,
        );
        refused(
            chain
                .pool_withdraw(&wallet, raw, "not-an-address", 1_000)
                .await,
            None,
        );
        refused(chain.top_up_from_pool(&wallet, raw, &id, 0).await, None);
        refused(
            chain.top_up_from_pool(&wallet, wrong, &id, 1_000).await,
            None,
        );
        refused(
            chain
                .create_identity_from_pool(&wallet, wrong, &keys, 0, 1_000_000, refusal)
                .await,
            None,
        );
        refused(chain.shield_from_core(&wallet, &keys, 1).await, None);
        refused(chain.shield_from_lock(&wallet, &keys, outpoint).await, None);
        drop(wallet);
        chain.let_store_go().await;
        let _ = std::fs::remove_dir_all(dir);
    }
}

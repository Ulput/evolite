//! platform-wallet's SQLite store with what it does not keep:
//!
//! 1. **DashPay's backfill record.** platform-wallet rewinds the filters to where contacts were
//!    first paid unless a stored record says those blocks were already scanned with the
//!    contacts' addresses watched. The SQLite backend keeps no such record, so the filters went
//!    back ~18 000 blocks at every start of the chain — and old payments came back on screen
//!    before the blocks that spent them. [`Store`] keeps the record in `backfill.json` beside the
//!    store and answers [`stores_dashpay_backfill`](PlatformWalletPersistence) `true`.
//! 2. **Spent coins.** SQLite loads the unspent outputs without the spending transactions.
//!    Restore final claims and replay pending payments locally before a rescan can credit
//!    their inputs again. The latter must remain reversible by a sweep or abandonment.
//! 3. **Private DashPay scan state.** With the pool enabled, the private scan cursor, payment
//!    marker and contact addresses go to a separate file after SQLite accepts the same round.
//!
//! **What a record may never do is skip a contact's payment.** A record vouches that blocks
//! from each contact's `covered_from` up to the store's cursor were tested with that contact
//! watched; one that vouches for blocks never scanned hides the payments in them. So:
//! - it is written only after the SQLite round it came with is committed (a crash between the
//!   two leaves the older record: a contact it lacks is backfilled again);
//! - the SQLite backend keeps its cursor as a monotonic max and ignores the rewind the record
//!   comes with: a backfill cut short would not show in the cursor. The record is therefore
//!   marked complete only once the scan, watched here round by round, has climbed back to the
//!   height it was rewound from; an unfinished one is not taken back;
//! - at the load it is taken back only when it is this wallet's (its key and its check), whole,
//!   complete, and the store's cursor is at or above the one it was written with (an older
//!   store under a newer record — a copy, a backup — is not vouched for). Anything else is no
//!   record, i.e. the rewind as before: slow, never lossy. The journal says which.
//!
//! Claims only stop a credit: a coin wrongly claimed can make the balance lower, never higher.
//! Only coins whose spender the store holds in a final block are claimed: one with a ChainLock,
//! or at or below the last ChainLock applied (a record seen in a catch-up stays `InBlock` for
//! good). A send seen in the mempool alone may never be mined, and a block above the
//! last ChainLock may be reorganized out: either way its coin must come back, not stay hidden
//! until a resync.
//!
//! **A spent coin the store has as unspent.** When a pass brings a funding transaction the
//! wallet has no record of in memory (records are not loaded), the store is told of its outputs
//! as new, and its upsert writes them unspent whatever they were; the wallet in memory knows
//! better until the next start, and the coin is back then. So a coin a final block
//! spent is taken out at every load, however its row reads. Such a write no longer happens when
//! the wallet says it did not credit the coin ([`CoreChangeSet::utxo_credit_verdicts`]):
//! the check at load also protects rows written before that.

#[cfg(feature = "pool")]
mod private_contacts;
pub mod store_refusal;

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use dpp::prelude::Identifier;
use key_wallet::dashcore::{Network, OutPoint, Txid};
use key_wallet::managed_account::transaction_record::TransactionRecord;
use key_wallet::wallet::managed_wallet_info::wallet_info_interface::WalletInfoInterface;
use key_wallet_manager::WalletId;
use platform_wallet::changeset::{
    ClientStartState, CoreChangeSet, DashPayBackfillRecord, DpnsNameStateEntry, ListedCoreTxid,
    PersistenceCapabilities, PersistenceError, PlatformWalletChangeSet, PlatformWalletPersistence,
};
use platform_wallet::masternode::TrackedMasternode;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

/// The live test's measure before the workarounds (`EVOLITE_B77_PLAIN`): the store as SQLite alone.
#[cfg(any(test, feature = "test-support"))]
fn plain() -> bool {
    std::env::var_os("EVOLITE_B77_PLAIN").is_some()
}

#[cfg(not(any(test, feature = "test-support")))]
fn plain() -> bool {
    false
}

/// The backfill record's file, beside the store.
pub fn backfill_file(store: &Path) -> PathBuf {
    store.with_file_name("backfill.json")
}

/// Private DashPay scan state, beside the wallet database.
pub fn private_contacts_file(store: &Path) -> PathBuf {
    store.with_file_name("private-contacts.json")
}

/// What the load did with a wallet's saved backfill record (the journal's `outcome`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Verdict {
    /// Taken back: no rewind for the contacts it covers.
    Kept,
    /// None saved for this wallet.
    None,
    /// The file does not read (JSON, hex or the record's own layout).
    Damaged,
    /// Its check does not match what it says: edited, or another wallet's moved over.
    Tampered,
    /// Written with a higher cursor than the store has: an older store under a newer record.
    Ahead,
    /// The rewind it came with was not scanned back up before the app stopped.
    Unfinished,
}

impl Verdict {
    pub fn name(self) -> &'static str {
        match self {
            Verdict::Kept => "kept",
            Verdict::None => "none",
            Verdict::Damaged => "rejected_damaged",
            Verdict::Tampered => "rejected_tampered",
            Verdict::Ahead => "rejected_ahead",
            Verdict::Unfinished => "rejected_unfinished",
        }
    }
}

/// One wallet's record as saved.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct Entry {
    /// The store's cursor (its `synced_height`, a monotonic max) when this was written.
    cursor: u32,
    floor: u32,
    rewound_from: u32,
    /// [`DashPayBackfillRecord::covered_bytes`], hex.
    covered: String,
    /// The rewind it came with has been scanned back up to where it started.
    complete: bool,
    /// SHA-256 of the wallet's id and every field above, hex.
    check: String,
}

impl Entry {
    fn new(id: &WalletId, cursor: u32, record: &DashPayBackfillRecord, complete: bool) -> Self {
        let mut entry = Entry {
            cursor,
            floor: record.floor,
            rewound_from: record.rewound_from,
            covered: hex(&record.covered_bytes()),
            complete,
            check: String::new(),
        };
        entry.check = entry.digest(id);
        entry
    }

    fn digest(&self, id: &WalletId) -> String {
        let mut h = Sha256::new();
        h.update(b"evolite backfill v1");
        h.update(id);
        h.update(self.cursor.to_le_bytes());
        h.update(self.floor.to_le_bytes());
        h.update(self.rewound_from.to_le_bytes());
        h.update([u8::from(self.complete)]);
        h.update(self.covered.as_bytes());
        hex(&h.finalize())
    }

    fn record(&self) -> Option<DashPayBackfillRecord> {
        DashPayBackfillRecord::from_parts(self.floor, self.rewound_from, &unhex(&self.covered)?)
    }

    fn with_cursor(&self, id: &WalletId, cursor: u32, complete: bool) -> Self {
        let mut entry = self.clone();
        entry.cursor = cursor;
        entry.complete = complete;
        entry.check = entry.digest(id);
        entry
    }
}

#[derive(Default, Serialize, Deserialize)]
struct Saved {
    /// By wallet id, hex.
    wallets: BTreeMap<String, Entry>,
}

/// A rewind being scanned back up: the scan is at `at`, and done at `to`.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Climb {
    at: u32,
    to: u32,
}

#[derive(Default)]
struct Tracked {
    /// The store's cursor as it has it: the max of every one committed.
    cursor: Option<u32>,
    climb: Option<Climb>,
    entry: Option<Entry>,
}

/// platform-wallet's persister: the SQLite one (`P`) for everything, plus the backfill record and
/// the spent-coin claims (see the module).
pub struct Store<P> {
    /// `None` once [`Self::close`]d: the file is let go even while a handle on this store is
    /// still held (5.1: parts of platform-wallet outlive its manager), and the next open of it
    /// in this process is not refused.
    inner: std::sync::RwLock<Option<P>>,
    db: PathBuf,
    file: PathBuf,
    wallets: Mutex<BTreeMap<WalletId, Tracked>>,
    /// One write at a time from reading a transaction's stored row to writing the merge:
    /// platform-wallet's sync and the contacts' rescan both write, and a slice read between
    /// another's read and write would be lost again.
    writing: Mutex<()>,
}

impl<P> Store<P> {
    /// `inner` is the store at `db`; the record goes beside it.
    pub fn new(inner: P, db: PathBuf) -> Self {
        Self {
            file: backfill_file(&db),
            inner: std::sync::RwLock::new(Some(inner)),
            db,
            wallets: Mutex::new(BTreeMap::new()),
            writing: Mutex::new(()),
        }
    }

    /// Closes the store's file (one persister per file in a process): what platform-wallet still
    /// holds of this store after a stop writes nothing more — refused, never put on a second
    /// handle of the same file. Returned so it is dropped outside the lock.
    pub fn close(&self) -> Option<P> {
        self.inner.write().unwrap_or_else(|e| e.into_inner()).take()
    }

    /// The store's file is still open here.
    pub fn is_open(&self) -> bool {
        self.inner
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .is_some()
    }

    /// `f` on the open store; refused once it is closed.
    fn with<R>(
        &self,
        f: impl FnOnce(&P) -> Result<R, PersistenceError>,
    ) -> Result<R, PersistenceError> {
        match self
            .inner
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
        {
            Some(inner) => f(inner),
            None => Err(PersistenceError::backend(format!(
                "the store {} is closed",
                self.db.display()
            ))),
        }
    }

    /// What the open store says of itself; a closed one claims nothing.
    fn says(&self, f: impl FnOnce(&P) -> bool) -> bool {
        self.inner
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
            .is_some_and(f)
    }

    /// The store's file (what is read straight from it, read only).
    pub fn db_path(&self) -> &std::path::Path {
        &self.db
    }

    fn tracked(&self) -> std::sync::MutexGuard<'_, BTreeMap<WalletId, Tracked>> {
        self.wallets.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The saved record of wallet `id`, judged against the store's cursor `loaded`: the record
    /// platform-wallet gets (empty unless [`Verdict::Kept`]) and why. Journaled; the wallet's
    /// tracking starts from here.
    pub fn take_back(&self, id: &WalletId, loaded: u32) -> (DashPayBackfillRecord, Verdict) {
        let (verdict, entry, record) = judge(crate::json_file::read(&self.file).ok(), id, loaded);
        crate::diag::record(crate::diag::Record::Backfill {
            outcome: verdict.name(),
            contacts: record.covered().len() as u32,
        });
        self.tracked().insert(
            *id,
            Tracked {
                cursor: Some(loaded),
                climb: None,
                entry,
            },
        );
        (record, verdict)
    }

    /// What a committed round changes in the record (see the module): the cursor followed, a
    /// rewind's climb, the record replaced. Written when the saved entry changes.
    fn committed(&self, id: &WalletId, round: Round) {
        let mut wallets = self.tracked();
        let w = wallets.entry(*id).or_default();
        let before = w.cursor;
        if let Some(h) = round.height {
            w.cursor = Some(before.map_or(h, |c| c.max(h)));
            if round.rewind {
                let to = before.unwrap_or(h).max(w.climb.map_or(0, |c| c.to));
                w.climb = Some(Climb { at: h, to });
            } else if let Some(climb) = &mut w.climb {
                climb.at = climb.at.max(h);
            }
        }
        let mut changed = false;
        if let Some(record) = round.record {
            changed = true;
            w.entry = match (record.is_empty(), w.cursor) {
                (true, _) => None,
                // A record with no cursor to vouch for is not kept.
                (false, None) => None,
                (false, Some(cursor)) => {
                    if let Some(climb) = &mut w.climb
                        && record.has_extent()
                    {
                        climb.to = climb.to.max(record.rewound_from);
                    } else if w.climb.is_none()
                        && record.has_extent()
                        && record.rewound_from > cursor
                    {
                        w.climb = Some(Climb {
                            at: cursor,
                            to: record.rewound_from,
                        });
                    }
                    Some(Entry::new(id, cursor, &record, false))
                }
            };
        }
        if let Some(climb) = w.climb
            && climb.at >= climb.to
        {
            w.climb = None;
        }
        if w.climb.is_none()
            && let (Some(entry), Some(cursor)) = (&w.entry, w.cursor)
            && !entry.complete
        {
            w.entry = Some(entry.with_cursor(id, cursor, true));
            changed = true;
        }
        if changed {
            let saved = Saved {
                wallets: wallets
                    .iter()
                    .filter_map(|(id, w)| Some((hex(id), w.entry.clone()?)))
                    .collect(),
            };
            drop(wallets);
            self.save(&saved);
        }
    }

    /// Writes the file whole; a failure is journaled and the file goes: an older record must not
    /// stay beside a store it no longer describes.
    fn save(&self, saved: &Saved) {
        let result = if saved.wallets.is_empty() {
            match std::fs::remove_file(&self.file) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.to_string()),
                _ => Ok(()),
            }
        } else {
            crate::json_file::save(&self.file, saved)
        };
        if result.is_err() {
            let _ = std::fs::remove_file(&self.file);
        }
    }
}

/// What [`Store::committed`] needs of a round, taken before the round goes to SQLite.
struct Round {
    height: Option<u32>,
    rewind: bool,
    record: Option<DashPayBackfillRecord>,
}

impl Round {
    fn of(changeset: &PlatformWalletChangeSet) -> Self {
        let core = changeset.core.as_ref();
        Round {
            height: core.and_then(|c| c.synced_height),
            rewind: core.is_some_and(|c| c.synced_height.is_some() && c.synced_height_is_rewind),
            record: changeset.dashpay_backfill.clone(),
        }
    }
}

/// The saved file judged for wallet `id` at the store's cursor `loaded`: the verdict, the entry
/// to go on from, and the record for platform-wallet.
fn judge(
    file: Option<Vec<u8>>,
    id: &WalletId,
    loaded: u32,
) -> (Verdict, Option<Entry>, DashPayBackfillRecord) {
    let none = DashPayBackfillRecord::default();
    let Some(bytes) = file else {
        return (Verdict::None, None, none);
    };
    let Ok(saved) = serde_json::from_slice::<Saved>(&bytes) else {
        return (Verdict::Damaged, None, none);
    };
    let Some(entry) = saved.wallets.get(&hex(id)) else {
        return (Verdict::None, None, none);
    };
    if entry.check != entry.digest(id) {
        return (Verdict::Tampered, None, none);
    }
    let Some(record) = entry.record() else {
        return (Verdict::Damaged, None, none);
    };
    if entry.cursor > loaded {
        return (Verdict::Ahead, None, none);
    }
    if !entry.complete {
        return (Verdict::Unfinished, None, none);
    }
    (Verdict::Kept, Some(entry.clone()), record)
}

/// Every method goes to the SQLite store — those with a default too, or the default would answer
/// instead of SQLite — except the backfill record's (see the module).
impl<P: PlatformWalletPersistence> PlatformWalletPersistence for Store<P> {
    fn store_commits_inline(&self) -> bool {
        self.says(P::store_commits_inline)
    }

    fn persistence_capabilities(&self) -> PersistenceCapabilities {
        let caps = self
            .inner
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
            .map_or(PersistenceCapabilities::NONE, P::persistence_capabilities);
        #[cfg(feature = "pool")]
        if !plain() && caps.contains(PersistenceCapabilities::ATOMIC_CHANGESETS) {
            return caps.union(PersistenceCapabilities::PRIVATE_CONTACT_REQUEST_SCAN_STATE);
        }
        caps
    }

    fn store_transient_is_reissuable(&self) -> bool {
        self.says(P::store_transient_is_reissuable)
    }

    fn stores_dashpay_backfill(&self) -> bool {
        !plain()
    }

    fn persists_durably(&self) -> bool {
        self.says(P::persists_durably)
    }

    fn store(
        &self,
        wallet_id: WalletId,
        mut changeset: PlatformWalletChangeSet,
    ) -> Result<(), PersistenceError> {
        if !plain()
            && let Some(core) = changeset.core.as_mut()
        {
            only_credited_as_new(core);
        }
        let _writing = self.writing.lock().unwrap_or_else(|e| e.into_inner());
        if !plain()
            && let Some(core) = changeset.core.as_mut()
        {
            self.merge_slices(wallet_id, core);
        }
        let round = Round::of(&changeset);
        #[cfg(feature = "pool")]
        let private = private_contacts::delta(changeset.contacts.as_ref());
        // SQLite first: the record vouches for the cursor of a committed round only.
        self.with(|inner| {
            inner.store(wallet_id, changeset)?;
            self.committed(&wallet_id, round);
            #[cfg(feature = "pool")]
            if !private.is_empty()
                && !plain()
                && inner
                    .persistence_capabilities()
                    .contains(PersistenceCapabilities::ATOMIC_CHANGESETS)
            {
                if !inner.store_commits_inline() {
                    inner.flush(wallet_id)?;
                }
                private_contacts::commit(&self.db, wallet_id, private)?;
            }
            Ok(())
        })
    }

    fn flush(&self, wallet_id: WalletId) -> Result<(), PersistenceError> {
        self.with(|inner| inner.flush(wallet_id))
    }

    fn persist_tracked_masternodes(
        &self,
        network: Network,
        records: &[TrackedMasternode],
    ) -> Result<(), PersistenceError> {
        self.with(|inner| inner.persist_tracked_masternodes(network, records))
    }

    fn load_tracked_masternodes(
        &self,
        network: Network,
    ) -> Result<Vec<TrackedMasternode>, PersistenceError> {
        self.with(|inner| inner.load_tracked_masternodes(network))
    }

    fn load(&self) -> Result<ClientStartState, PersistenceError> {
        // Keep the SDK snapshot and the claim reader on the same side of
        // every store round, including a re-read during manager startup.
        let _writing = self.writing.lock().unwrap_or_else(|e| e.into_inner());
        if !plain() {
            // Before the wallets are read, so key-wallet loads these coins as its own.
            self.restore_record_coins();
        }
        let mut state = self.with(P::load)?;
        if plain() {
            return Ok(state);
        }
        for (id, wallet) in state.wallets.iter_mut() {
            let loaded = wallet.wallet_info.metadata.synced_height;
            wallet.dashpay_backfill = self.take_back(id, loaded).0;
            // Before the SPV client starts: no block reaches the wallet before its claims.
            let locked = wallet
                .wallet_info
                .metadata
                .last_applied_chain_lock
                .as_ref()
                .map_or(0, |lock| lock.block_height);
            let mut db =
                crate::chain::open_read_only(&self.db).map_err(PersistenceError::backend)?;
            let snapshot = db.transaction().map_err(PersistenceError::backend)?;
            let records = recovery_records(&snapshot, id)?;
            let (spent, mut unspent) = recovery_coins(&snapshot, id)?;
            let claims = claims_of(&spent, &unspent, &records, locked);
            let held = wallet.wallet_info.restore_spent_outpoints(&claims.claimed);
            // Loaded as unspent, spent in a final block: not the wallet's any more.
            if !held.is_empty() {
                for account in wallet.wallet_info.accounts.all_funding_accounts_mut() {
                    for coin in &held {
                        account.utxos.remove(coin);
                    }
                }
                wallet.wallet_info.update_balance();
            }
            for point in &held {
                unspent.remove(point);
            }
            let held = held.len();
            restore_pending(&snapshot, id, wallet, &records, &spent, &unspent)?;
            crate::diag::record(crate::diag::Record::SpentClaims {
                claimed: claims.claimed.len() as u32,
                not_in_block: claims.not_in_block as u32,
                still_held: held as u32,
            });
        }
        #[cfg(feature = "pool")]
        if self
            .persistence_capabilities()
            .contains(PersistenceCapabilities::PRIVATE_CONTACT_SCAN_STATE_RESTART)
        {
            private_contacts::restore(&self.db, &mut state);
        }
        Ok(state)
    }

    fn get_core_tx_record(
        &self,
        wallet_id: WalletId,
        txid: &Txid,
    ) -> Result<Option<TransactionRecord>, PersistenceError> {
        self.with(|inner| inner.get_core_tx_record(wallet_id, txid))
    }

    fn list_wallet_core_txids(
        &self,
        wallet_id: WalletId,
    ) -> Result<Option<Vec<ListedCoreTxid>>, PersistenceError> {
        self.with(|inner| inner.list_wallet_core_txids(wallet_id))
    }

    fn get_dpns_name_state(
        &self,
        wallet_id: WalletId,
        wallet_identity_id: &Identifier,
        normalized_label: &str,
    ) -> Result<Option<DpnsNameStateEntry>, PersistenceError> {
        self.with(|inner| {
            inner.get_dpns_name_state(wallet_id, wallet_identity_id, normalized_label)
        })
    }
}

impl<P: PlatformWalletPersistence> Store<P> {
    /// The store keeps one row per transaction and its last write wins — a DashPay
    /// rescan's slice wrote over the spending account's, and the payment lost its change. Each
    /// record of the round is merged with the round's other slices of its transaction, then with
    /// the row already stored ([`convert::merge_slices`], the stored one first): the row holds
    /// every account's view. A row that does not read is written over as before.
    fn merge_slices(&self, wallet_id: WalletId, core: &mut CoreChangeSet) {
        let round = crate::convert::one_per_transaction(core.records.iter());
        core.records = round
            .into_iter()
            .map(|record| {
                match self.with(|inner| inner.get_core_tx_record(wallet_id, &record.txid)) {
                    Ok(Some(stored)) => crate::convert::merge_slices(&stored, &record),
                    _ => record,
                }
            })
            .collect();
    }
}

/// Takes out of a round's new coins those the wallet did not credit: the SQLite store
/// ignores the verdict and would write them unspent over a spent row. A coin the wallet did
/// credit has no verdict, so a funding brought back after a sweep still lands unspent.
fn only_credited_as_new(core: &mut CoreChangeSet) {
    let CoreChangeSet {
        new_utxos,
        utxo_credit_verdicts,
        ..
    } = core;
    new_utxos.retain(|coin| !utxo_credit_verdicts.contains_key(&coin.outpoint));
}

/// Read the same account records for the final claims and the reversible
/// spends. The history view skips unreadable rows. Loading must detect them.
fn recovery_records(
    conn: &rusqlite::Connection,
    id: &WalletId,
) -> Result<Vec<TransactionRecord>, PersistenceError> {
    let expected: i64 = conn
        .query_row(
            "SELECT count(*) FROM core_transactions \
             WHERE wallet_id = ?1 AND record_blob IS NOT NULL",
            [id.as_slice()],
            |row| row.get(0),
        )
        .map_err(PersistenceError::backend)?;
    let records = crate::chain::stored_records(conn, id).map_err(PersistenceError::backend)?;
    if usize::try_from(expected) != Ok(records.len()) {
        return Err(PersistenceError::backend("Incomplete wallet history"));
    }
    Ok(records)
}

/// One snapshot for both kinds of claim. Unlike the diagnostic reader,
/// never drop a damaged outpoint or silently select one of two versions.
fn recovery_coins(
    conn: &rusqlite::Connection,
    id: &WalletId,
) -> Result<(BTreeSet<OutPoint>, BTreeSet<OutPoint>), PersistenceError> {
    let mut stmt = conn
        .prepare("SELECT outpoint, spent FROM core_utxos WHERE wallet_id = ?1")
        .map_err(PersistenceError::backend)?;
    let mut rows = stmt
        .query([id.as_slice()])
        .map_err(PersistenceError::backend)?;
    let mut spent = BTreeSet::new();
    let mut unspent = BTreeSet::new();
    while let Some(row) = rows.next().map_err(PersistenceError::backend)? {
        let invalid = || PersistenceError::backend("Ambiguous stored outpoint");
        let blob = row
            .get_ref(0)
            .map_err(|_| invalid())?
            .as_blob()
            .map_err(|_| invalid())?;
        let config = bincode::config::standard().with_limit::<64>();
        let (point, used) = bincode::serde::decode_from_slice::<OutPoint, _>(blob, config)
            .map_err(|_| invalid())?;
        if used != blob.len() || spent.contains(&point) || unspent.contains(&point) {
            return Err(invalid());
        }
        match row.get::<_, i64>(1).map_err(|_| invalid())? {
            0 => unspent.insert(point),
            1 => spent.insert(point),
            _ => return Err(invalid()),
        };
    }
    Ok((spent, unspent))
}

/// Replay observed payments on the private load state. The SDK's
/// unconfirmed_outgoing_txs queue also schedules a resend, which would
/// be wrong for a transaction we only observed.
fn restore_pending(
    conn: &rusqlite::Connection,
    wallet_id: &WalletId,
    state: &mut platform_wallet::changeset::ClientWalletStartState,
    records: &[TransactionRecord],
    spent: &BTreeSet<OutPoint>,
    unspent: &BTreeSet<OutPoint>,
) -> Result<(), PersistenceError> {
    use key_wallet::account::ManagedAccountTrait;
    use key_wallet::managed_account::transaction_record::{OutputRole, TransactionDirection};
    use key_wallet::transaction_checking::{
        TransactionContext, TransactionRouter, TransactionType,
    };

    let ordinary = |r: &TransactionRecord| {
        matches!(r.context, TransactionContext::Mempool)
            && (r.transaction_type == TransactionType::Standard
                || TransactionRouter::classify_transaction(&r.transaction)
                    == TransactionType::Standard)
    };
    if !records.iter().any(ordinary) {
        return Ok(());
    }
    let parents: BTreeMap<_, _> = records.iter().map(|r| (r.txid, r)).collect();
    if parents.len() != records.len() {
        return Err(PersistenceError::backend("Duplicate transaction record"));
    }
    let is_coin = |p: &OutPoint| spent.contains(p) || unspent.contains(p);
    let mut pending = BTreeMap::new();
    let mut occupied = BTreeMap::new();
    for record in records.iter().filter(|r| ordinary(r)) {
        let tx = &record.transaction;
        // A historical stub has no transaction body to replay and no
        // parent evidence. Never extend that exception to a real send
        // without change, or to a damaged record pointing at a known parent.
        if tx.output.is_empty()
            && record.input_details.is_empty()
            && record.output_details.is_empty()
            && tx.txid() != record.txid
            && tx
                .input
                .iter()
                .all(|i| !parents.contains_key(&i.previous_output.txid))
        {
            continue;
        }
        let mut attributed = BTreeSet::new();
        for detail in &record.input_details {
            let input = tx
                .input
                .get(detail.index as usize)
                .ok_or_else(|| PersistenceError::backend("Unknown payment input"))?;
            if !is_coin(&input.previous_output)
                || occupied
                    .insert(input.previous_output, record.txid)
                    .is_some()
            {
                return Err(PersistenceError::backend("Conflicting payment inputs"));
            }
            attributed.insert(detail.index as usize);
        }
        for (index, input) in tx.input.iter().enumerate() {
            let point = input.previous_output;
            let owned = parents.get(&point.txid).is_some_and(|parent| {
                parent.output_details.iter().any(|d| {
                    d.index == point.vout
                        && matches!(d.role, OutputRole::Received | OutputRole::Change)
                })
            });
            if !attributed.contains(&index) && (is_coin(&point) || owned) {
                return Err(PersistenceError::backend("Incomplete payment attribution"));
            }
        }
        if attributed.is_empty() {
            // An incoming transfer normally has no known input parents.
            // Losing both the parents and the coin rows must not erase
            // independent evidence that this wallet actually spent funds.
            if record.direction != TransactionDirection::Incoming
                || record.net_amount < 0
                || record.fee.is_some()
                || record
                    .output_details
                    .iter()
                    .any(|d| d.role == OutputRole::Sent)
            {
                return Err(PersistenceError::backend("Unattributed pending spend"));
            }
            continue;
        }
        let invalid = || PersistenceError::backend("Invalid pending payment");
        let total = tx
            .output
            .iter()
            .try_fold(0u64, |sum, o| sum.checked_add(o.value))
            .ok_or_else(invalid)?;
        let funding = record
            .input_details
            .iter()
            .try_fold(0u64, |sum, d| sum.checked_add(d.value))
            .ok_or_else(invalid)?;
        if attributed.len() < tx.input.len() {
            // External inputs can fund the payment, but cannot explain a
            // wallet debit. The merged net includes our change and receipts
            // once per output. Use the saved net before replay can replace it.
            let mut seen = BTreeSet::new();
            let mut credits = 0u64;
            for detail in &record.output_details {
                if matches!(detail.role, OutputRole::Received | OutputRole::Change) {
                    let output = tx.output.get(detail.index as usize).ok_or_else(invalid)?;
                    if output.value != detail.value {
                        return Err(invalid());
                    }
                    if seen.insert(detail.index) {
                        credits = credits.checked_add(output.value).ok_or_else(invalid)?;
                    }
                }
            }
            // A missing change role must not lower the bound when the
            // wallet still holds the output. Verify the exact coin and
            // its script in the same funding account before replay.
            let accounts = state.wallet_info.accounts.all_funding_accounts();
            for (index, output) in tx.output.iter().enumerate() {
                let vout = u32::try_from(index).map_err(|_| invalid())?;
                let point = OutPoint::new(record.txid, vout);
                if seen.contains(&vout) || !unspent.contains(&point) {
                    continue;
                }
                if !accounts.iter().any(|account| {
                    account
                        .utxos
                        .get(&point)
                        .is_some_and(|coin| coin.txout == *output)
                        && !account
                            .managed_account_type()
                            .to_account_type()
                            .is_contact_owned()
                        && account.contains_script_pub_key(&output.script_pubkey)
                }) {
                    return Err(PersistenceError::backend("Unverified pending credit"));
                }
                credits = credits.checked_add(output.value).ok_or_else(invalid)?;
            }
            if i128::from(record.net_amount) < i128::from(credits) - i128::from(funding) {
                return Err(PersistenceError::backend("Unexplained pending debit"));
            }
        }
        if tx.txid() != record.txid
            || record.account_type.is_contact_owned()
            || tx.special_transaction_payload.is_some()
            || record.transaction_type != TransactionType::Standard
            || TransactionRouter::classify_transaction(tx) != TransactionType::Standard
            || tx.output.is_empty()
            || total.max(funding) > key_wallet::dashcore::constants::MAX_MONEY
            || (attributed.len() == tx.input.len() && funding < total)
        {
            return Err(invalid());
        }
        pending.insert(record.txid, record);
    }
    if pending.is_empty() {
        return Ok(());
    }

    // A child spending change needs its parent first, regardless of SQLite
    // row order. Count one dependency per edge, even for sibling outputs.
    let mut children = BTreeMap::<Txid, Vec<Txid>>::new();
    let mut waiting = BTreeMap::<Txid, usize>::new();
    for record in records {
        for input in &record.transaction.input {
            let point = input.previous_output;
            if occupied.get(&point).is_some_and(|id| *id != record.txid) {
                return Err(PersistenceError::backend("Pending input already spent"));
            }
            if pending.contains_key(&record.txid) && pending.contains_key(&point.txid) {
                children.entry(point.txid).or_default().push(record.txid);
                *waiting.entry(record.txid).or_default() += 1;
            }
        }
    }
    let mut ready: Vec<_> = pending
        .keys()
        .filter(|id| !waiting.contains_key(*id))
        .copied()
        .collect();
    // Replaying history may remove a stale credit but must never add a
    // coin, change another output or hide an independent payment input.
    let coins = |info: &key_wallet::wallet::ManagedWalletInfo| {
        info.utxos()
            .into_iter()
            .map(|u| (u.outpoint, u.txout.clone()))
            .collect::<BTreeMap<_, _>>()
    };
    let mut expected = coins(&state.wallet_info);
    if !expected.keys().eq(unspent.iter()) {
        return Err(PersistenceError::backend("Unresolved wallet outputs"));
    }
    for point in occupied.keys() {
        if let Some(coin) = expected.remove(point)
            && parents
                .get(&point.txid)
                .and_then(|r| r.transaction.output.get(point.vout as usize))
                != Some(&coin)
        {
            return Err(PersistenceError::backend("Inconsistent stored coin"));
        }
    }
    let mut inputs = Vec::with_capacity(occupied.len());
    while let Some(id) = ready.pop() {
        let record = pending
            .remove(&id)
            .ok_or_else(|| PersistenceError::backend("Duplicate pending payment"))?;
        inputs.extend(replay_payment(conn, wallet_id, state, record, &parents)?);
        for child in children.remove(&id).unwrap_or_default() {
            let count = waiting
                .get_mut(&child)
                .ok_or_else(|| PersistenceError::backend("Missing payment dependency"))?;
            *count -= 1;
            if *count == 0 {
                ready.push(child);
            }
        }
    }
    if !pending.is_empty() || coins(&state.wallet_info) != expected {
        return Err(PersistenceError::backend("Incomplete payment recovery"));
    }
    // The account's spent set is private. Test its effect on a disposable
    // copy: even a fresh delivery of every spent parent must credit none.
    // restore_utxos bypasses final claims, so a permanent claim alone
    // cannot satisfy this check.
    let mut probe = state.wallet_info.clone();
    let unmatched = probe
        .restore_utxos(&state.wallet, inputs)
        .map_err(|_| PersistenceError::backend("Cannot verify recovered spends"))?;
    if !unmatched.is_empty() || coins(&probe) != expected {
        return Err(PersistenceError::backend("Unprotected recovered input"));
    }
    let total = expected
        .values()
        .try_fold(0u64, |sum, o| sum.checked_add(o.value))
        .ok_or_else(|| PersistenceError::backend("Invalid recovered balance"))?;
    state.wallet_info.update_balance();
    if state.wallet_info.balance().total() != total {
        return Err(PersistenceError::backend("Inconsistent recovered balance"));
    }
    Ok(())
}

fn replay_payment(
    conn: &rusqlite::Connection,
    wallet_id: &WalletId,
    state: &mut platform_wallet::changeset::ClientWalletStartState,
    record: &TransactionRecord,
    parents: &BTreeMap<Txid, &TransactionRecord>,
) -> Result<Vec<key_wallet::Utxo>, PersistenceError> {
    use key_wallet::account::ManagedAccountTrait;
    use key_wallet::managed_account::transaction_record::OutputRole;
    use key_wallet::transaction_checking::WalletTransactionChecker;
    use std::task::{Context, Poll, Waker};

    let invalid = || PersistenceError::backend("Unverified payment input");
    // SQLite omits spent coins. Temporarily stage their actual outputs
    // for the checker, including for sends that paid no change to us.
    let mut inputs = Vec::new();
    let mut stored = conn
        .prepare_cached(
            "SELECT EXISTS(SELECT 1 FROM core_utxos WHERE wallet_id = ?1 AND outpoint = ?2 \
             AND value = ?3 AND script = ?4 AND is_sweep_placeholder = 0 \
             AND (spent_in_txid IS NULL OR spent_in_txid = ?5))",
        )
        .map_err(PersistenceError::backend)?;
    for detail in &record.input_details {
        let point = record
            .transaction
            .input
            .get(detail.index as usize)
            .ok_or_else(invalid)?
            .previous_output;
        let parent = parents.get(&point.txid).ok_or_else(invalid)?;
        let output = parent
            .transaction
            .output
            .get(point.vout as usize)
            .ok_or_else(invalid)?;
        let mut details = parent
            .output_details
            .iter()
            .filter(|d| d.index == point.vout);
        let owned = details.next().ok_or_else(invalid)?;
        let address = key_wallet::dashcore::Address::from_script(
            &output.script_pubkey,
            state.wallet_info.network,
        )
        .map_err(|_| invalid())?;
        if details.next().is_some()
            || !matches!(owned.role, OutputRole::Received | OutputRole::Change)
            || owned.address.as_ref() != Some(&detail.address)
            || owned.value != detail.value
            || parent.transaction.txid() != point.txid
            || parent.account_type.is_contact_owned()
            || output.value != detail.value
            || output.value > key_wallet::dashcore::constants::MAX_MONEY
            || output.script_pubkey != detail.address.script_pubkey()
            || address != detail.address
        {
            return Err(invalid());
        }
        let encoded = bincode::serde::encode_to_vec(point, bincode::config::standard())
            .map_err(|_| invalid())?;
        let matches: bool = stored
            .query_row(
                rusqlite::params![
                    wallet_id.as_slice(),
                    encoded,
                    i64::try_from(output.value).map_err(|_| invalid())?,
                    output.script_pubkey.as_bytes(),
                    AsRef::<[u8]>::as_ref(&record.txid),
                ],
                |row| row.get(0),
            )
            .map_err(PersistenceError::backend)?;
        if !matches {
            return Err(invalid());
        }
        let mut coin = key_wallet::Utxo::new(
            point,
            output.clone(),
            detail.address.clone(),
            parent.height().unwrap_or(0),
            parent.transaction.is_coin_base(),
        );
        coin.is_confirmed = parent.is_confirmed();
        inputs.push(coin);
    }
    let info = &mut state.wallet_info;
    let unmatched = info
        .restore_utxos(&state.wallet, inputs.iter().cloned())
        .map_err(|_| invalid())?;
    if !unmatched.is_empty() {
        return Err(invalid());
    }

    // The pinned key-wallet checker does all its work on the first poll.
    // Never enter a runtime or publish a half-applied load if that changes.
    let result = {
        let mut check = info.check_core_transaction(
            &record.transaction,
            record.context.clone(),
            &mut state.wallet,
            true,
            false,
        );
        let mut context = Context::from_waker(Waker::noop());
        let Poll::Ready(result) = check.as_mut().poll(&mut context) else {
            return Err(PersistenceError::backend("Asynchronous payment recovery"));
        };
        result
    };
    if !result.is_relevant || !result.is_new_transaction || !result.state_modified {
        return Err(invalid());
    }
    // The store merges and sorts account slices. The base account must
    // fund at least one input, but not necessarily input zero.
    let accounts = info.accounts.all_funding_accounts();
    let mut base_funds = false;
    for (saved, input) in record.input_details.iter().zip(&inputs) {
        let script = saved.address.script_pubkey();
        let parent = parents.get(&input.outpoint.txid).ok_or_else(invalid)?;
        // A merged funding transaction can pay several accounts. Its
        // base must be an actual participant, not necessarily this owner.
        if !accounts.iter().any(|a| {
            a.managed_account_type().to_account_type() == parent.account_type
                && (parent
                    .input_details
                    .iter()
                    .any(|d| a.contains_script_pub_key(&d.address.script_pubkey()))
                    || parent.output_details.iter().any(|d| {
                        matches!(d.role, OutputRole::Received | OutputRole::Change)
                            && d.address.as_ref().is_some_and(|address| {
                                a.contains_script_pub_key(&address.script_pubkey())
                            })
                    }))
        }) {
            return Err(invalid());
        }
        let mut owners = accounts.iter().filter(|account| {
            account.contains_script_pub_key(&script)
                && account.transactions().get(&record.txid).is_some_and(|r| {
                    !r.account_type.is_contact_owned()
                        && r.account_type == account.managed_account_type().to_account_type()
                        && r.transaction == record.transaction
                        && r.context == record.context
                        && r.input_details.iter().any(|seen| {
                            saved.index == seen.index
                                && saved.value == seen.value
                                && saved.address == seen.address
                        })
                })
        });
        let owner = owners.next().ok_or_else(invalid)?;
        base_funds |= owner.managed_account_type().to_account_type() == record.account_type;
        if owners.next().is_some() {
            return Err(invalid());
        }
    }
    if !base_funds {
        return Err(invalid());
    }
    Ok(inputs)
}

/// The store's coins to claim: each with the transaction that spent it in a final block.
#[derive(Debug, Default, PartialEq)]
pub struct Claims {
    pub claimed: Vec<(OutPoint, Option<Txid>)>,
    /// Spent in the store, but no spender of it in a final block there: not claimed (the
    /// journal's `notInBlock`).
    pub not_in_block: usize,
}

/// The coins of wallet `wallet` in the store at `db` (`core_utxos`, either `spent`) whose spender
/// it holds in a final block (`core_transactions`), read only; `locked`: the height of the last
/// ChainLock applied. A store this does not read claims nothing: the pass as before, never a
/// coin hidden for nothing.
pub fn spent_claims(db: &Path, wallet: &WalletId, locked: u32) -> Claims {
    let Ok(spent) = outpoints(db, wallet, true) else {
        return Claims::default();
    };
    // default-ok: unread claims nothing: no coin is hidden
    let unspent = outpoints(db, wallet, false).unwrap_or_default();
    // default-ok: unread claims nothing: no coin is hidden
    let records = crate::chain::stored_history(db, wallet).unwrap_or_default();
    claims_of(&spent, &unspent, &records, locked)
}

fn claims_of(
    spent: &BTreeSet<OutPoint>,
    unspent: &BTreeSet<OutPoint>,
    records: &[TransactionRecord],
    locked: u32,
) -> Claims {
    let mut spender: BTreeMap<OutPoint, Txid> = BTreeMap::new();
    for record in records {
        // A block alone may still be reorganized out, and its spend with it: claimed at every
        // start, the coin would stay hidden until a resync. A ChainLock is final, the block's
        // own or a later one's, and in Dash a block gets one within seconds.
        let under_lock = record
            .context
            .block_info()
            .is_some_and(|b| b.height() <= locked);
        if !record.context.is_chain_locked() && !under_lock {
            continue;
        }
        for input in &record.transaction.input {
            spender.insert(input.previous_output, record.txid);
        }
    }
    let mut claims = Claims::default();
    for outpoint in spent {
        match spender.get(outpoint) {
            Some(txid) => claims.claimed.push((*outpoint, Some(*txid))),
            None => claims.not_in_block += 1,
        }
    }
    for outpoint in unspent {
        if let Some(txid) = spender.get(outpoint) {
            claims.claimed.push((*outpoint, Some(*txid)));
        }
    }
    claims
}

#[cfg(test)]
fn spent_outpoints(db: &Path, wallet: &WalletId) -> Result<BTreeSet<OutPoint>, String> {
    outpoints(db, wallet, true)
}

/// `core_utxos` rows with this `spent`; the outpoint is the store's bincode of it.
impl<P: PlatformWalletPersistence> Store<P> {
    /// Patch No. 11 is dropped: upstream #1326 takes in a finalized transaction's outputs to
    /// addresses derived since, on the rescan, and corrects its record. The bridge writes the
    /// corrected record's row at once, but our SQLite store writes a coin only from `new_utxos`:
    /// closed before evolite saved the coin (`Chain::save_coins`), the row says the output is
    /// ours, no coin row exists, and a rescan gives nothing (the record already owns it). Such
    /// coins are written back here, from the store's own records, by [`record_coins`]: one
    /// changeset for each wallet, the count in the journal (no outpoint: the journal keeps no
    /// txid). A store that does not read restores nothing.
    fn restore_record_coins(&self) {
        let Ok(wallets) = wallet_ids(&self.db) else {
            return;
        };
        for id in wallets {
            let Ok(coins) = record_coins(&self.db, &id) else {
                continue;
            };
            if coins.is_empty() {
                continue;
            }
            let restored = coins.len() as u32;
            let changeset = PlatformWalletChangeSet {
                core: Some(CoreChangeSet {
                    new_utxos: coins,
                    ..CoreChangeSet::default()
                }),
                ..PlatformWalletChangeSet::default()
            };
            let written = self.with(|p| p.store(id, changeset)).is_ok();
            crate::diag::record(crate::diag::Record::RecordCoinsRestored { restored, written });
        }
    }
}

/// The wallets the store keeps records of (the only ones a coin can be written back for).
fn wallet_ids(db: &Path) -> Result<Vec<WalletId>, String> {
    let conn = crate::spv::chain::open_read_only(db)?;
    let mut stmt = conn
        .prepare("SELECT DISTINCT wallet_id FROM core_transactions")
        .map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map([], |row| row.get::<_, Vec<u8>>(0))
        .map_err(|e| e.to_string())?;
    Ok(rows
        .filter_map(Result::ok)
        .filter_map(|id| <WalletId>::try_from(id.as_slice()).ok())
        .collect())
}

/// The coins `wallet`'s stored records prove ours that the store has no row of, by upstream's
/// own rules (platform-wallet 5.1 `core_bridge.rs`: `derive_new_utxos` and
/// `utxo_credit_verdicts_from_wallet`):
/// - the record finalized (in a chainlocked block): a coin of it can no longer be undone;
/// - not a contact's watch-only slice (`is_contact_watch_only`);
/// - each output the record itself classifies `Received` or `Change` (its role as stored: no
///   role is worked out again here), with its address;
/// - no row of that outpoint in the store, spent or not (a spent row is the store's spent mark),
///   and no stored record spends it;
/// - value and script from the record's own transaction, the height from its block.
pub(crate) fn record_coins(db: &Path, wallet: &WalletId) -> Result<Vec<key_wallet::Utxo>, String> {
    use key_wallet::managed_account::transaction_record::OutputRole;
    use key_wallet::transaction_checking::TransactionContext;
    let conn = crate::spv::chain::open_read_only(db)?;
    let records = crate::spv::chain::stored_records(&conn, wallet)?;
    drop(conn);
    let rows: BTreeSet<OutPoint> = outpoints(db, wallet, true)?
        .into_iter()
        .chain(outpoints(db, wallet, false)?)
        .collect();
    let spent: BTreeSet<OutPoint> = records
        .iter()
        .flat_map(|r| r.transaction.input.iter().map(|i| i.previous_output))
        .collect();
    let mut coins = Vec::new();
    for record in &records {
        if !record.context.is_chain_locked() || record.account_type.is_contact_owned() {
            continue;
        }
        let height = record.context.block_info().map(|b| b.height());
        let Some(height) = height else {
            continue;
        };
        let owns_any_input = !record.input_details.is_empty();
        for detail in &record.output_details {
            if !matches!(detail.role, OutputRole::Received | OutputRole::Change) {
                continue;
            }
            let outpoint = OutPoint::new(record.txid, detail.index);
            if rows.contains(&outpoint) || spent.contains(&outpoint) {
                continue;
            }
            let (Some(txout), Some(address)) = (
                record.transaction.output.get(detail.index as usize),
                detail.address.clone(),
            ) else {
                continue;
            };
            let mut coin = key_wallet::Utxo::new(
                outpoint,
                txout.clone(),
                address,
                height,
                record.transaction.is_coin_base(),
            );
            coin.is_confirmed = matches!(
                record.context,
                TransactionContext::InBlock(_) | TransactionContext::InChainLockedBlock(_)
            );
            coin.is_trusted = matches!(detail.role, OutputRole::Change) && owns_any_input;
            coins.push(coin);
        }
    }
    Ok(coins)
}

fn outpoints(db: &Path, wallet: &WalletId, spent: bool) -> Result<BTreeSet<OutPoint>, String> {
    use rusqlite::OpenFlags;
    let conn = rusqlite::Connection::open_with_flags(
        db,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .map_err(|e| e.to_string())?;
    let mut stmt = conn
        .prepare("SELECT outpoint FROM core_utxos WHERE wallet_id = ?1 AND spent = ?2")
        .map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map(rusqlite::params![wallet.as_slice(), spent], |row| {
            row.get::<_, Vec<u8>>(0)
        })
        .map_err(|e| e.to_string())?;
    let config = bincode::config::standard().with_limit::<64>();
    Ok(rows
        .filter_map(Result::ok)
        .filter_map(|blob| {
            bincode::serde::decode_from_slice::<OutPoint, _>(&blob, config)
                .ok()
                .filter(|(_, used)| *used == blob.len())
                .map(|(outpoint, _)| outpoint)
        })
        .collect())
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn unhex(text: &str) -> Option<Vec<u8>> {
    if !text.len().is_multiple_of(2) || !text.is_ascii() {
        return None;
    }
    (0..text.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&text[i..i + 2], 16).ok())
        .collect()
}

#[cfg(test)]
mod tests;

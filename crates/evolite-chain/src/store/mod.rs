//! platform-wallet's SQLite store with what it does not keep:
//!
//! 1. **DashPay's backfill record.** platform-wallet rewinds the filters to where contacts were
//!    first paid unless a stored record says those blocks were already scanned with the
//!    contacts' addresses watched. The SQLite backend keeps no such record, so the filters went
//!    back ~18 000 blocks at every start of the chain — and old payments came back on screen
//!    before the blocks that spent them. [`Store`] keeps the record in `backfill.json` beside the
//!    store and answers [`stores_dashpay_backfill`](PlatformWalletPersistence) `true`.
//! 2. **Spent coins.** The store does not load the transactions that spent the wallet's coins,
//!    so a rewound pass credited them again. Its spent coins (`core_utxos`, `spent = 1`) are
//!    claimed at the load ([`ManagedWalletInfo::restore_spent_outpoints`]): a claimed coin is
//!    never credited again.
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
//! the check at the load is for rows written before that, and for a spend from an earlier run
//! that is not final yet, which the wallet credits again until its block comes.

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
        #[cfg(feature = "pool")]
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
            let claims = spent_claims(&self.db, id, locked);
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
            let held = held.len();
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

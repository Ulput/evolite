//! Spends that hold our coins, on rust-dashcore v0.46.1 (the security audit's F3; patch No. 20
//! of `vendor/rust-dashcore/EVOLITE.md`).
//!
//! Any input naming our coin takes it out of the balance, and in the mempool no signature is
//! checked: a peer could freeze our coin with an unsigned spend that never settles, and
//! key-wallet keeps such a spend for ever. evolite keeps the clock:
//! - `held-since.json` holds each unconfirmed spend's first sight (seconds since 1970, by the
//!   wall clock, so it runs across restarts: counted from each load, a wallet opened once a day
//!   would keep the coin frozen for ever) and `own` for the ones we sent ([`Chain::mark_own`]);
//! - past [`HELD_FOR`], one not ours is abandoned through the key-wallet-manager copy's
//!   `abandon_and_sweep`, which tells the store (`TransactionsSwept`: the coin `spent = 0`, the
//!   phantom row deleted), with the store mirror's spends for descendants the wallet does not
//!   hold (`external_spends`);
//! - key-wallet releases the coin for a rescan to find, it does not credit it again: the filters
//!   are rescanned from the earliest released coin's block, so the coin is back in the same run.
//!
//! The SQLite store restores observed pending payments before the manager is published.
//! The clock below depends only on the live records and the saved ownership markers.
//! Restoring an observation gives no permission to resend it.

use super::*;
use key_wallet::dashcore::{OutPoint, Txid};
use key_wallet::managed_account::transaction_record::TransactionRecord;
use key_wallet::transaction_checking::TransactionContext;
use key_wallet::wallet::managed_wallet_info::wallet_info_interface::WalletInfoInterface;
use std::collections::BTreeMap;

/// How long an unconfirmed spend not ours holds our coin before it is abandoned (dash-spv's
/// mempool expiry was 24 h).
pub const HELD_FOR: u64 = 24 * 60 * 60;

/// One `held-since.json` entry.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(super) struct Held {
    /// The first sight, seconds since 1970.
    pub(super) since: u64,
    /// Sent by this wallet (or a special transaction platform-wallet tracks): never expired.
    #[serde(default)]
    pub(super) own: bool,
}

/// A row as written before `own` (a bare number) or after.
#[derive(serde::Deserialize)]
#[serde(untagged)]
enum Row {
    Since(u64),
    Held(Held),
}

fn now_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or_default() // default-ok: a clock before 1970: every time is «the first», nothing expires
}

impl Chain {
    /// The store's path while one is open.
    fn store_db(&self) -> Option<std::path::PathBuf> {
        self.persister
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
            .map(|store| store.db_path().to_path_buf())
    }

    /// At a wallet's load: `held-since.json` in step, and what has run out expired.
    /// The store has already restored the reversible spend records.
    pub(super) async fn hold_stored_spends(&self, wallet: &PlatformWallet) {
        self.keep_held_since(wallet).await;
    }

    /// Our own send, marked so its time never runs out here (the architect's condition 3: the
    /// `own` set dash-spv kept is gone in 0.46).
    pub(crate) fn mark_own(&self, txid: Txid) {
        let guard = self.held_since.lock().unwrap_or_else(|e| e.into_inner());
        let Some(path) = guard.as_ref() else {
            return;
        };
        let mut held = read_held_since(path);
        held.entry(txid)
            .and_modify(|h| h.own = true)
            .or_insert(Held {
                since: now_secs(),
                own: true,
            });
        save_held_since(path, &held);
    }

    /// `held-since.json` in step with `wallet`'s unconfirmed spends: each keeps the time it was
    /// first seen (an earlier one is never replaced; one new gets now), one no longer unconfirmed
    /// (settled, or expired) goes; then each one not ours held [`HELD_FOR`] is expired
    /// ([`Self::expire_held`]). A file that doesn't read is set aside and journaled by
    /// [`evolite_local::json_file::read_cache`], and the times count from now, as before the file.
    pub async fn keep_held_since(&self, wallet: &PlatformWallet) {
        let now = now_secs();
        let id = wallet.wallet_id();
        let unconfirmed = {
            let manager = wallet.wallet_manager().read().await;
            let Some(info) = manager.get_wallet_info(&id) else {
                return;
            };
            unconfirmed_spends(info)
        };
        let expired = {
            let guard = self.held_since.lock().unwrap_or_else(|e| e.into_inner());
            let Some(path) = guard.as_ref() else {
                return;
            };
            let before = read_held_since(path);
            let kept = held_since_now(&before, &unconfirmed, now);
            if kept != before {
                save_held_since(path, &kept);
            }
            expired_at(&kept, now)
        };
        if !expired.is_empty() {
            self.expire_held(wallet, &expired).await;
        }
    }

    /// Abandon each of `expired` (and what was built on it), the store told by the sweep, then
    /// rescan from the earliest released coin's block so it is credited again in this run.
    async fn expire_held(&self, wallet: &PlatformWallet, expired: &[Txid]) {
        let id = wallet.wallet_id();
        // The store mirror's records: who spent what (descendants the wallet doesn't hold), and
        // the funding heights of coins whose record the wallet pruned.
        // A store not read: the wallet's own records only (said in the journal's line).
        let stored = self
            .store_db()
            .and_then(|store| store_read::stored_history(&store, &id).ok());
        let store_read = stored.is_some();
        let stored = stored.unwrap_or_default(); // default-ok: said as store_read: false
        let spends = external_spends(&stored);
        let mut manager = wallet.wallet_manager().write().await;
        let mut released = Vec::new();
        let mut abandoned = 0u32;
        for root in expired {
            let swept = manager.abandon_and_sweep(&id, *root, |info| {
                info.core_wallet
                    .abandon_transaction_with_spends(*root, &spends)
            });
            if let Some((_, coins)) = swept.filter(|(outcome, _)| !outcome.is_empty()) {
                abandoned += 1;
                released.extend(coins);
            }
        }
        let line = |rescan: bool, released: usize| crate::diag::Record::HeldExpired {
            due: expired.len() as u32,
            abandoned,
            released: released as u32,
            rescan,
            store_read,
        };
        let Some(info) = manager.get_wallet_info_mut(&id) else {
            crate::diag::record(line(false, released.len()));
            return;
        };
        let mut records: Vec<&TransactionRecord> = stored.iter().collect();
        let held: Vec<TransactionRecord> = info
            .accounts()
            .all_accounts()
            .into_iter()
            .flat_map(|account| account.transactions().values().cloned().collect::<Vec<_>>())
            .collect();
        records.extend(held.iter());
        // A coin of no known block (its funding unconfirmed) is not rescanned for: `rescan` false.
        let rescan = match rescan_from(&released, &records) {
            Some(from) if from < info.synced_height() => {
                info.update_synced_height(from);
                true
            }
            _ => false,
        };
        crate::diag::record(line(rescan, released.len()));
    }
}

/// A record that can no longer be double spent: in a block, chainlocked or InstantSend-locked.
fn settled(record: &TransactionRecord) -> bool {
    record.is_confirmed()
        || matches!(record.context, TransactionContext::InstantSend(_))
        || record.context.is_chain_locked()
}

/// The wallet's unconfirmed transactions, by txid: every account's records not in a block.
/// rust-dashcore 0.46 has no `unconfirmed_transactions` of its own (that was our patch).
pub fn unconfirmed_txids(info: &impl WalletInfoInterface) -> Vec<Txid> {
    let mut txids: Vec<Txid> = info
        .accounts()
        .all_accounts()
        .into_iter()
        .flat_map(|account| {
            account
                .transactions()
                .values()
                .filter(|record| !record.is_confirmed())
                .map(|record| record.txid)
                .collect::<Vec<_>>()
        })
        .collect();
    txids.sort();
    txids.dedup();
    txids
}

/// The wallet's unsettled transactions with whether each is a special one (an asset lock and
/// the like, which platform-wallet tracks and resumes itself): those count as our own.
fn unconfirmed_spends(info: &impl WalletInfoInterface) -> BTreeMap<Txid, bool> {
    let mut spends = BTreeMap::new();
    for account in info.accounts().all_accounts() {
        for record in account.transactions().values().filter(|r| !settled(r)) {
            let special = record.transaction.special_transaction_payload.is_some();
            *spends.entry(record.txid).or_insert(false) |= special;
        }
    }
    spends
}

/// `held-since.json`, by txid. A row that is not a txid is left out; a bare number (before
/// `own`) is a spend not marked ours.
fn read_held_since(path: &std::path::Path) -> BTreeMap<Txid, Held> {
    evolite_local::json_file::read_cache(path, |bytes| {
        serde_json::from_slice::<BTreeMap<String, Row>>(bytes).ok()
    })
    .unwrap_or_default() // default-ok: no file, or one set aside: from now, as before the file
    .into_iter()
    .filter_map(|(txid, row)| {
        let held = match row {
            Row::Since(since) => Held { since, own: false },
            Row::Held(held) => held,
        };
        Some((txid.parse().ok()?, held))
    })
    .collect()
}

fn save_held_since(path: &std::path::Path, held: &BTreeMap<Txid, Held>) {
    let text: BTreeMap<String, Held> = held
        .iter()
        .map(|(txid, held)| (txid.to_string(), *held))
        .collect();
    // Not saved: the times count from now at the next load, as before the file.
    let _ = evolite_local::json_file::save(path, &text);
}

/// What `held-since.json` keeps for `unconfirmed` (txid → special) at `now`: each one's first
/// sight as `before` has it (never later than now), or `now` for one new; `own` as marked, or
/// for a special transaction; nothing for one no longer unconfirmed.
fn held_since_now(
    before: &BTreeMap<Txid, Held>,
    unconfirmed: &BTreeMap<Txid, bool>,
    now: u64,
) -> BTreeMap<Txid, Held> {
    unconfirmed
        .iter()
        .map(|(txid, special)| {
            let was = before.get(txid);
            let held = Held {
                since: was.map_or(now, |h| h.since).min(now),
                own: was.is_some_and(|h| h.own) || *special,
            };
            (*txid, held)
        })
        .collect()
}

/// The spends not ours held [`HELD_FOR`] or longer at `now`.
fn expired_at(held: &BTreeMap<Txid, Held>, now: u64) -> Vec<Txid> {
    held.iter()
        .filter(|(_, h)| !h.own && now.saturating_sub(h.since) >= HELD_FOR)
        .map(|(txid, _)| *txid)
        .collect()
}

/// The store mirror's unsettled spends: each input outpoint → the transaction spending it, for
/// the abandon's walk over descendants the wallet does not hold (the architect's condition 2).
fn external_spends(stored: &[TransactionRecord]) -> BTreeMap<OutPoint, Txid> {
    stored
        .iter()
        .filter(|record| !settled(record))
        .flat_map(|record| {
            record
                .transaction
                .input
                .iter()
                .map(|input| (input.previous_output, record.txid))
        })
        .collect()
}

/// Where the rescan starts so the blocks of every coin in `released` are read again: the
/// height under the earliest one's block, by the records that made them (the wallet's or the
/// store's). `None` when none of their blocks is known.
fn rescan_from(released: &[OutPoint], records: &[&TransactionRecord]) -> Option<u32> {
    released
        .iter()
        .filter_map(|coin| {
            records
                .iter()
                .find(|record| record.txid == coin.txid)
                .and_then(|record| record.height())
        })
        .min()
        .map(|height| height.saturating_sub(1))
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use crate::chain::addresses::tests::{close_store, open_on, store_paths};
    use key_wallet::AccountType;
    use key_wallet::account::account_type::StandardAccountType;
    use key_wallet::dashcore::{
        BlockHash, CompactTarget, PubkeyHash, TxMerkleNode,
        address::Payload,
        block::{Block, Header, Version},
    };
    use key_wallet::dashcore::{ScriptBuf, Transaction, TxIn, TxOut, Witness};
    use key_wallet::managed_account::transaction_record::TransactionDirection;
    use key_wallet::transaction_checking::BlockInfo;
    use key_wallet::transaction_checking::transaction_router::TransactionType;
    use key_wallet_manager::WalletInterface;
    use std::collections::BTreeSet;

    fn txid(n: u8) -> Txid {
        Txid::from_byte_array([n; 32])
    }

    fn held(since: u64, own: bool) -> Held {
        Held { since, own }
    }

    /// The first sight kept stays (20 h, 25 h before), one new is now, one no longer
    /// unconfirmed goes, a later time never replaces an earlier one, `own` stays, and a
    /// special transaction is ours. Mutant: the file's time ignored (now for all) → red.
    #[test]
    fn the_first_sight_is_kept_and_a_settled_one_goes() {
        let now = 1_800_000_000;
        let before = BTreeMap::from([
            (txid(1), held(now - 20 * 3600, false)),
            (txid(2), held(now - 25 * 3600, false)),
            (txid(3), held(now - 60, false)),
            (txid(5), held(now - 30 * 3600, true)),
        ]);
        let unconfirmed = BTreeMap::from([
            (txid(1), false),
            (txid(2), false),
            (txid(4), false),
            (txid(5), false),
            (txid(6), true),
        ]);
        let kept = held_since_now(&before, &unconfirmed, now);
        assert_eq!(
            kept[&txid(1)],
            held(now - 20 * 3600, false),
            "20 h: 4 h are left"
        );
        assert_eq!(
            kept[&txid(2)],
            held(now - 25 * 3600, false),
            "25 h: expires at once"
        );
        assert_eq!(kept[&txid(4)], held(now, false), "new: now");
        assert_eq!(
            kept[&txid(5)],
            held(now - 30 * 3600, true),
            "ours stays ours"
        );
        assert_eq!(kept[&txid(6)], held(now, true), "an asset lock is ours");
        assert!(!kept.contains_key(&txid(3)), "settled or expired: gone");
    }

    /// The architect's condition 3: «our stuck spend is not taken off after 24 h»; one not
    /// ours goes at 24 h and not a second before. Mutant: our own not excluded → red.
    #[test]
    fn our_stuck_spend_is_not_taken_off_after_24_h() {
        let now = 1_800_000_000;
        let kept = BTreeMap::from([
            (txid(1), held(now - HELD_FOR, false)),
            (txid(2), held(now - HELD_FOR + 1, false)),
            (txid(3), held(now - 3 * HELD_FOR, true)),
        ]);
        assert_eq!(expired_at(&kept, now), vec![txid(1)]);
    }

    /// A file written before `own` (txid → seconds) still reads, as spends not ours; the new
    /// rows read back as written; a row that is not a txid is left out.
    #[test]
    fn held_since_reads_both_shapes() {
        let path = std::env::temp_dir()
            .join(format!("evolite-bug279-shapes-{}", std::process::id()))
            .join("held-since.json");
        let _ = std::fs::create_dir_all(path.parent().unwrap());
        let old = format!("{{\"{}\": 100, \"not a txid\": 5}}", txid(1));
        std::fs::write(&path, old).unwrap();
        assert_eq!(
            read_held_since(&path),
            BTreeMap::from([(txid(1), held(100, false))])
        );

        let new = BTreeMap::from([(txid(2), held(200, true)), (txid(3), held(300, false))]);
        save_held_since(&path, &new);
        assert_eq!(read_held_since(&path), new);
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    fn record(tx: Transaction, context: TransactionContext) -> TransactionRecord {
        TransactionRecord::new(
            tx,
            AccountType::Standard {
                index: 0,
                standard_account_type: StandardAccountType::BIP44Account,
            },
            context,
            TransactionType::Standard,
            TransactionDirection::Incoming,
            Vec::new(),
            Vec::new(),
            0,
        )
    }

    fn tx(spends: &[OutPoint], tag: u32) -> Transaction {
        Transaction {
            version: 2,
            lock_time: tag,
            input: spends
                .iter()
                .map(|outpoint| TxIn {
                    previous_output: *outpoint,
                    script_sig: ScriptBuf::new(),
                    sequence: u32::MAX,
                    witness: Witness::default(),
                })
                .collect(),
            output: vec![TxOut {
                value: 1_000,
                script_pubkey: ScriptBuf::new(),
            }],
            special_transaction_payload: None,
        }
    }

    fn in_block(height: u32) -> TransactionContext {
        TransactionContext::InBlock(BlockInfo::new(
            height,
            key_wallet::dashcore::BlockHash::from_byte_array([height as u8; 32]),
            0,
        ))
    }

    /// The architect's condition 1: the rescan starts under the earliest released coin's block,
    /// by the record that made it; a coin of no known block gives no start. Mutant: no rescan
    /// (`None` always) → red.
    #[test]
    fn the_rescan_starts_under_the_earliest_released_coins_block() {
        let early = record(tx(&[OutPoint::new(txid(9), 0)], 1), in_block(100));
        let late = record(tx(&[OutPoint::new(txid(9), 1)], 2), in_block(120));
        let pending = record(
            tx(&[OutPoint::new(txid(9), 2)], 3),
            TransactionContext::Mempool,
        );
        let records = [&late, &early, &pending];
        let coin = |r: &TransactionRecord| OutPoint::new(r.txid, 0);

        assert_eq!(
            rescan_from(&[coin(&late), coin(&early)], &records),
            Some(99)
        );
        assert_eq!(rescan_from(&[coin(&late)], &records), Some(119));
        assert_eq!(rescan_from(&[coin(&pending)], &records), None);
        assert_eq!(rescan_from(&[], &records), None);
    }

    /// The architect's condition 2: the store mirror's unsettled spends name who spent what, so
    /// the abandon follows a descendant the wallet does not hold; a settled one is not followed.
    #[test]
    fn the_stores_unsettled_spends_are_passed_to_the_abandon() {
        let stuck = record(
            tx(&[OutPoint::new(txid(9), 0)], 1),
            TransactionContext::Mempool,
        );
        let child = record(
            tx(&[OutPoint::new(stuck.txid, 0)], 2),
            TransactionContext::Mempool,
        );
        let mined = record(tx(&[OutPoint::new(txid(9), 1)], 3), in_block(50));
        let spends = external_spends(&[stuck.clone(), child.clone(), mined]);
        assert_eq!(
            spends,
            BTreeMap::from([
                (OutPoint::new(txid(9), 0), stuck.txid),
                (OutPoint::new(stuck.txid, 0), child.txid),
            ])
        );
    }

    const FUNDING_HEIGHT: u32 = 120;

    async fn observe_block(wallet: &PlatformWallet, block: &Block) {
        let id = wallet.wallet_id();
        let mut manager = wallet.wallet_manager().write().await;
        manager
            .process_block_for_wallets(
                block,
                block.block_hash(),
                FUNDING_HEIGHT,
                &BTreeSet::from([id]),
            )
            .await;
        manager.update_wallet_synced_height(&id, FUNDING_HEIGHT);
    }

    /// Two independent coins in one block. The ordinary wallet checker and SQLite
    /// adapter see the same outputs as they would during a filter scan.
    pub(in crate::spv::chain) async fn fund_wallet(wallet: &PlatformWallet) -> Block {
        let address =
            crate::convert::first_receive_address(&wallet.state().await.core_wallet).unwrap();
        let mut funding = tx(&[OutPoint::new(txid(17), 0)], 0);
        funding.output = vec![
            TxOut {
                value: 5_000_000,
                script_pubkey: address.script_pubkey()
            };
            2
        ];
        let mut block = Block {
            header: Header {
                version: Version::default(),
                prev_blockhash: BlockHash::all_zeros(),
                merkle_root: TxMerkleNode::all_zeros(),
                time: 1_790_000_120,
                bits: CompactTarget::from_consensus(0x1d00ffff),
                nonce: 0,
            },
            txdata: vec![funding],
        };
        block.header.merkle_root = block.compute_merkle_root().unwrap();
        observe_block(wallet, &block).await;
        block
    }

    fn spent_on_disk(paths: &ChainPaths, id: &WalletId, coin: OutPoint) -> bool {
        let db = store_read::open_read_only(&paths.store).unwrap();
        let key = bincode::serde::encode_to_vec(coin, bincode::config::standard()).unwrap();
        db.query_row(
            "SELECT spent FROM core_utxos WHERE wallet_id = ?1 AND outpoint = ?2",
            rusqlite::params![id.as_slice(), key],
            |row| row.get(0),
        )
        .unwrap()
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn expiry_rewinds_to_the_stored_funding_and_releases_only_the_foreign_spend() {
        let paths = store_paths("held-rescan", true);
        let (chain, wallet, _) = open_on(&paths).await;
        let id = wallet.wallet_id();
        let block = fund_wallet(&wallet).await;
        let funding = block.txdata[0].txid();
        let released = OutPoint::new(funding, 0);
        let protected = OutPoint::new(funding, 1);
        let spend = |coin| {
            let mut payment = tx(&[coin], 0);
            payment.output[0] = TxOut {
                value: 4_999_000,
                script_pubkey: Address::new(
                    crate::network::dash(),
                    Payload::PubkeyHash(PubkeyHash::from_byte_array([53; 20])),
                )
                .script_pubkey(),
            };
            payment
        };
        let observed = spend(released);
        let own = spend(protected);
        for payment in [&observed, &own] {
            let result = wallet
                .wallet_manager()
                .write()
                .await
                .process_mempool_transaction(payment, None)
                .await;
            assert!(result.is_relevant && result.is_outgoing);
        }
        chain.keep_held_since(&wallet).await;
        let mut clocks = read_held_since(&paths.held_since);
        assert_eq!(clocks.len(), 2);
        for payment in [&observed, &own] {
            let entry = clocks.get_mut(&payment.txid()).unwrap();
            assert!(!entry.own && entry.since > 1);
            entry.since = 1;
        }
        save_held_since(&paths.held_since, &clocks);
        chain.mark_own(own.txid());
        drop(wallet);
        chain.close_store_for_test().await;
        assert!(spent_on_disk(&paths, &id, released));
        assert!(spent_on_disk(&paths, &id, protected));

        // Look up the restored wallet without open_wallet: its automatic sweep
        // would run before we could check that only SQLite knows the parent height.
        let chain = Chain::default();
        chain.open_store_only(&paths).await.unwrap();
        let wallet = chain.wallet(&id).await.unwrap();
        {
            let mut manager = wallet.wallet_manager().write().await;
            manager.update_wallet_synced_height(&id, 200);
            let info = manager.get_wallet_info(&id).unwrap();
            assert_eq!(info.synced_height(), 200);
            assert_eq!(
                unconfirmed_txids(info).into_iter().collect::<BTreeSet<_>>(),
                BTreeSet::from([observed.txid(), own.txid()])
            );
            assert!(
                info.accounts()
                    .all_accounts()
                    .into_iter()
                    .all(|a| !a.transactions().contains_key(&funding))
            );
        }
        chain.keep_held_since(&wallet).await;
        {
            let state = wallet.state().await;
            assert_eq!(state.core_wallet.synced_height(), FUNDING_HEIGHT - 1);
            assert_eq!(unconfirmed_txids(&state.core_wallet), vec![own.txid()]);
        }
        // The next pass prunes the abandoned clock and must not rewind again.
        observe_block(&wallet, &block).await;
        chain.keep_held_since(&wallet).await;
        assert_eq!(
            read_held_since(&paths.held_since),
            BTreeMap::from([(own.txid(), held(1, true))])
        );
        {
            let state = wallet.state().await;
            assert_eq!(state.core_wallet.synced_height(), FUNDING_HEIGHT);
            let coins =
                crate::convert::payable_coins(&state.core_wallet, |_| false, &chain.collateral());
            assert_eq!(
                coins.iter().map(|u| u.outpoint).collect::<Vec<_>>(),
                vec![released]
            );
        }
        drop(wallet);
        chain.stop().await;
        let history = store_read::stored_history(&paths.store, &id).unwrap();
        assert_eq!(
            history.iter().map(|r| r.txid).collect::<BTreeSet<_>>(),
            BTreeSet::from([funding, own.txid()])
        );
        assert!(!spent_on_disk(&paths, &id, released));
        assert!(spent_on_disk(&paths, &id, protected));
        close_store(&chain, &paths).await;
    }
}

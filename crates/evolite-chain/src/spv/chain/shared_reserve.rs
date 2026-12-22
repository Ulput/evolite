//! Inputs already offered to a shared registration remain reserved across wallet openings.
//! A self-return voids the old signatures only when the exact inputs are known spent in a ChainLocked block.

use super::*;
use evolite_api::SharedError;
use key_wallet::dashcore::OutPoint;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

/// The file, beside `held-since.json`.
pub(super) const FILE: &str = "shared-reserve.json";

fn now_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or_default() // default-ok: a clock before 1970 only stamps the reservation 0
}

/// One reserved coin and the shared proposal it belongs to. A legacy entry has no session
/// and therefore cannot be claimed by a new proposal.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct Hold {
    since: u64,
    session: String,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum Stored {
    Legacy(u64),
    Held(Hold),
}

type Reservations = BTreeMap<OutPoint, Hold>;

pub(super) struct Reserve {
    path: PathBuf,
    coins: Mutex<Option<Reservations>>,
}

fn read(path: &std::path::Path) -> Result<Reservations, SharedError> {
    let bad = || SharedError::ReservationUnavailable;
    // A previous version could save an incomplete replacement after moving the damaged
    // file aside. Both must be reconciled before the replacement can be trusted.
    for entry in std::fs::read_dir(path.parent().ok_or_else(bad)?).map_err(|_| bad())? {
        if entry
            .map_err(|_| bad())?
            .file_name()
            .to_string_lossy()
            .starts_with("shared-reserve.json.unreadable-")
        {
            return Err(bad());
        }
    }
    let bytes = match evolite_local::json_file::read(path) {
        Ok(b) => b,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(BTreeMap::new()),
        Err(_) => return Err(bad()),
    };
    let stored: BTreeMap<OutPoint, Stored> = serde_json::from_slice(&bytes).map_err(|_| bad())?;
    Ok(stored
        .into_iter()
        .map(|(outpoint, entry)| {
            let hold = match entry {
                Stored::Legacy(since) => Hold {
                    since,
                    session: String::new(),
                },
                Stored::Held(hold) => hold,
            };
            (outpoint, hold)
        })
        .collect())
}

impl Reserve {
    fn at(path: PathBuf) -> Arc<Self> {
        use std::sync::{OnceLock, Weak};
        static FILES: OnceLock<Mutex<BTreeMap<PathBuf, Weak<Reserve>>>> = OnceLock::new();
        let mut files = FILES
            .get_or_init(Default::default)
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        files.retain(|_, r| r.strong_count() > 0);
        if let Some(r) = files.get(&path).and_then(Weak::upgrade) {
            return r;
        }
        let reserve = Arc::new(Self {
            path: path.clone(),
            coins: Mutex::new(None),
        });
        files.insert(path, Arc::downgrade(&reserve));
        reserve
    }

    fn reload(&self) -> Result<(), SharedError> {
        let mut coins = self.coins.lock().unwrap_or_else(|e| e.into_inner());
        match read(&self.path) {
            Ok(restored) => {
                *coins = Some(restored);
                Ok(())
            }
            Err(error) => {
                *coins = None;
                Err(error)
            }
        }
    }

    fn change(
        &self,
        apply: impl FnOnce(&mut Reservations) -> Result<(), SharedError>,
    ) -> Result<(), SharedError> {
        let mut lock = self.coins.lock().unwrap_or_else(|e| e.into_inner());
        let current = lock.as_mut().ok_or(SharedError::ReservationUnavailable)?;
        let mut next = current.clone();
        apply(&mut next)?;
        if *current != next {
            save(&self.path, &next)?;
            *current = next;
        }
        Ok(())
    }
}

fn save(path: &std::path::Path, reserved: &BTreeMap<OutPoint, Hold>) -> Result<(), SharedError> {
    let text: BTreeMap<String, Hold> = reserved
        .iter()
        .map(|(outpoint, hold)| (outpoint.to_string(), hold.clone()))
        .collect();
    evolite_local::json_file::save(path, &text).map_err(|_| SharedError::ReservationUnavailable)
}

/// The coin choice that declines: every reserved coin, all of it, to the wallet itself — a
/// collateral on purpose, since that is how the reserved coins are held.
fn decline_choice(coins: &BTreeSet<OutPoint>) -> evolite_api::CoinChoice {
    evolite_api::CoinChoice::Within {
        coins: coins.iter().map(ToString::to_string).collect(),
        all: true,
        allowed: coins.iter().map(ToString::to_string).collect(),
    }
}

/// All reserved coins to pay back to a newly derived address of this wallet.
/// `amount` is what they hold less the fee, as «Max» counts it
/// (`evolite_api::coin_plan::max_of`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Decline {
    pub coins: BTreeSet<OutPoint>,
    pub amount: u64,
}

fn exact_return(
    tx: &key_wallet::dashcore::Transaction,
    coins: &BTreeSet<OutPoint>,
    destination: &key_wallet::dashcore::ScriptBuf,
) -> bool {
    let spent: BTreeSet<_> = tx.input.iter().map(|input| input.previous_output).collect();
    !coins.is_empty()
        && tx.input.len() == coins.len()
        && &spent == coins
        && tx.output.len() == 1
        && &tx.output[0].script_pubkey == destination
}

impl Chain {
    pub(super) fn load_shared_reserve(
        &self,
        held_since: &std::path::Path,
    ) -> Result<(), SharedError> {
        let file = Reserve::at(held_since.with_file_name(FILE));
        let result = file.reload();
        *self
            .shared_reserve
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = Some(file);
        result
    }

    fn reserve_file(&self) -> Option<Arc<Reserve>> {
        self.shared_reserve
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    /// Check that no coin is already held by another proposal's session before signing.
    pub(super) fn check_shared_owner(
        &self,
        session: &str,
        coins: &BTreeSet<OutPoint>,
    ) -> Result<(), SharedError> {
        if session.is_empty() {
            return Err(SharedError::SessionMissing);
        }
        let Some(file) = self.reserve_file() else {
            return Ok(());
        };
        let lock = file.coins.lock().unwrap_or_else(|e| e.into_inner());
        let reserved = lock.as_ref().ok_or(SharedError::ReservationUnavailable)?;
        if coins.iter().any(|coin| {
            reserved
                .get(coin)
                .is_some_and(|hold| hold.session != session)
        }) {
            return Err(SharedError::CoinReservedElsewhere);
        }
        Ok(())
    }

    /// Reserve `coins` for the proposal identified by `session`. Coins already held by another
    /// proposal are refused without reserving any of the new set.
    pub fn reserve_shared(
        &self,
        session: &str,
        coins: &BTreeSet<OutPoint>,
    ) -> Result<(), SharedError> {
        if session.is_empty() {
            return Err(SharedError::SessionMissing);
        }
        self.reserve_file()
            .ok_or(SharedError::WalletNotReady)?
            .change(|reserved| {
                if coins.iter().any(|coin| {
                    reserved
                        .get(coin)
                        .is_some_and(|hold| hold.session != session)
                }) {
                    return Err(SharedError::CoinReservedElsewhere);
                }
                let now = now_secs();
                for coin in coins {
                    reserved.entry(*coin).or_insert_with(|| Hold {
                        since: now,
                        session: session.to_owned(),
                    });
                }
                Ok(())
            })
    }

    pub(super) fn shared_reserved(&self) -> Option<BTreeSet<OutPoint>> {
        let Some(file) = self.reserve_file() else {
            return Some(BTreeSet::new());
        };
        file.coins
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
            .map(|coins| coins.keys().copied().collect())
    }

    /// The currently reserved shared-registration outpoints, when the reserve file is readable.
    pub fn shared_reserved_coins(&self) -> Option<BTreeSet<OutPoint>> {
        self.shared_reserved()
    }

    pub(super) fn reconcile_shared(
        &self,
        records: &[key_wallet::managed_account::transaction_record::TransactionRecord],
    ) -> Result<(), SharedError> {
        let Some(file) = self.reserve_file() else {
            return Ok(());
        };
        file.change(|reserved| {
            if reserved.is_empty() {
                return Ok(());
            }
            for record in records.iter().filter(|r| r.context.is_chain_locked()) {
                let tx = &record.transaction;
                // The store decodes the txid separately. Check it before trusting any
                // input, but only hash transactions that could release a reservation.
                let spends_reserved = tx
                    .input
                    .iter()
                    .any(|i| reserved.contains_key(&i.previous_output));
                if !spends_reserved || tx.txid() != record.txid {
                    continue;
                }
                for input in &tx.input {
                    reserved.remove(&input.previous_output);
                }
            }
            Ok(())
        })
    }

    /// Decline the listed placed reservations: every coin must still be in the reserve, and the
    /// whole set returns to a freshly derived address of this wallet. Nothing is sent when the
    /// reserve is unreadable or the set includes an unprotected coin.
    pub async fn decline_shared_reserved(
        &self,
        wallet: &PlatformWallet,
        keys: &key_wallet::Wallet,
        coins: &BTreeSet<OutPoint>,
        fees: (Option<u64>, Option<u64>),
    ) -> Result<Paid, SharedError> {
        let (signed, recipient) = self
            .decline_shared_reserved_checked(wallet, keys, coins, fees)
            .await?;
        self.relay_payment(wallet, &[recipient], signed, fees.1)
            .await
            .map_err(|_| SharedError::Internal)
    }

    /// Check and build the self-return of the reserved coins, before anything is relayed.
    pub(super) async fn decline_shared_reserved_checked(
        &self,
        wallet: &PlatformWallet,
        keys: &key_wallet::Wallet,
        coins: &BTreeSet<OutPoint>,
        fees: (Option<u64>, Option<u64>),
    ) -> Result<(platform_wallet::SignedCoreTransaction, Recipient), SharedError> {
        if coins.is_empty() {
            return Err(SharedError::NoReservedCoins);
        }
        let reserved = self
            .shared_reserved()
            .ok_or(SharedError::ReservationUnavailable)?;
        if !coins.is_subset(&reserved) {
            return Err(SharedError::CoinsNotReserved);
        }
        let state = wallet.state().await;
        let total = coins.iter().try_fold(0u64, |sum, outpoint| {
            let value = crate::shared_inputs::own_coin_value(&state.core_wallet, outpoint)
                .ok_or(SharedError::ReservedCoinUnavailable)?;
            sum.checked_add(value).ok_or(SharedError::AmountOutOfRange)
        })?;
        drop(state);
        use key_wallet::wallet::managed_wallet_info::fee::{FeeRate, estimate_tx_size};
        let rate = FeeRate::new(fees.0.unwrap_or(evolite_api::fee_choice::NORMAL));
        let fee = rate.calculate_fee(estimate_tx_size(coins.len(), 1, false));
        let amount = total
            .checked_sub(fee)
            .ok_or(SharedError::InsufficientCoins)?;
        let decline = Decline {
            coins: coins.clone(),
            amount,
        };
        self.decline_shared_checked(wallet, keys, &decline, fees)
            .await
    }

    /// The wallet derives the sole recipient itself. Relay or a lost response leaves the
    /// reservation in place until the wallet records the exact input spent in a ChainLocked block.
    pub async fn decline_shared(
        &self,
        wallet: &PlatformWallet,
        keys: &key_wallet::Wallet,
        decline: &Decline,
        fees: (Option<u64>, Option<u64>),
    ) -> Result<Paid, SharedError> {
        let (signed, recipient) = self
            .decline_shared_checked(wallet, keys, decline, fees)
            .await?;
        self.relay_payment(wallet, &[recipient], signed, fees.1)
            .await
            .map_err(|_| SharedError::Internal)
    }

    /// Build and sign the self-return transaction, checking that it spends exactly the reserved
    /// inputs into one output to the derived address before it can be relayed.
    pub(super) async fn decline_shared_checked(
        &self,
        wallet: &PlatformWallet,
        keys: &key_wallet::Wallet,
        decline: &Decline,
        fees: (Option<u64>, Option<u64>),
    ) -> Result<(platform_wallet::SignedCoreTransaction, Recipient), SharedError> {
        let collateral = self
            .collateral()
            .for_self_return(&decline.coins)
            .map_err(|_| SharedError::CoinsNotReserved)?;
        let to = self
            .own_change_address(wallet)
            .await
            .map_err(|_| SharedError::BuildFailed)?
            .parse::<key_wallet::dashcore::Address<key_wallet::dashcore::address::NetworkUnchecked>>()
            .map_err(|_| SharedError::MalformedAddress("change"))?
            .require_network(crate::network::dash())
            .map_err(|_| SharedError::WrongNetwork)?;
        let recipient = Recipient {
            to,
            amount: decline.amount,
            all: true,
        };
        let choice = decline_choice(&decline.coins);
        let signed = self
            .fund_with_collateral(
                wallet,
                keys,
                std::slice::from_ref(&recipient),
                Some(&choice),
                fees.0,
                collateral,
            )
            .await
            .map_err(|_| SharedError::BuildFailed)?;
        if !exact_return(
            signed.transaction(),
            &decline.coins,
            &recipient.to.script_pubkey(),
        ) {
            wallet.core().abandon_transaction(&signed).await;
            return Err(SharedError::DeclineFailed);
        }
        Ok((signed, recipient))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use key_wallet::managed_account::transaction_record::TransactionRecord;

    fn coin(n: u8) -> OutPoint {
        OutPoint::new(
            key_wallet::dashcore::Txid::from_byte_array([n; 32]),
            n.into(),
        )
    }

    fn chain_in(name: &str) -> (Chain, std::path::PathBuf) {
        let dir = std::env::temp_dir().join(format!("evolite-f71-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let chain = Chain::default();
        chain
            .load_shared_reserve(&dir.join("held-since.json"))
            .unwrap();
        (chain, dir)
    }

    fn locked_spend(point: OutPoint) -> TransactionRecord {
        use key_wallet::dashcore::{BlockHash, ScriptBuf, Transaction, TxIn, TxOut};
        use key_wallet::transaction_checking::{BlockInfo, TransactionContext};
        TransactionRecord::new(
            Transaction {
                version: 2,
                lock_time: 0,
                input: vec![TxIn {
                    previous_output: point,
                    ..Default::default()
                }],
                output: vec![TxOut {
                    value: 30_000_042_000,
                    script_pubkey: ScriptBuf::from_bytes(vec![0x51]),
                }],
                special_transaction_payload: None,
            },
            key_wallet::account::AccountType::ProviderOwnerKeys,
            TransactionContext::InChainLockedBlock(BlockInfo::new(
                120,
                BlockHash::from_byte_array([3; 32]),
                1_700_000_000,
            )),
            key_wallet::transaction_checking::transaction_router::TransactionType::Standard,
            key_wallet::managed_account::transaction_record::TransactionDirection::Outgoing,
            vec![],
            vec![],
            0,
        )
    }

    fn two_sessions(name: &str) -> (Chain, PathBuf) {
        let (chain, dir) = chain_in(name);
        chain
            .reserve_shared("sibling", &BTreeSet::from([coin(0)]))
            .unwrap();
        chain
            .reserve_shared("participant", &BTreeSet::from([coin(1)]))
            .unwrap();
        drop(chain);
        let reopened = Chain::default();
        reopened
            .load_shared_reserve(&dir.join("held-since.json"))
            .unwrap();
        assert_eq!(
            reopened.shared_reserved(),
            Some(BTreeSet::from([coin(0), coin(1)]))
        );
        (reopened, dir)
    }

    #[test]
    fn mismatched_history_identity_cannot_release_an_input() {
        let (chain, dir) = two_sessions("mismatched-txid");
        let path = dir.join(FILE);
        let original = std::fs::read(&path).unwrap();
        let spend = locked_spend(coin(1));
        let mut bad = spend.clone();
        bad.txid = coin(2).txid;
        assert_ne!(bad.txid, bad.transaction.txid());
        chain.set_stored_history(Arc::new(vec![bad]));
        assert_eq!(
            chain.shared_reserved(),
            Some(BTreeSet::from([coin(0), coin(1)]))
        );
        assert_eq!(std::fs::read(&path).unwrap(), original);
        assert!(
            chain
                .collateral()
                .allowing([coin(1)])
                .guards_outpoint(&coin(1), 1)
        );

        // The same spend with its original identity releases only its own input.
        assert_eq!(spend.txid, spend.transaction.txid());
        chain.set_stored_history(Arc::new(vec![spend]));
        assert_eq!(chain.shared_reserved(), Some(BTreeSet::from([coin(0)])));
        assert!(!chain.collateral().reserved(&coin(1)));
        assert!(chain.collateral().reserved(&coin(0)));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn stored_history_releases_only_the_input_of_a_matching_transaction() {
        let (chain, dir) = two_sessions("stored-txid");
        let path = dir.join(FILE);
        let mut expected = read(&path).unwrap();
        assert_eq!(expected.remove(&coin(1)).unwrap().session, "participant");
        assert_eq!(expected[&coin(0)].session, "sibling");

        let db = dir.join("platform-wallet.db");
        let wallet: WalletId = [7; 32];
        let conn = rusqlite::Connection::open(&db).unwrap();
        conn.execute_batch(
            "CREATE TABLE core_transactions (wallet_id BLOB, txid BLOB, record_blob BLOB);",
        )
        .unwrap();
        let mut bad = locked_spend(coin(0));
        bad.txid = coin(2).txid;
        for record in [bad, locked_spend(coin(1))] {
            conn.execute(
                "INSERT INTO core_transactions VALUES (?1, ?2, ?3)",
                rusqlite::params![
                    wallet.as_slice(),
                    record.txid.to_byte_array().as_slice(),
                    bincode::serde::encode_to_vec(&record, bincode::config::standard()).unwrap()
                ],
            )
            .unwrap();
        }
        drop(conn);
        let mut records = stored_history(&db, &wallet).unwrap();
        assert_eq!(records.len(), 2);
        assert!(records.iter().all(|r| r.context.is_chain_locked()));
        // Put the bad row first regardless of SQLite's row order. It must not
        // prevent the later, consistent spend from being reconciled.
        records.sort_by_key(|r| r.txid == r.transaction.txid());
        assert_ne!(records[0].txid, records[0].transaction.txid());
        assert_eq!(records[0].transaction.input[0].previous_output, coin(0));
        assert_eq!(records[1].txid, records[1].transaction.txid());
        assert_eq!(records[1].transaction.input[0].previous_output, coin(1));
        chain.set_stored_history(Arc::new(records));
        drop(chain);
        assert_eq!(read(&path).unwrap(), expected);
        let reopened = Chain::default();
        reopened
            .load_shared_reserve(&dir.join("held-since.json"))
            .unwrap();
        assert_eq!(reopened.shared_reserved(), Some(BTreeSet::from([coin(0)])));
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// A coin reserved for a shared registration is held as a collateral —
    /// no payment takes it — and the reservation outlives a restart (read back when the store
    /// opens); released, it is a plain coin again. Mutants: `collateral` without the reserved
    /// coins, or the reservation kept in memory only — red.
    #[test]
    fn a_coin_reserved_for_a_shared_masternode_is_held_across_a_restart() {
        let (chain, dir) = chain_in("hold");
        let coins = BTreeSet::from([coin(1), coin(2)]);
        chain.reserve_shared("proposal-a", &coins).unwrap();
        let held = |c: &Chain, o: &OutPoint| c.collateral().holds(o, 1);
        assert!(held(&chain, &coin(1)) && held(&chain, &coin(2)));
        assert!(!held(&chain, &coin(3)));

        let again = Chain::default();
        again
            .load_shared_reserve(&dir.join("held-since.json"))
            .unwrap();
        assert_eq!(
            again.shared_reserved(),
            Some(coins.clone()),
            "after a restart"
        );
        assert!(held(&again, &coin(2)));

        use key_wallet::transaction_checking::{BlockInfo, TransactionContext};
        let spend = key_wallet::dashcore::Transaction {
            version: 2,
            lock_time: 0,
            input: vec![key_wallet::dashcore::TxIn {
                previous_output: coin(1),
                ..Default::default()
            }],
            output: vec![],
            special_transaction_payload: None,
        };
        let mut record = key_wallet::managed_account::transaction_record::TransactionRecord::new(
            spend,
            key_wallet::account::AccountType::ProviderOwnerKeys,
            TransactionContext::Mempool,
            key_wallet::transaction_checking::transaction_router::TransactionType::Standard,
            key_wallet::managed_account::transaction_record::TransactionDirection::Outgoing,
            vec![],
            vec![],
            0,
        );
        again.set_stored_history(Arc::new(vec![record.clone()]));
        assert_eq!(again.shared_reserved(), Some(coins));
        record.context = TransactionContext::InBlock(BlockInfo::new(
            100,
            key_wallet::dashcore::BlockHash::from_byte_array([2; 32]),
            123,
        ));
        again.set_stored_history(Arc::new(vec![record.clone()]));
        assert!(held(&again, &coin(1)), "block can still roll back");
        again.set_stored_history(Arc::new(vec![]));
        let reopened = Chain::default();
        reopened
            .load_shared_reserve(&dir.join("held-since.json"))
            .unwrap();
        assert!(held(&reopened, &coin(1)), "restart after a reorg");
        record.context =
            TransactionContext::InChainLockedBlock(*record.context.block_info().unwrap());
        again.set_stored_history(Arc::new(vec![record]));
        assert!(!held(&again, &coin(1)) && held(&again, &coin(2)));
        let third = Chain::default();
        third
            .load_shared_reserve(&dir.join("held-since.json"))
            .unwrap();
        assert_eq!(third.shared_reserved(), Some(BTreeSet::from([coin(2)])));
        let _ = std::fs::remove_dir_all(dir);
    }

    /// A coin held by one shared proposal cannot be claimed by another; a legacy reservation
    /// without a session is treated as another proposal's hold.
    #[test]
    fn a_coin_reserved_for_one_proposal_is_refused_to_another() {
        let (chain, dir) = chain_in("foreign");
        let coins = BTreeSet::from([coin(1), coin(2)]);
        chain.reserve_shared("proposal-a", &coins).unwrap();
        chain
            .reserve_shared("proposal-a", &BTreeSet::from([coin(2)]))
            .unwrap();
        let err = chain
            .reserve_shared("proposal-b", &BTreeSet::from([coin(2), coin(3)]))
            .unwrap_err();
        assert_eq!(err, SharedError::CoinReservedElsewhere);
        assert_eq!(chain.shared_reserved(), Some(coins.clone()));
        assert!(chain.check_shared_owner("proposal-a", &coins).is_ok());
        assert!(
            chain
                .check_shared_owner("proposal-b", &BTreeSet::from([coin(1)]))
                .is_err()
        );
        assert!(
            chain
                .check_shared_owner("proposal-b", &BTreeSet::from([coin(3)]))
                .is_ok()
        );

        let primary = dir.join(FILE);
        let legacy = format!(r#"{{"{}":123}}"#, coin(4));
        std::fs::write(&primary, legacy).unwrap();
        let reopened = Chain::default();
        reopened
            .load_shared_reserve(&dir.join("held-since.json"))
            .unwrap();
        assert_eq!(reopened.shared_reserved(), Some(BTreeSet::from([coin(4)])));
        assert!(
            reopened
                .reserve_shared("proposal-a", &BTreeSet::from([coin(4)]))
                .is_err()
        );
        assert!(
            reopened
                .check_shared_owner("proposal-a", &BTreeSet::from([coin(4)]))
                .is_err()
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    /// A reservation that cannot be saved is refused and holds nothing: lost at a restart, it
    /// would let the coins go. Mutant: memory changed before the save - red.
    #[test]
    fn a_reservation_not_saved_is_refused() {
        let chain = Chain::default();
        assert!(
            chain
                .reserve_shared("proposal-a", &BTreeSet::from([coin(1)]))
                .is_err(),
            "no store"
        );
        let (chain, dir) = chain_in("refused");
        // The file's place taken by a folder: the save fails.
        std::fs::create_dir_all(dir.join(FILE)).unwrap();
        assert!(
            chain
                .reserve_shared("proposal-a", &BTreeSet::from([coin(1)]))
                .is_err()
        );
        assert_eq!(chain.shared_reserved(), Some(BTreeSet::new()));
        let _ = std::fs::remove_dir_all(dir);
    }

    /// «Decline» pays every reserved coin back, all of it, taken on purpose (the reserved coins
    /// are held as collaterals); only reserved coins are declined.
    #[test]
    fn decline_takes_the_reserved_coins_whole_on_purpose() {
        let coins = BTreeSet::from([coin(1), coin(2)]);
        let choice = decline_choice(&coins);
        assert!(choice.all());
        assert_eq!(
            choice.allowed(),
            &coins.iter().map(ToString::to_string).collect()
        );
        let mut chosen = choice.outpoints().to_vec();
        chosen.sort();
        assert_eq!(chosen, vec![coin(1).to_string(), coin(2).to_string()]);
        let reserved = BTreeSet::from([coin(1), coin(2), coin(3)]);
        let held = crate::convert::Collateral::default().with_reserve(Some(reserved));
        let ordinary = crate::convert::collateral_for(held.clone(), Some(&choice));
        assert!(ordinary.guards_outpoint(&coin(1), 1000));
        assert!(held.clone().for_self_return(&BTreeSet::new()).is_err());
        assert!(
            held.clone()
                .for_self_return(&BTreeSet::from([coin(4)]))
                .is_err()
        );
        let declining =
            crate::convert::collateral_for(held.for_self_return(&coins).unwrap(), Some(&choice));
        assert!(!declining.guards_outpoint(&coin(1), 1000));
        assert!(declining.guards_outpoint(&coin(3), 1000));
    }

    #[test]
    fn only_a_return_to_the_derived_address_with_all_reserved_inputs_can_relay() {
        use key_wallet::dashcore::{ScriptBuf, Transaction, TxIn, TxOut};
        let destination = ScriptBuf::from_bytes(vec![0x51]);
        let coins = BTreeSet::from([coin(1), coin(2)]);
        let mut tx = Transaction {
            version: 2,
            lock_time: 0,
            input: coins
                .iter()
                .map(|o| TxIn {
                    previous_output: *o,
                    ..Default::default()
                })
                .collect(),
            output: vec![TxOut {
                value: 1000,
                script_pubkey: destination.clone(),
            }],
            special_transaction_payload: None,
        };
        assert!(exact_return(&tx, &coins, &destination));
        assert!(!exact_return(&tx, &coins, &ScriptBuf::new()));
        tx.input[0].previous_output = coin(2);
        assert!(!exact_return(&tx, &coins, &destination));
    }

    #[test]
    fn unreadable_reservations_fail_closed_across_opens() {
        let (chain, dir) = chain_in("corrupt");
        let primary = dir.join(FILE);
        let held = dir.join("held-since.json");
        for bad in [b"broken".as_slice(), br#"{"bad-outpoint":5}"#] {
            std::fs::write(&primary, bad).unwrap();
            let reopened = Chain::default();
            assert!(reopened.load_shared_reserve(&held).is_err());
            assert!(
                reopened
                    .reserve_shared("proposal-a", &BTreeSet::from([coin(1)]))
                    .is_err()
            );
            for view in [&chain, &reopened] {
                assert!(
                    view.collateral()
                        .allowing([coin(1)])
                        .guards_outpoint(&coin(1), 10)
                );
            }
            assert_eq!(std::fs::read(&primary).unwrap(), bad);
        }
        std::fs::rename(&primary, dir.join("shared-reserve.json.unreadable-1")).unwrap();
        assert!(chain.load_shared_reserve(&held).is_err());
        std::fs::write(&primary, b"{}").unwrap();
        assert!(chain.load_shared_reserve(&held).is_err());
        assert_eq!(std::fs::read(&primary).unwrap(), b"{}");
        assert!(chain.collateral().guards_outpoint(&coin(1), 10));
        std::fs::rename(
            dir.join("shared-reserve.json.unreadable-1"),
            dir.join("reviewed-original"),
        )
        .unwrap();
        chain.load_shared_reserve(&held).unwrap();
        assert!(!chain.collateral().guards_outpoint(&coin(1), 10));
        let _ = std::fs::remove_dir_all(dir);
    }
}

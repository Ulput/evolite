//! «Broadcast again» — the same signed bytes of a stuck payment of this wallet sent to
//! the nodes once more. Nothing is signed or spent anew: the txid is the same, so no second
//! payment can come of it. dash-spv already does this every 10 minutes while evolite runs; the
//! button is mostly for after a restart.

use key_wallet::dashcore::{Transaction, Txid};
use key_wallet::managed_account::transaction_record::TransactionRecord;

use crate::convert::resendable;

use super::Chain;

/// Why a payment was not broadcast again.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RebroadcastError {
    /// No Core node is connected: nothing is tried.
    NoPeers,
    /// The wallet keeps no such transaction (its store was cleared, or it was abandoned — an
    /// abandoned one has no record left).
    NotFound,
    /// Not one that is broadcast again: incoming, an asset lock, a withdrawal, a mixing round.
    NotOurs,
    /// Another transaction of the wallet spends one of its coins: it was replaced.
    Replaced,
    /// It is in a block already (review, Could 1): a frame with an older snapshot asked.
    Confirmed,
    /// The nodes refused it; the error's text, for the journal's kind only.
    Failed(String),
}

/// Whether another transaction of `all` spends one of `record`'s coins — then `record`
/// was replaced, and broadcasting it again would be a double spend the network refuses.
pub fn replaced(record: &TransactionRecord, all: &[&TransactionRecord]) -> bool {
    let txid = record.transaction.txid();
    let inputs: std::collections::HashSet<_> = record
        .transaction
        .input
        .iter()
        .map(|i| i.previous_output)
        .collect();
    all.iter()
        .filter(|r| r.transaction.txid() != txid)
        .flat_map(|r| r.transaction.input.iter())
        .any(|i| inputs.contains(&i.previous_output))
}

impl Chain {
    /// Sends the transaction `txid` of `wallet` to the nodes again, as it was signed.
    /// Accepted and «not sure» are one for the person: broadcast (the architect, answer 4).
    pub async fn rebroadcast(
        &self,
        wallet: &platform_wallet::PlatformWallet,
        txid: &str,
    ) -> Result<(), RebroadcastError> {
        self.rebroadcast_with(wallet, txid, async |tx| {
            wallet.core().broadcast_transaction(tx).await
        })
        .await
    }

    async fn rebroadcast_with(
        &self,
        wallet: &platform_wallet::PlatformWallet,
        txid: &str,
        send: impl AsyncFnOnce(&Transaction) -> Result<Txid, platform_wallet::PlatformWalletError>,
    ) -> Result<(), RebroadcastError> {
        use key_wallet::wallet::managed_wallet_info::wallet_info_interface::WalletInfoInterface;
        if self.status().peers == 0 {
            return Err(RebroadcastError::NoPeers);
        }
        let transaction = {
            let state = wallet.state().await;
            let accounts = state.core_wallet.accounts();
            let all: Vec<&TransactionRecord> = accounts
                .all_accounts()
                .into_iter()
                .flat_map(|a| a.transactions().values())
                .collect();
            let record = all
                .iter()
                .find(|r| r.transaction.txid().to_string() == txid)
                .ok_or(RebroadcastError::NotFound)?;
            // Confirmed first: it is said as such, not as «not one to broadcast again».
            if crate::convert::confirmed(record) {
                return Err(RebroadcastError::Confirmed);
            }
            if !resendable(record) {
                return Err(RebroadcastError::NotOurs);
            }
            if replaced(record, &all) {
                return Err(RebroadcastError::Replaced);
            }
            record.transaction.clone()
        };
        match send(&transaction).await {
            Ok(_)
            | Err(platform_wallet::PlatformWalletError::TransactionBroadcastUnconfirmed(_)) => {
                Ok(())
            }
            Err(e) => Err(RebroadcastError::Failed(e.to_string())),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chain::addresses::tests::{close_store, open_on, store_paths};
    use crate::chain::held_spends::tests::fund_wallet;
    use key_wallet::AccountType;
    use key_wallet::account::ManagedAccountTrait;
    use key_wallet::account::account_type::StandardAccountType;
    use key_wallet::dashcore::{Address, PubkeyHash, address::Payload, consensus};
    use key_wallet::managed_account::transaction_record::TransactionDirection;
    use key_wallet::transaction_checking::TransactionContext;
    use key_wallet::transaction_checking::transaction_router::TransactionType;
    use key_wallet_manager::WalletInterface;
    use platform_wallet::PlatformWalletError;

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn only_an_eligible_payment_reaches_the_sender_with_its_original_signature() {
        let paths = store_paths("rebroadcast-bytes", true);
        let (chain, wallet, keys) = open_on(&paths).await;
        let funding = fund_wallet(&wallet).await;
        let to = Address::new(
            crate::network::dash(),
            Payload::PubkeyHash(PubkeyHash::from_byte_array([73; 20])),
        );
        let signed = chain
            .funded_payment(&wallet, &keys, &to, 1_000_000, None, None)
            .await
            .unwrap();
        let payment = signed.transaction().clone();
        assert!(!payment.input[0].script_sig.is_empty());
        let original = consensus::serialize(&payment);
        let id = payment.txid();
        // Keep only the wallet's observation, not the builder's reservation.
        wallet.core().abandon_transaction(&signed).await;
        let mut incoming = funding.txdata[0].clone();
        incoming.input[0].previous_output.vout += 1;
        {
            let mut manager = wallet.wallet_manager().write().await;
            let sent = manager.process_mempool_transaction(&payment, None).await;
            assert!(sent.is_relevant && sent.is_outgoing);
            let received = manager.process_mempool_transaction(&incoming, None).await;
            assert!(received.is_relevant && !received.is_outgoing);
        }

        let reject = async |asked: Txid, expected: RebroadcastError| {
            let result = chain
                .rebroadcast_with(&wallet, &asked.to_string(), async |_| {
                    panic!("an ineligible payment reached the sender")
                })
                .await;
            assert_eq!(result, Err(expected));
        };
        chain.set_status(|s| s.peers = 0);
        reject(id, RebroadcastError::NoPeers).await;
        chain.set_status(|s| s.peers = 1);
        reject(Txid::from_byte_array([93; 32]), RebroadcastError::NotFound).await;
        // The funding is incoming too. Confirmation takes precedence.
        reject(funding.txdata[0].txid(), RebroadcastError::Confirmed).await;
        reject(incoming.txid(), RebroadcastError::NotOurs).await;

        let failure = PlatformWalletError::TransactionBroadcast("refused".into());
        let reason = failure.to_string();
        for (reply, expected) in [
            (Err(failure), Err(RebroadcastError::Failed(reason))),
            (Ok(id), Ok(())),
            (
                Err(PlatformWalletError::TransactionBroadcastUnconfirmed(
                    "no acknowledgement".into(),
                )),
                Ok(()),
            ),
        ] {
            let mut calls = Vec::new();
            let result = chain
                .rebroadcast_with(&wallet, &id.to_string(), async |tx| {
                    calls.push(consensus::serialize(tx));
                    reply
                })
                .await;
            assert_eq!(calls.as_slice(), std::slice::from_ref(&original));
            assert_eq!(result, expected);
        }

        // A conflicting record in another account must also veto the send.
        let mut conflict = payment;
        conflict.lock_time ^= 1;
        let account = AccountType::Standard {
            index: 0,
            standard_account_type: StandardAccountType::BIP32Account,
        };
        let other = TransactionRecord::new(
            conflict,
            account,
            TransactionContext::Mempool,
            TransactionType::Standard,
            TransactionDirection::Outgoing,
            vec![],
            vec![],
            0,
        );
        wallet
            .state_mut()
            .await
            .core_wallet
            .accounts
            .funds_account_mut(&account)
            .unwrap()
            .transactions_mut()
            .insert(other.txid, other);
        reject(id, RebroadcastError::Replaced).await;
        drop(wallet);
        close_store(&chain, &paths).await;
    }
}

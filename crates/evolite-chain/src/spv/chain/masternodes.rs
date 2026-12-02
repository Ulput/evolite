//! FEAT-0070: the wallet's masternodes, view only. platform-wallet aggregates provider special
//! transactions into masternodes (`aggregate_masternodes`), but its own query reads only the
//! records in memory, which are empty after a restart: here the store's records join this run's.
//! The status is the checked masternode list's (SPV), never a server's: a light client sees no
//! PoSe score and no payment queue, only valid or not.

use std::collections::{BTreeMap, HashMap, HashSet};

use dashcore::Transaction;
use evolite_api::{Masternode, MasternodeKind, MasternodeStatus};
use key_wallet::managed_account::transaction_record::TransactionRecord;
use platform_wallet::PlatformWallet;
use platform_wallet::masternode::{
    ListMembership, MasternodeListSummary, MasternodeRecord, MasternodeStatus as Listed,
    aggregate_masternodes,
};

use super::Chain;

/// A provider transaction, keyed by txid: `(height, position in its block, transaction)`.
type ProviderTxs = BTreeMap<dashcore::Txid, (u32, u32, Transaction)>;

/// The provider special transactions among `records` (both this run's and the store's), each
/// once.
fn provider_txs<'a>(records: impl Iterator<Item = &'a TransactionRecord>) -> ProviderTxs {
    let mut txs = ProviderTxs::new();
    for r in records {
        if r.transaction.special_transaction_payload.is_none() {
            continue;
        }
        let block = r.context.block_info();
        txs.entry(r.txid).or_insert_with(|| {
            (
                block.map_or(0, |b| b.height()),
                block.and_then(|b| b.position()).unwrap_or(0),
                r.transaction.clone(),
            )
        });
    }
    txs
}

/// The membership of `pro_tx` in the checked list: `None` — the list is not loaded yet.
fn membership(list: Option<&HashMap<[u8; 32], bool>>, pro_tx: &[u8; 32]) -> ListMembership {
    match list {
        None => ListMembership::ListUnavailable,
        Some(list) => match list.get(pro_tx) {
            Some(true) => ListMembership::ValidEntry,
            Some(false) => ListMembership::InvalidEntry,
            None => ListMembership::Absent,
        },
    }
}

/// What the interface says of a node's state. Absent from the list is «Retired» only when the
/// list (`list_height`) is as high as the registration; below it, or with the list's height
/// unknown, the node is «Pending» — a registration the list has not reached yet keeps its
/// collateral protected (r1 Must).
fn status_of(record: &MasternodeRecord, list_height: Option<u32>) -> MasternodeStatus {
    match record.status {
        Listed::Active => MasternodeStatus::Active,
        Listed::Inactive if record.revoked => MasternodeStatus::Revoked,
        Listed::Inactive => MasternodeStatus::PoseBanned,
        Listed::Retired
            if record.has_registration
                && list_height.is_none_or(|h| h < record.registration_height) =>
        {
            MasternodeStatus::Pending
        }
        Listed::Retired => MasternodeStatus::Retired,
        Listed::Unknown => MasternodeStatus::Unknown,
    }
}

/// A proTxHash or txid in wire order, as explorers show it (reversed hex).
fn display_hex(wire: &[u8; 32]) -> String {
    wire.iter().rev().map(|b| format!("{b:02x}")).collect()
}

/// The last coinbase reward to `payout` among `records`: when (block time) and how much.
fn last_reward<'a>(
    records: impl Iterator<Item = &'a TransactionRecord>,
    payout: &[u8],
) -> Option<(evolite_api::Timestamp, evolite_api::Duffs)> {
    let mut seen = HashSet::new();
    records
        .filter(|r| r.transaction.is_coin_base() && seen.insert(r.txid))
        .filter_map(|r| {
            let paid: u64 = r
                .transaction
                .output
                .iter()
                .filter(|o| o.script_pubkey.as_bytes() == payout)
                .map(|o| o.value)
                .sum();
            let block = r.context.block_info()?;
            (paid > 0).then(|| {
                (
                    block.timestamp() as evolite_api::Timestamp,
                    paid as evolite_api::Duffs,
                )
            })
        })
        .max_by_key(|(at, _)| *at)
}

/// The wallet's masternodes from its provider transactions (`txs`), the checked list (`list`,
/// `None` before it is loaded: every status «Unknown») and its voting keys (`voting`, hash160):
/// a node in the list voted for by one of them, with no registration of ours, is shown as
/// «voting only». `history`: for each node's last reward.
pub fn masternodes_of(
    txs: &ProviderTxs,
    list: Option<&[MasternodeListSummary]>,
    list_height: Option<u32>,
    voting: &HashSet<[u8; 20]>,
    history: &[&TransactionRecord],
    network: dashcore::Network,
) -> Vec<Masternode> {
    let valid: Option<HashMap<[u8; 32], bool>> =
        list.map(|l| l.iter().map(|s| (s.pro_tx_hash, s.is_valid)).collect());
    let records = aggregate_masternodes(txs.values().map(|(h, p, tx)| (*h, *p, tx)), |pro_tx| {
        membership(valid.as_ref(), pro_tx)
    });
    let mut shown: Vec<Masternode> = records
        .iter()
        .map(|r| {
            let payout = r.payout_script.as_deref();
            Masternode {
                pro_tx: display_hex(&r.pro_tx_hash),
                kind: if r.is_evonode {
                    MasternodeKind::Evonode
                } else {
                    MasternodeKind::Regular
                },
                service: r.service_address.clone(),
                status: status_of(r, list_height),
                payout: payout.and_then(|script| {
                    dashcore::Address::from_script(
                        &dashcore::ScriptBuf::from(script.to_vec()),
                        network,
                    )
                    .ok()
                    .map(|a| a.to_string())
                }),
                collateral: r
                    .collateral
                    .map(|(txid, vout)| format!("{}:{vout}", display_hex(&txid))),
                last_reward: payout.and_then(|script| last_reward(history.iter().copied(), script)),
                voting_only: false,
            }
        })
        .collect();
    let ours: HashSet<[u8; 32]> = records.iter().map(|r| r.pro_tx_hash).collect();
    for s in list.unwrap_or_default() {
        if voting.contains(&s.voting_key_id) && !ours.contains(&s.pro_tx_hash) {
            shown.push(Masternode {
                pro_tx: display_hex(&s.pro_tx_hash),
                kind: if s.is_evonode {
                    MasternodeKind::Evonode
                } else {
                    MasternodeKind::Regular
                },
                service: s.service_address.map(|a| a.to_string()),
                status: if s.is_valid {
                    MasternodeStatus::Active
                } else {
                    MasternodeStatus::PoseBanned
                },
                payout: None,
                collateral: None,
                last_reward: None,
                voting_only: true,
            });
        }
    }
    shown
}

impl Chain {
    /// FEAT-0070: the wallet's masternodes now — its provider transactions of this run and of
    /// the store, against the checked masternode list. One copy of the list per call: call it
    /// when the list's height moved, not on every frame.
    pub async fn masternodes(&self, wallet: &PlatformWallet) -> Vec<Masternode> {
        use key_wallet::managed_account::managed_account_trait::ManagedAccountTrait;
        let stored = self.stored_history();
        let (live, voting) = {
            let manager = wallet.wallet_manager().read().await;
            let Some(info) = manager.get_wallet_info(&wallet.wallet_id()) else {
                return Vec::new();
            };
            let accounts = info.core_wallet.accounts.all_accounts();
            let live: Vec<TransactionRecord> = accounts
                .iter()
                .flat_map(|a| a.transactions().values())
                .filter(|r| {
                    r.transaction.special_transaction_payload.is_some()
                        || r.transaction.is_coin_base()
                })
                .cloned()
                .collect();
            // The voting keys from the phrase (DIP-9), as P2PKH scripts' key hashes.
            let voting: HashSet<[u8; 20]> = info
                .core_wallet
                .accounts
                .provider_voting_keys
                .as_ref()
                .map(|a| {
                    a.managed_account_type()
                        .all_addresses()
                        .into_iter()
                        .filter_map(|address| key_hash(address.script_pubkey().as_bytes()))
                        .collect()
                })
                .unwrap_or_default();
            (live, voting)
        };
        // The list's height first: a list read after it is at least as high.
        let list_height = self.status().masternodes.map(|m| m.height);
        let list = match self.manager().await {
            Ok(manager) => manager.spv().masternode_list_summaries().await,
            Err(_) => None,
        };
        wallet_masternodes(
            &live,
            &stored,
            list.as_deref().map(|l| (l, list_height)),
            &voting,
            crate::network::dash(),
        )
    }
}

/// [`masternodes_of`] for the wallet's records: this run's (`live`) and the store's (`stored`,
/// all of them after a restart: platform-wallet does not load them back).
pub fn wallet_masternodes(
    live: &[TransactionRecord],
    stored: &[TransactionRecord],
    list: Option<(&[MasternodeListSummary], Option<u32>)>,
    voting: &HashSet<[u8; 20]>,
    network: dashcore::Network,
) -> Vec<Masternode> {
    let txs = provider_txs(live.iter().chain(stored.iter()));
    let history: Vec<&TransactionRecord> = live.iter().chain(stored.iter()).collect();
    masternodes_of(
        &txs,
        list.map(|(l, _)| l),
        list.and_then(|(_, h)| h),
        voting,
        &history,
        network,
    )
}

/// The key hash of a P2PKH script.
fn key_hash(script: &[u8]) -> Option<[u8; 20]> {
    // OP_DUP OP_HASH160 <20> … OP_EQUALVERIFY OP_CHECKSIG
    (script.len() == 25 && script[..3] == [0x76, 0xa9, 0x14])
        .then(|| script[3..23].try_into().ok())
        .flatten()
}

#[cfg(test)]
mod tests {
    use super::*;
    use dashcore::consensus::deserialize;

    /// A ProRegTx Dash Core v24 mined on a devnet (platform-wallet's test vector).
    fn pro_reg_tx() -> Transaction {
        let hex = include_str!("vectors/pro_reg_tx_v3_one_payout.hex").trim();
        let bytes: Vec<u8> = (0..hex.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).expect("hex"))
            .collect();
        deserialize(&bytes).expect("a transaction")
    }

    fn summary(pro_tx: [u8; 32], valid: bool, voting: [u8; 20]) -> MasternodeListSummary {
        MasternodeListSummary {
            pro_tx_hash: pro_tx,
            service_address: None,
            platform_http_port: None,
            operator_public_key: [0; 48],
            voting_key_id: voting,
            platform_node_id: None,
            is_valid: valid,
            is_evonode: false,
            has_extended_net_info: false,
        }
    }

    fn txs_of(tx: &Transaction) -> ProviderTxs {
        let mut txs = ProviderTxs::new();
        txs.insert(tx.txid(), (100, 1, tx.clone()));
        txs
    }

    /// The registration as the store keeps it: in a block.
    fn stored(tx: Transaction) -> TransactionRecord {
        use key_wallet::managed_account::transaction_record::TransactionDirection;
        use key_wallet::transaction_checking::transaction_router::TransactionType;
        use key_wallet::transaction_checking::{BlockInfo, TransactionContext};
        TransactionRecord::new(
            tx,
            key_wallet::account::AccountType::ProviderOwnerKeys,
            TransactionContext::InBlock(BlockInfo::new(
                100,
                dashcore::BlockHash::from_byte_array([0; 32]),
                1_700_000_000,
            )),
            TransactionType::Standard,
            TransactionDirection::Outgoing,
            Vec::new(),
            Vec::new(),
            0,
        )
    }

    /// FEAT-0070 AC-T1: a registration from the store (after a restart nothing of it is in
    /// memory) against a list where it is not valid: the node, «PoSe banned», with its
    /// collateral. Mutant: only this run's records (as platform-wallet's own query) → red.
    #[test]
    fn a_stored_registration_is_a_node_after_a_restart() {
        let tx = pro_reg_tx();
        let pro_tx: [u8; 32] = *tx.txid().as_ref();
        let list = [summary(pro_tx, false, [9; 20])];
        let found = wallet_masternodes(
            &[],
            &[stored(tx.clone())],
            Some((&list, Some(1_000))),
            &HashSet::new(),
            dashcore::Network::Testnet,
        );
        assert_eq!(found.len(), 1, "{found:?}");
        assert_eq!(found[0].status, MasternodeStatus::PoseBanned);
        assert!(found[0].collateral.is_some());
        assert!(!found[0].voting_only);
        assert_eq!(
            found[0].pro_tx,
            tx.txid().to_string(),
            "as explorers show it"
        );
    }

    /// FEAT-0070 AC-T2: no list yet → «Unknown», never «Active»; not in the list → «Retired».
    /// Mutant: an unloaded list read as valid → red.
    #[test]
    fn no_list_yet_is_unknown_and_not_active() {
        let tx = pro_reg_tx();
        let none = masternodes_of(
            &txs_of(&tx),
            None,
            None,
            &HashSet::new(),
            &[],
            dashcore::Network::Testnet,
        );
        assert_eq!(none[0].status, MasternodeStatus::Unknown);
        let gone = masternodes_of(
            &txs_of(&tx),
            Some(&[]),
            Some(100),
            &HashSet::new(),
            &[],
            dashcore::Network::Testnet,
        );
        assert_eq!(gone[0].status, MasternodeStatus::Retired);
    }

    /// A node of the list voted for by one of the wallet's voting keys, with no registration of
    /// ours: «voting only»; another's node is not shown.
    /// r1 Must: a registration (at height 100) absent from a list below it is «Pending», not
    /// «Retired» — its collateral stays protected; the list's height unknown is «Pending» too.
    /// Mutant: no height compare → red.
    #[test]
    fn a_registration_the_list_has_not_reached_is_pending() {
        let tx = pro_reg_tx();
        let status = |height| {
            masternodes_of(
                &txs_of(&tx),
                Some(&[]),
                height,
                &HashSet::new(),
                &[],
                dashcore::Network::Testnet,
            )[0]
            .status
        };
        assert_eq!(status(Some(99)), MasternodeStatus::Pending);
        assert_eq!(status(None), MasternodeStatus::Pending);
        assert_eq!(status(Some(100)), MasternodeStatus::Retired);
        assert_eq!(status(Some(5_000)), MasternodeStatus::Retired);
    }

    #[test]
    fn a_node_of_our_voting_key_is_voting_only() {
        let list = [
            summary([1; 32], true, [7; 20]),
            summary([2; 32], true, [8; 20]),
        ];
        let voting: HashSet<[u8; 20]> = [[7; 20]].into();
        let found = masternodes_of(
            &ProviderTxs::new(),
            Some(&list),
            Some(1_000),
            &voting,
            &[],
            dashcore::Network::Testnet,
        );
        assert_eq!(found.len(), 1);
        assert!(found[0].voting_only);
        assert_eq!(found[0].status, MasternodeStatus::Active);
    }

    #[test]
    fn a_p2pkh_scripts_key_hash() {
        let mut script = vec![0x76, 0xa9, 0x14];
        script.extend([5u8; 20]);
        script.extend([0x88, 0xac]);
        assert_eq!(key_hash(&script), Some([5; 20]));
        assert_eq!(key_hash(&[0xa9, 0x14]), None);
    }
}

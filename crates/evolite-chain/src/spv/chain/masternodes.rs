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
                // A row stored before positions were kept, or not in a block yet, comes first
                // of its height, as platform-wallet orders it (feed order among them).
                // default-ok: no position known: first of its height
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
    mine: &Mine,
    history: &[&TransactionRecord],
    network: dashcore::Network,
) -> Vec<Masternode> {
    let voting = mine.voting;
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
                share: share_of(txs, &r.pro_tx_hash, mine.scripts, network),
            }
        })
        .map(|mut m| {
            // FEAT-0071: a shared node dissolved by a ProDisTx of it.
            if dissolved(txs, &m.pro_tx) {
                m.status = MasternodeStatus::Dissolved;
            }
            m
        })
        .collect();
    let ours: HashSet<[u8; 32]> = records.iter().map(|r| r.pro_tx_hash).collect();
    // default-ok: no checked list yet: no node is found by a voting key until it is loaded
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
                share: None,
            });
        }
    }
    shown
}

impl Chain {
    /// FEAT-0070: the wallet's masternodes now — its provider transactions of this run and of
    /// the store, against the checked masternode list. One copy of the list per call: call it
    /// when the list's height moved, not on every frame.
    pub async fn masternodes(&self, wallet: &PlatformWallet) -> MasternodesRead {
        use key_wallet::managed_account::managed_account_trait::ManagedAccountTrait;
        let stored = self.stored_history();
        let (live, voting, scripts) = {
            let manager = wallet.wallet_manager().read().await;
            let Some(info) = manager.get_wallet_info(&wallet.wallet_id()) else {
                return MasternodesRead::default();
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
                // default-ok: a wallet without the voting-keys account has no voting key
                .unwrap_or_default();
            // FEAT-0071: the wallet's own scripts, for a share's refund or reward address.
            let scripts: HashSet<Vec<u8>> = accounts
                .iter()
                .flat_map(|a| a.managed_account_type().all_addresses())
                .map(|address| address.script_pubkey().to_bytes())
                .collect();
            (live, voting, scripts)
        };
        // The list's height first: a list read after it is at least as high.
        let list_height = self.status().masternodes.map(|m| m.height);
        let list = match self.manager().await {
            Ok(manager) => manager.spv().masternode_list_summaries().await,
            Err(_) => None,
        };
        let mine = Mine {
            voting: &voting,
            scripts: &scripts,
        };
        MasternodesRead {
            nodes: wallet_masternodes(
                &live,
                &stored,
                list.as_deref().map(|l| (l, list_height)),
                &mine,
                crate::network::dash(),
            ),
            list_v3: list.as_deref().is_some_and(list_has_v3),
        }
    }
}

/// What [`Chain::masternodes`] read.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MasternodesRead {
    pub nodes: Vec<Masternode>,
    /// FEAT-0071: the checked list has a version-3 entry (only after v24 activates).
    pub list_v3: bool,
}

/// What of a node is the wallet's: its voting keys (hash160) and its own scripts.
pub struct Mine<'a> {
    pub voting: &'a HashSet<[u8; 20]>,
    pub scripts: &'a HashSet<Vec<u8>>,
}

/// FEAT-0071: a version-3 entry (an extended address map) in the checked masternode list: such
/// entries exist only once v24 is active. Their absence proves nothing.
pub fn list_has_v3(list: &[MasternodeListSummary]) -> bool {
    list.iter().any(|s| s.has_extended_net_info)
}

/// FEAT-0071: Dash Core v24 active, by checked data only: a proved coinbase of payload version 4
/// or later (Core accepts it only while v24 is active), or a version-3 entry in the checked list.
/// No data: not active.
pub fn fork_v24(coinbase_version: Option<u16>, list_v3: bool) -> bool {
    coinbase_version.is_some_and(|v| v >= 4) || list_v3
}

type Terms =
    dashcore::blockdata::transaction::special_transaction::provider_registration::SharedCollateral;

/// The ProRegTx of `pro_tx` among `txs`, with its sharing terms: its height and the terms.
fn shared_terms<'a>(txs: &'a ProviderTxs, pro_tx: &[u8; 32]) -> Option<(u32, &'a Terms)> {
    use dashcore::transaction::TransactionPayload;
    txs.values()
        .find_map(|(height, _, tx)| match &tx.special_transaction_payload {
            Some(TransactionPayload::ProviderRegistrationPayloadType(p))
                if AsRef::<[u8]>::as_ref(&tx.txid()) == pro_tx.as_slice() =>
            {
                p.shared_collateral
                    .as_ref()
                    .filter(|s| !s.shares.is_empty())
                    .map(|s| (*height, s))
            }
            _ => None,
        })
}

/// A share's reward script: empty is its refund script.
fn reward_or_refund(
    reward: &dashcore::ScriptBuf,
    refund: &dashcore::ScriptBuf,
) -> dashcore::ScriptBuf {
    if reward.is_empty() {
        refund.clone()
    } else {
        reward.clone()
    }
}

/// FEAT-0071 stage S: our share of the shared node `pro_tx`: the first share whose refund or
/// reward script is one of the wallet's (`scripts`). Its reward address is the latest
/// ProUpShareTx's of it (by height, then place in the block), else the registration's.
fn share_of(
    txs: &ProviderTxs,
    pro_tx: &[u8; 32],
    scripts: &HashSet<Vec<u8>>,
    network: dashcore::Network,
) -> Option<evolite_api::MasternodeShare> {
    use dashcore::transaction::TransactionPayload;
    let (height, terms) = shared_terms(txs, pro_tx)?;
    let ours = |s: &dashcore::ScriptBuf| scripts.contains(s.as_bytes());
    let index = terms
        .shares
        .iter()
        .position(|s| ours(&s.script_refund) || ours(&s.script_reward))?;
    let share = &terms.shares[index];
    let address = |s: &dashcore::ScriptBuf| {
        dashcore::Address::from_script(s, network)
            .ok()
            .map(|a| a.to_string())
    };
    let updated = txs
        .values()
        .filter_map(|(h, pos, tx)| match &tx.special_transaction_payload {
            Some(TransactionPayload::ProviderUpdateSharePayloadType(u))
                if AsRef::<[u8]>::as_ref(&u.pro_tx_hash) == pro_tx.as_slice()
                    && usize::from(u.share_index) == index =>
            {
                Some(((*h, *pos), u.script_reward.clone()))
            }
            _ => None,
        })
        .max_by_key(|(at, _)| *at)
        .map(|(_, script)| reward_or_refund(&script, &share.script_refund));
    let reward =
        updated.unwrap_or_else(|| reward_or_refund(&share.script_reward, &share.script_refund));
    Some(evolite_api::MasternodeShare {
        mine: share.amount,
        total: terms.shares.iter().map(|s| s.amount).sum(),
        index: index as u16,
        of: terms.shares.len() as u16,
        early_until: (terms.early_period_blocks > 0)
            .then(|| height.saturating_add(terms.early_period_blocks)),
        penalty: terms.early_penalty,
        reward_address: address(&reward),
        refund_address: address(&share.script_refund),
        others: terms
            .shares
            .iter()
            .enumerate()
            .filter(|(i, _)| *i != index)
            .filter_map(|(_, s)| address(&reward_or_refund(&s.script_reward, &s.script_refund)))
            .collect(),
    })
}

/// FEAT-0071: whether a ProDisTx of `pro_tx` (shown hex) is among `txs`.
fn dissolved(txs: &ProviderTxs, pro_tx: &str) -> bool {
    use dashcore::transaction::TransactionPayload;
    txs.values().any(|(_, _, tx)| {
        matches!(&tx.special_transaction_payload,
            Some(TransactionPayload::ProviderDissolvePayloadType(d)) if d.pro_tx_hash.to_string() == pro_tx)
    })
}

/// [`masternodes_of`] for the wallet's records: this run's (`live`) and the store's (`stored`,
/// all of them after a restart: platform-wallet does not load them back).
pub fn wallet_masternodes(
    live: &[TransactionRecord],
    stored: &[TransactionRecord],
    list: Option<(&[MasternodeListSummary], Option<u32>)>,
    mine: &Mine,
    network: dashcore::Network,
) -> Vec<Masternode> {
    let txs = provider_txs(live.iter().chain(stored.iter()));
    let history: Vec<&TransactionRecord> = live.iter().chain(stored.iter()).collect();
    masternodes_of(
        &txs,
        list.map(|(l, _)| l),
        list.and_then(|(_, h)| h),
        mine,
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
            &nobody(),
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
            &nobody(),
            &[],
            dashcore::Network::Testnet,
        );
        assert_eq!(none[0].status, MasternodeStatus::Unknown);
        let gone = masternodes_of(
            &txs_of(&tx),
            Some(&[]),
            Some(100),
            &nobody(),
            &[],
            dashcore::Network::Testnet,
        );
        assert_eq!(gone[0].status, MasternodeStatus::Retired);
    }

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
                &nobody(),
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

    /// A node of the list voted for by one of the wallet's voting keys, with no registration of
    /// ours: «voting only»; another's node is not shown.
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
            &Mine {
                voting: &voting,
                scripts: &HashSet::new(),
            },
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

    /// Nothing of the node is the wallet's.
    fn nobody() -> Mine<'static> {
        static NONE_V: std::sync::OnceLock<HashSet<[u8; 20]>> = std::sync::OnceLock::new();
        static NONE_S: std::sync::OnceLock<HashSet<Vec<u8>>> = std::sync::OnceLock::new();
        Mine {
            voting: NONE_V.get_or_init(HashSet::new),
            scripts: NONE_S.get_or_init(HashSet::new),
        }
    }

    /// A P2PKH script of key hash `n`.
    fn p2pkh(n: u8) -> dashcore::ScriptBuf {
        let mut s = vec![0x76, 0xa9, 0x14];
        s.extend([n; 20]);
        s.extend([0x88, 0xac]);
        dashcore::ScriptBuf::from(s)
    }

    /// The devnet ProRegTx made a shared one: three shares of 250, 250 and 500 DASH, an early
    /// period of 1000 blocks; share 1's reward goes to `reward`, its refund to `refund`.
    fn shared(reward: dashcore::ScriptBuf, refund: dashcore::ScriptBuf) -> Transaction {
        use dashcore::blockdata::transaction::special_transaction::provider_registration::{
            CollateralShare, SharedCollateral,
        };
        use dashcore::transaction::TransactionPayload;
        let mut tx = pro_reg_tx();
        let Some(TransactionPayload::ProviderRegistrationPayloadType(p)) =
            &mut tx.special_transaction_payload
        else {
            panic!("a ProRegTx");
        };
        let share = |amount: i64, refund, reward| CollateralShare {
            amount: amount * 100_000_000,
            script_refund: refund,
            script_reward: reward,
            owner_key_hash: dashcore::PubkeyHash::from_byte_array([3; 20]),
        };
        p.shared_collateral = Some(SharedCollateral {
            shares: vec![
                share(250, p2pkh(10), p2pkh(11)),
                share(250, refund, reward),
                share(500, p2pkh(20), dashcore::ScriptBuf::new()),
            ],
            // One consent signature per share, as the encoding wants (not checked here).
            join_sigs: vec![
                dashcore::crypto::ecdsa::EcdsaRecSignature::from(
                    [0; dashcore::crypto::ecdsa::ECDSA_REC_SIG_LEN]
                );
                3
            ],
            early_period_blocks: 1000,
            early_penalty: 5_000_000,
        });
        tx
    }

    /// A provider transaction with `payload` and nothing else.
    fn special(payload: dashcore::transaction::TransactionPayload) -> Transaction {
        Transaction {
            version: 3,
            lock_time: 0,
            input: Vec::new(),
            output: Vec::new(),
            special_transaction_payload: Some(payload),
        }
    }

    fn ours(scripts: &[dashcore::ScriptBuf]) -> HashSet<Vec<u8>> {
        scripts.iter().map(|s| s.to_bytes()).collect()
    }

    /// FEAT-0071 AC-T1, AC-T4: our share found by its reward address alone (the refund is not
    /// ours): 250 of 1000 DASH, the 2nd of 3, the early period to the registration's height +
    /// 1000, the others' reward addresses (an empty reward is the refund). Mutant: only the
    /// refund script compared → red.
    #[test]
    fn a_share_is_ours_by_its_reward_address_too() {
        let tx = shared(p2pkh(42), p2pkh(43));
        let mut txs = ProviderTxs::new();
        txs.insert(tx.txid(), (100, 1, tx));
        let scripts = ours(&[p2pkh(42)]);
        let mine = Mine {
            voting: &HashSet::new(),
            scripts: &scripts,
        };
        let found = masternodes_of(&txs, None, None, &mine, &[], dashcore::Network::Testnet);
        let share = found[0].share.as_ref().expect("our share");
        assert_eq!((share.mine, share.total), (25_000_000_000, 100_000_000_000));
        assert_eq!((share.index, share.of), (1, 3));
        assert_eq!(share.early_until, Some(1_100));
        assert_eq!(share.penalty, 5_000_000);
        assert_eq!(share.others.len(), 2);
        // Another's shared node: no share of ours.
        let nobodys = masternodes_of(&txs, None, None, &nobody(), &[], dashcore::Network::Testnet);
        assert!(nobodys[0].share.is_none());
    }

    /// FEAT-0071 AC-T2: the latest ProUpShareTx of our share (by height, then place in the
    /// block) is where our rewards go; another share's update does not count. Mutant: the first
    /// one wins → red.
    #[test]
    fn the_latest_share_update_sets_our_reward_address() {
        use dashcore::blockdata::transaction::special_transaction::provider_update_share::ProviderUpdateSharePayload;
        use dashcore::transaction::TransactionPayload;
        let reg = shared(p2pkh(42), p2pkh(43));
        let pro_tx = reg.txid();
        let update = |share_index: u16, to: dashcore::ScriptBuf| {
            special(TransactionPayload::ProviderUpdateSharePayloadType(
                ProviderUpdateSharePayload {
                    version: 1,
                    pro_tx_hash: pro_tx,
                    share_index,
                    script_reward: to,
                    inputs_hash: dashcore::hash_types::InputsHash::from_byte_array([0; 32]),
                    payload_sig: Vec::new(),
                },
            ))
        };
        let mut txs = ProviderTxs::new();
        txs.insert(reg.txid(), (100, 1, reg));
        for (at, tx) in [
            ((200, 5), update(1, p2pkh(60))),
            ((200, 2), update(1, p2pkh(61))),
            ((150, 9), update(1, p2pkh(62))),
            ((300, 0), update(0, p2pkh(63))),
        ] {
            txs.insert(tx.txid(), (at.0, at.1, tx));
        }
        let scripts = ours(&[p2pkh(42)]);
        let mine = Mine {
            voting: &HashSet::new(),
            scripts: &scripts,
        };
        let found = masternodes_of(&txs, None, None, &mine, &[], dashcore::Network::Testnet);
        let want = dashcore::Address::from_script(&p2pkh(60), dashcore::Network::Testnet)
            .unwrap()
            .to_string();
        assert_eq!(found[0].share.as_ref().unwrap().reward_address, Some(want));
    }

    /// FEAT-0071 AC-T3: a ProDisTx of the node: «Dissolved». Mutant: the ProDisTx ignored → red.
    #[test]
    fn a_dissolved_shared_node_says_so() {
        use dashcore::blockdata::transaction::special_transaction::provider_dissolve::ProviderDissolvePayload;
        use dashcore::transaction::TransactionPayload;
        let reg = shared(p2pkh(42), p2pkh(43));
        let gone = special(TransactionPayload::ProviderDissolvePayloadType(
            ProviderDissolvePayload {
                version: 1,
                pro_tx_hash: reg.txid(),
                actor_index: 1,
                signatures: Vec::new(),
            },
        ));
        let mut txs = ProviderTxs::new();
        txs.insert(reg.txid(), (100, 1, reg));
        txs.insert(gone.txid(), (500, 1, gone));
        let found = masternodes_of(
            &txs,
            Some(&[]),
            Some(1_000),
            &nobody(),
            &[],
            dashcore::Network::Testnet,
        );
        assert_eq!(found[0].status, MasternodeStatus::Dissolved);
    }

    /// FEAT-0071 AC-T5: v24 by checked data only — a coinbase of version 4 or later, or a v3
    /// entry in the list; no data: not active. Mutants: `>= 3`; no data taken as active; the
    /// list's signal ignored → red.
    #[test]
    fn v24_is_active_only_by_checked_data() {
        assert!(!fork_v24(Some(3), false));
        assert!(fork_v24(Some(4), false));
        assert!(fork_v24(None, true));
        assert!(!fork_v24(None, false));
        let mut entry = summary([1; 32], true, [0; 20]);
        assert!(!list_has_v3(std::slice::from_ref(&entry)));
        entry.has_extended_net_info = true;
        assert!(list_has_v3(&[entry]));
    }
}

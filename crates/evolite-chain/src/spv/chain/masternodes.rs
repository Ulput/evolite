//! The wallet's masternodes, view only. platform-wallet aggregates provider special
//! transactions into masternodes (`aggregate_masternodes`), but its own query reads only the
//! records in memory, which are empty after a restart: here the store's records join this run's.
//! The status is the checked masternode list's (SPV), never a server's: a light client sees no
//! PoSe score and no payment queue, only valid or not.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use dashcore::Transaction;
use evolite_api::{Masternode, MasternodeKind, MasternodeStatus};
use key_wallet::managed_account::transaction_record::TransactionRecord;
use platform_wallet::PlatformWallet;
use platform_wallet::masternode::{
    ListMembership, MasternodeListSummary, MasternodeRecord, MasternodeStatus as Listed,
    aggregate_masternodes,
};

use super::Chain;
mod rewards;
pub(super) use rewards::PayoutCache;
pub use rewards::{RewardWithdrawalError, RewardWithdrawalOutcome};

/// Preserve missing positions and conflicting block evidence until the consumer decides
/// whether it has enough information to order updates.
#[derive(Clone, Copy)]
enum Location {
    Pending,
    Block(dashcore::BlockHash, Option<u32>),
    Conflict,
}

type ProviderTxs = BTreeMap<dashcore::Txid, (u32, Location, Transaction)>;

fn provider_txs<'a>(records: impl Iterator<Item = &'a TransactionRecord>) -> ProviderTxs {
    let mut txs = ProviderTxs::new();
    for r in records {
        if r.transaction.special_transaction_payload.is_none() {
            continue;
        }
        let (height, location, _) = txs
            .entry(r.txid)
            .or_insert_with(|| (0, Location::Pending, r.transaction.clone()));
        let Some(block) = r.context.block_info() else {
            continue;
        };
        let hash = block.block_hash();
        let pos = block.position();
        *location = match *location {
            Location::Pending => {
                *height = block.height();
                Location::Block(hash, pos)
            }
            Location::Block(old_hash, old_pos)
                if *height == block.height()
                    && old_hash == hash
                    && !(old_pos.is_some() && pos.is_some() && old_pos != pos) =>
            {
                Location::Block(hash, old_pos.or(pos))
            }
            _ => Location::Conflict,
        };
    }
    txs
}

/// Changes in a stored provider transaction or coinbase can update a node even at the same tip.
pub fn same_masternode_history(a: &[TransactionRecord], b: &[TransactionRecord]) -> bool {
    fn relevant(
        records: &[TransactionRecord],
    ) -> impl Iterator<
        Item = (
            dashcore::Txid,
            Option<&key_wallet::transaction_checking::BlockInfo>,
        ),
    > {
        records
            .iter()
            .filter(|r| {
                r.transaction.special_transaction_payload.is_some() || r.transaction.is_coin_base()
            })
            .map(|r| (r.txid, r.context.block_info()))
    }
    relevant(a).eq(relevant(b))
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
/// collateral protected. A registration not in a block yet (height 0) is «Pending» too: no
/// list can hold it, and «Retired» would say its collateral is free to spend.
fn status_of(record: &MasternodeRecord, list_height: Option<u32>) -> MasternodeStatus {
    let unconfirmed = record.registration_height == 0;
    match record.status {
        Listed::Active => MasternodeStatus::Active,
        Listed::Inactive if record.revoked => MasternodeStatus::Revoked,
        Listed::Inactive => MasternodeStatus::PoseBanned,
        Listed::Retired
            if record.has_registration
                && (unconfirmed || list_height.is_none_or(|h| h < record.registration_height)) =>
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

/// A node's collateral as the output it is. A registration that carries its own collateral
/// names it by a zero txid and the output's index in that same transaction: then the output
/// is the registration's own.
fn collateral_of(record: &MasternodeRecord) -> Option<([u8; 32], u32)> {
    record.collateral.map(|(txid, vout)| {
        if txid == [0; 32] {
            (record.pro_tx_hash, vout)
        } else {
            (txid, vout)
        }
    })
}

/// The collateral outputs a payment must leave alone: of every node shown but a retired one
/// (its collateral is spent, or free). A node waiting for the list, or with the list not read,
/// is held: spending its collateral would end it.
pub fn held_collateral(nodes: &[Masternode]) -> BTreeSet<dashcore::OutPoint> {
    nodes
        .iter()
        .filter(|m| m.status != MasternodeStatus::Retired)
        .filter_map(|m| m.collateral.as_deref()?.parse().ok())
        .collect()
}

/// How many of the phrase's voting keys are looked at: indexes 0–19.
pub const PHRASE_VOTING_KEYS: u32 = 20;

/// The wallet's voting keys, as key hashes: the phrase's own at indexes 0–19, derived here from
/// the voting account's public key (`account`), and whatever the account's pool holds (`pool`).
/// The pool alone starts with five addresses, so a node whose voting key is the phrase's sixth
/// or later would not be found by it. One function for «My masternodes» and for voting.
pub fn our_voting_keys(
    account: Option<&key_wallet::bip32::ExtendedPubKey>,
    pool: impl IntoIterator<Item = [u8; 20]>,
) -> HashSet<[u8; 20]> {
    phrase_voting_hashes(account)
        .map(|(hash, _)| hash)
        .chain(pool)
        .collect()
}

fn phrase_voting_hashes(
    account: Option<&key_wallet::bip32::ExtendedPubKey>,
) -> impl Iterator<Item = ([u8; 20], u32)> + '_ {
    account.into_iter().flat_map(|xpub| {
        (0..PHRASE_VOTING_KEYS).filter_map(move |index| {
            let child = key_wallet::bip32::ChildNumber::from_normal_idx(index).ok()?;
            let key = xpub.derive_pub(&[child]).ok()?;
            let key = dashcore::PublicKey::new(key.public_key);
            key_hash(
                dashcore::Address::p2pkh(&key, xpub.network)
                    .script_pubkey()
                    .as_bytes(),
            )
            .map(|hash| (hash, index))
        })
    })
}

/// The P2PKH script of a key hash.
fn p2pkh_of(hash: &[u8; 20]) -> Vec<u8> {
    let mut script = vec![0x76, 0xa9, 0x14];
    script.extend_from_slice(hash);
    script.extend_from_slice(&[0x88, 0xac]);
    script
}

/// Whether the wallet has only the vote of the node `record`: its voting key is one of ours,
/// and neither its owner key nor its payout address is. Such a node is shown as «voting only»
/// from its stored registration or update alone, before the list is read.
fn only_votes(record: &MasternodeRecord, mine: &Mine) -> bool {
    let votes = record
        .voting_key_hash
        .is_some_and(|hash| mine.voting.contains(&hash));
    let owns = record
        .owner_key_hash
        .is_some_and(|hash| mine.scripts.contains(&p2pkh_of(&hash)));
    let paid = record
        .payout_script
        .as_ref()
        .is_some_and(|script| mine.scripts.contains(script));
    votes && !owns && !paid
}

/// The last coinbase reward to `payout` among `records`: when (block time) and how much.
fn last_reward<'a>(
    records: impl Iterator<Item = &'a TransactionRecord>,
    payout: &[u8],
) -> Option<(evolite_api::Timestamp, evolite_api::Duffs)> {
    records
        .filter(|r| r.transaction.is_coin_base())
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
fn masternodes_of(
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
    let records = aggregate_masternodes(
        txs.values().map(|(h, location, tx)| {
            // The SDK's list projection takes a numeric position. Never reuse that
            // fallback to decide the reward address or authorize a share update.
            let position = match location {
                Location::Block(_, Some(p)) => *p,
                _ => 0,
            };
            (*h, position, tx)
        }),
        |pro_tx| membership(valid.as_ref(), pro_tx),
    );
    // A payout address two of the wallet's nodes share: a reward to it is not known to be this
    // node's, so none is shown for either.
    let shared_payout = |script: &[u8]| {
        records
            .iter()
            .filter(|other| other.payout_script.as_deref() == Some(script))
            .count()
            > 1
    };
    let mut shown: Vec<Masternode> = records
        .iter()
        .filter_map(|r| {
            let share = share_of(txs, &r.pro_tx_hash, mine.scripts, network, list_height);
            let voting_key = list
                .and_then(|rows| rows.iter().find(|row| row.pro_tx_hash == r.pro_tx_hash))
                .map(|row| row.voting_key_id);
            // Seeing a shared registration (e.g. funding it) does not give us a share.
            // A separate voting key still entitles us to a voting-only row.
            let voting_only = if share.is_some() {
                false
            } else if shared_terms(txs, &r.pro_tx_hash).is_some() {
                if !voting_key
                    .or(r.voting_key_hash)
                    .is_some_and(|key| voting.contains(&key))
                {
                    return None;
                }
                true
            } else {
                only_votes(r, mine)
            };
            let payout = r.payout_script.as_deref();
            Some(Masternode {
                pro_tx: crate::voting::pro_tx_of(r.pro_tx_hash).to_string(),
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
                collateral: collateral_of(r)
                    .map(|(txid, vout)| format!("{}:{vout}", display_hex(&txid))),
                last_reward: match payout {
                    None => evolite_api::LastReward::Unknown,
                    Some(script) if shared_payout(script) => evolite_api::LastReward::Unknown,
                    Some(script) => match last_reward(history.iter().copied(), script) {
                        Some((at, amount)) => evolite_api::LastReward::Known { at, amount },
                        None => evolite_api::LastReward::NoPayments,
                    },
                },
                voting_only,
                voting_key,
                can_vote: evolite_api::VotingKeySource::No,
                share,
            })
        })
        .map(|mut m| {
            // A shared node dissolved by a ProDisTx of it.
            if dissolved(txs, &m.pro_tx) {
                m.status = MasternodeStatus::Dissolved;
            }
            m
        })
        .collect();
    let ours: HashSet<[u8; 32]> = records.iter().map(|r| r.pro_tx_hash).collect();
    for s in list.into_iter().flatten() {
        if voting.contains(&s.voting_key_id) && !ours.contains(&s.pro_tx_hash) {
            shown.push(Masternode {
                pro_tx: crate::voting::pro_tx_of(s.pro_tx_hash).to_string(),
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
                last_reward: evolite_api::LastReward::Unknown,
                voting_only: true,
                voting_key: Some(s.voting_key_id),
                can_vote: evolite_api::VotingKeySource::No,
                share: None,
            });
        }
    }
    shown
}

/// Whether the sync has reached the checked masternode lists: before that, a list the engine
/// restored from an earlier run is not this run's checked list. The snapshot invariant keeps a
/// node from being «working» during the same stages. `wallet=true`: the list is read for an
/// open wallet, as the snapshot's `sync_info`; the four excluded stages are the same either way.
pub fn lists_in(status: &crate::sync::SyncStatus) -> bool {
    let stage = crate::convert::sync_info(status, true).stage;
    !matches!(
        stage,
        evolite_api::SyncStage::Connecting
            | evolite_api::SyncStage::Headers
            | evolite_api::SyncStage::Masternodes
            | evolite_api::SyncStage::Quorums
    )
}

impl Chain {
    /// The wallet's masternodes now — its provider transactions of this run and of
    /// the store, against the checked masternode list. One copy of the list per call: call it
    /// when the list's height moved, not on every frame.
    pub async fn masternodes(
        &self,
        wallet: &PlatformWallet,
        typed: &HashSet<[u8; 20]>,
    ) -> MasternodesRead {
        let status = self.status();
        self.masternodes_at(wallet, typed, &status).await
    }

    /// [`Self::masternodes`] against the sync state `status` the snapshot was built from: the
    /// gate and the list's height come from that same state, so the gate and the snapshot
    /// invariant see the same stage even when the sync advances meanwhile.
    pub async fn masternodes_at(
        &self,
        wallet: &PlatformWallet,
        typed: &HashSet<[u8; 20]>,
        status: &crate::sync::SyncStatus,
    ) -> MasternodesRead {
        use key_wallet::managed_account::managed_account_trait::ManagedAccountTrait;
        let stored = self.stored_history();
        let (live, voting, scripts, phrase_indices) = {
            let manager = wallet.wallet_manager().read().await;
            let Some((held, info)) = manager.get_wallet_and_info(&wallet.wallet_id()) else {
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
            // The voting keys from the phrase, as key hashes: indexes 0–19 and the pool's.
            let pool = info
                .core_wallet
                .accounts
                .provider_voting_keys
                .iter()
                .flat_map(|a| a.managed_account_type().all_addresses())
                .filter_map(|address| key_hash(address.script_pubkey().as_bytes()));
            let account = held.accounts.provider_voting_keys.as_ref();
            let account = account.map(|a| &a.account_xpub);
            let phrase_indices = phrase_voting_hashes(account).collect::<HashMap<_, _>>();
            let mut voting: HashSet<_> = phrase_indices.keys().copied().chain(pool).collect();
            voting.extend(typed.iter().copied());
            // The wallet's own scripts, for a share's refund or reward address.
            let scripts: HashSet<Vec<u8>> = accounts
                .iter()
                .flat_map(|a| a.managed_account_type().all_addresses())
                .map(|address| address.script_pubkey().to_bytes())
                .collect();
            (live, voting, scripts, phrase_indices)
        };
        // The list's height comes from the same status: a list read after it is at least as high.
        let list_height = status.masternodes.map(|m| m.height);
        // A restored engine holds a list from an earlier run; it is not this run's checked list
        // until the sync has passed the list stages.
        let list = if lists_in(status) {
            self.masternode_list_summaries().await
        } else {
            None
        };
        if list.is_some() {
            self.start_registration_claims().await;
        }
        let mine = Mine {
            voting: &voting,
            scripts: &scripts,
        };
        let mut nodes = read_and_hold(
            (&live, &stored),
            list.as_deref().map(|l| (l, list_height)),
            &mine,
            crate::network::dash(),
            |collateral| self.set_collateral_outpoints(collateral),
        );
        for node in &mut nodes {
            if let Some(hash) = node.voting_key {
                node.can_vote = if let Some(index) = phrase_indices.get(&hash) {
                    evolite_api::VotingKeySource::FromPhrase { index: *index }
                } else if typed.contains(&hash) {
                    evolite_api::VotingKeySource::Typed
                } else {
                    evolite_api::VotingKeySource::No
                };
            }
        }
        MasternodesRead {
            nodes,
            list_loaded: list.is_some(),
            list_v3: list.as_deref().is_some_and(list_has_v3),
        }
    }
}

/// [`wallet_masternodes`] of this run's and the store's records (`records`), with the
/// collateral its nodes hold given to `hold` — after every read, so a payment made next leaves
/// it alone.
fn read_and_hold(
    records: (&[TransactionRecord], &[TransactionRecord]),
    list: Option<(&[MasternodeListSummary], Option<u32>)>,
    mine: &Mine,
    network: dashcore::Network,
    hold: impl FnOnce(BTreeSet<dashcore::OutPoint>),
) -> Vec<Masternode> {
    let nodes = wallet_masternodes(records.0, records.1, list, mine, network);
    hold(held_collateral(&nodes));
    nodes
}

/// What [`Chain::masternodes`] read.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MasternodesRead {
    pub nodes: Vec<Masternode>,
    /// The checked list has a version-3 entry (only after v24 activates).
    pub list_v3: bool,
    pub list_loaded: bool,
}

/// What of a node is the wallet's: its voting keys (hash160) and its own scripts.
pub struct Mine<'a> {
    pub voting: &'a HashSet<[u8; 20]>,
    pub scripts: &'a HashSet<Vec<u8>>,
}

/// A version-3 entry (an extended address map) in the checked masternode list: such
/// entries exist only once v24 is active. Their absence proves nothing.
pub fn list_has_v3(list: &[MasternodeListSummary]) -> bool {
    list.iter().any(|s| s.has_extended_net_info)
}

/// Dash Core v24 active, by checked data only: a proved coinbase of payload version 4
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
    let (height, location, tx) = txs.get(&dashcore::Txid::from_byte_array(*pro_tx))?;
    let Some(TransactionPayload::ProviderRegistrationPayloadType(p)) =
        &tx.special_transaction_payload
    else {
        return None;
    };
    let terms = p
        .shared_collateral
        .as_ref()
        .filter(|s| !s.shares.is_empty())?;
    if tx.txid().to_byte_array() != *pro_tx {
        return None;
    }
    let registered = if matches!(location, Location::Block(..)) {
        *height
    } else {
        0
    };
    Some((registered, terms))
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

fn latest_reward(
    txs: &ProviderTxs,
    pro_tx: &[u8; 32],
    index: usize,
    tip: Option<u32>,
) -> Result<Option<dashcore::ScriptBuf>, evolite_api::SharedError> {
    Ok(reward_changes(txs, pro_tx, index, tip)?
        .into_values()
        .next_back()
        .cloned())
}

type RewardChanges<'a> = BTreeMap<(u32, Option<u32>), &'a dashcore::ScriptBuf>;

fn reward_changes<'a>(
    txs: &'a ProviderTxs,
    pro_tx: &[u8; 32],
    index: usize,
    tip: Option<u32>,
) -> Result<RewardChanges<'a>, evolite_api::SharedError> {
    use dashcore::transaction::TransactionPayload;
    use evolite_api::SharedError::RegistrationConflicting;
    let mut blocks = BTreeMap::new();
    let mut positions: BTreeMap<u32, BTreeSet<Option<u32>>> = BTreeMap::new();
    let mut registration = None;
    let mut changes = BTreeMap::new();
    for (height, location, tx) in txs.values() {
        let update = match &tx.special_transaction_payload {
            Some(TransactionPayload::ProviderUpdateSharePayloadType(u))
                if AsRef::<[u8]>::as_ref(&u.pro_tx_hash) == pro_tx.as_slice()
                    && usize::from(u.share_index) == index =>
            {
                Some(u)
            }
            Some(TransactionPayload::ProviderRegistrationPayloadType(_))
                if tx.txid().to_byte_array() == *pro_tx =>
            {
                None
            }
            _ => continue,
        };
        let (hash, pos) = match *location {
            Location::Pending => continue,
            Location::Conflict => return Err(RegistrationConflicting),
            Location::Block(hash, pos) => (hash, pos),
        };
        if tip.is_some_and(|tip| *height > tip)
            || blocks.insert(*height, hash).is_some_and(|old| old != hash)
        {
            return Err(RegistrationConflicting);
        }
        let Some(update) = update else {
            registration = Some((*height, pos));
            continue;
        };
        // One distinct update can stand alone without a position. A second one at
        // that height needs two different known positions in the same block.
        let seen = positions.entry(*height).or_default();
        if (!seen.is_empty() && (pos.is_none() || seen.contains(&None))) || !seen.insert(pos) {
            return Err(RegistrationConflicting);
        }
        changes.insert((*height, pos), &update.script_reward);
    }
    // The map is keyed by txid. Even a superseded update must follow registration.
    if let (Some((registered, reg_pos)), Some((&first, seen))) =
        (registration, positions.first_key_value())
    {
        let first_pos = seen.first().copied().flatten();
        if first < registered
            || (first == registered && first_pos.zip(reg_pos).is_some_and(|(u, r)| u <= r))
        {
            return Err(RegistrationConflicting);
        }
    }
    Ok(changes)
}

/// A coinbase is the first transaction in its block. Its recipients are the ones
/// effective after the preceding block, even if a share changes later in this block.
#[derive(Default)]
pub struct ShareRewards {
    timelines: Vec<(String, BTreeMap<u32, dashcore::ScriptBuf>)>,
}

impl ShareRewards {
    pub fn from_history(nodes: &[Masternode], history: &[TransactionRecord]) -> Self {
        use dashcore::transaction::TransactionPayload::*;
        if !nodes.iter().any(|node| node.share.is_some()) {
            return Self::default();
        }
        let txs = provider_txs(history.iter().filter(|r| {
            matches!(
                &r.transaction.special_transaction_payload,
                Some(
                    ProviderRegistrationPayloadType(_)
                        | ProviderUpdateSharePayloadType(_)
                        | ProviderDissolvePayloadType(_)
                )
            )
        }));
        let timelines = nodes
            .iter()
            .filter_map(|node| Some((node.pro_tx.clone(), Self::timeline(node, &txs)?)))
            .collect();
        Self { timelines }
    }

    fn timeline(
        node: &Masternode,
        txs: &ProviderTxs,
    ) -> Option<BTreeMap<u32, dashcore::ScriptBuf>> {
        use dashcore::transaction::TransactionPayload::ProviderDissolvePayloadType;
        let share = node.share.as_ref()?;
        // Do not infer a destination from a merged record if the two sources
        // disagreed on confirmation or ordering when the card was read.
        share.reward_address.as_ref()?;
        let hash = node.pro_tx.parse::<dashcore::Txid>().ok()?;
        let id = hash.to_byte_array();
        let (height, terms) = shared_terms(txs, &id)?;
        if height == 0 {
            return None;
        }
        let index = usize::from(share.index);
        let participant = terms.shares.get(index)?;
        let refund = &participant.script_refund;
        let initial = reward_or_refund(&participant.script_reward, refund);
        let mut epochs = BTreeMap::from([(height, initial)]);
        for ((at, _), script) in reward_changes(txs, &id, index, None).ok()? {
            epochs.insert(at, reward_or_refund(script, refund));
        }
        for (at, location, tx) in txs.values() {
            if matches!(location, Location::Block(..))
                && matches!(&tx.special_transaction_payload, Some(ProviderDissolvePayloadType(d)) if d.pro_tx_hash == hash)
            {
                epochs.retain(|height, _| height < at);
                epochs.insert(*at, dashcore::ScriptBuf::new());
            }
        }
        Some(epochs)
    }

    pub(crate) fn recipients<'a>(
        &'a self,
        script: &'a dashcore::ScriptBuf,
        height: u32,
    ) -> impl Iterator<Item = &'a str> {
        self.timelines.iter().filter_map(move |(node, epochs)| {
            let (_, active) = epochs.range(..height).next_back()?;
            (!active.is_empty() && active == script).then_some(node.as_str())
        })
    }
}

pub(super) fn confirmed_share_reward<'a>(
    records: impl Iterator<Item = &'a TransactionRecord>,
    hash: dashcore::Txid,
    index: u16,
    tip: u32,
) -> Result<Option<dashcore::ScriptBuf>, evolite_api::SharedError> {
    use dashcore::transaction::TransactionPayload;
    let mut relevant = Vec::new();
    for record in records {
        if record.txid != hash
            && !matches!(
                &record.transaction.special_transaction_payload,
                Some(TransactionPayload::ProviderUpdateSharePayloadType(update))
                    if update.pro_tx_hash == hash && update.share_index == index
            )
        {
            continue;
        }
        if record.transaction.txid() != record.txid {
            return Err(evolite_api::SharedError::RegistrationConflicting);
        }
        relevant.push(record);
    }
    latest_reward(
        &provider_txs(relevant.into_iter()),
        &hash.to_byte_array(),
        usize::from(index),
        Some(tip),
    )
}

/// Stage S: our share of the shared node `pro_tx`: the first share whose refund or
/// reward script is one of the wallet's (`scripts`). Each participant's reward address
/// follows that share's latest confirmed ProUpShareTx, else the registration.
fn share_of(
    txs: &ProviderTxs,
    pro_tx: &[u8; 32],
    scripts: &HashSet<Vec<u8>>,
    network: dashcore::Network,
    tip: Option<u32>,
) -> Option<evolite_api::MasternodeShare> {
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
    let reward_address = |i: usize| {
        let participant = &terms.shares[i];
        // Conflicting history leaves this address unknown, even for another participant.
        let updated = latest_reward(txs, pro_tx, i, tip).ok()?;
        address(&reward_or_refund(
            updated.as_ref().unwrap_or(&participant.script_reward),
            &participant.script_refund,
        ))
    };
    Some(evolite_api::MasternodeShare {
        mine: share.amount,
        total: terms.shares.iter().map(|s| s.amount).sum(),
        index: index as u16,
        of: terms.shares.len() as u16,
        early_until: (height > 0 && terms.early_period_blocks > 0)
            .then(|| height.saturating_add(terms.early_period_blocks)),
        penalty: terms.early_penalty,
        reward_address: reward_address(index),
        refund_address: address(&share.script_refund),
        others: (0..terms.shares.len())
            .filter(|&i| i != index)
            .filter_map(reward_address)
            .collect(),
    })
}

/// Whether a ProDisTx of `pro_tx` (shown hex) is among `txs`.
fn dissolved(txs: &ProviderTxs, pro_tx: &str) -> bool {
    use dashcore::transaction::TransactionPayload;
    txs.values().any(|(_, location, tx)| {
        matches!(location, Location::Block(..)) &&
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
    dashcore::Script::from_bytes(script)
        .p2pkh_public_key_hash_bytes()?
        .try_into()
        .ok()
}

/// The registration transaction `hash` from local history. A reward update needs only the
/// immutable transaction; the verified active list already proves the registration. Exit still
/// requires [`confirmed_registration`] for its height.
pub(super) fn registration_transaction<'a>(
    records: impl Iterator<Item = &'a TransactionRecord>,
    hash: dashcore::Txid,
) -> Result<&'a Transaction, evolite_api::SharedError> {
    let found: Vec<&TransactionRecord> = records.filter(|r| r.txid == hash).collect();
    if found.is_empty() || found.iter().any(|r| r.transaction.txid() != hash) {
        return Err(evolite_api::SharedError::RegistrationUnavailable);
    }
    found
        .iter()
        .find(|r| r.context.is_chain_locked())
        .or_else(|| found.first())
        .map(|r| &r.transaction)
        .ok_or(evolite_api::SharedError::RegistrationUnavailable)
}

/// The registration height determines the early-exit penalty. A chainlocked copy supersedes
/// a stale confirmation after a reorg. Conflicting evidence at the same strength is insufficient.
pub(super) fn confirmed_registration<'a>(
    records: impl Iterator<Item = &'a TransactionRecord>,
    hash: dashcore::Txid,
) -> Result<(&'a Transaction, u32), evolite_api::SharedError> {
    let mut strongest = records
        .filter(|r| r.txid == hash && r.context.is_chain_locked())
        .filter_map(|r| r.context.block_info().map(|b| (r, b)));
    let (record, block) = strongest
        .next()
        .ok_or(evolite_api::SharedError::RegistrationNotConfirmed)?;
    if record.transaction.txid() != hash
        || strongest.any(|(r, b)| {
            r.transaction.txid() != hash
                || (b.height(), b.block_hash()) != (block.height(), block.block_hash())
        })
    {
        return Err(evolite_api::SharedError::RegistrationConflicting);
    }
    Ok((&record.transaction, block.height()))
}

/// SPV can still report Synced while the list catches up to a new header.
/// The list authorizing an exit must cover the tip used to price its penalty.
fn shared_exit_tip(sync: &crate::sync::SyncStatus) -> Result<u32, evolite_api::SharedError> {
    use evolite_api::SharedError;
    let tip = sync
        .headers
        .filter(|s| s.done)
        .ok_or(SharedError::HeadersNotSynced)?
        .height;
    if sync.phase != crate::sync::Phase::Synced
        || !sync
            .masternodes
            .is_some_and(|s| s.done && s.height == tip && s.height >= s.target)
    {
        return Err(SharedError::MasternodeListNotSynced);
    }
    Ok(tip)
}

impl Chain {
    /// Rebuild the proposed transaction from a registration seen in a block and from the
    /// current verified masternode list. An address paid by the node does not prove ownership.
    pub(crate) async fn shared_exit(
        &self,
        wallet: &PlatformWallet,
        pro_tx: &str,
        actor: u16,
        fee: u64,
    ) -> Result<crate::shared_exit::Exit, evolite_api::SharedError> {
        use evolite_api::SharedError;
        use key_wallet::dashcore::blockdata::transaction::special_transaction::TransactionPayload;
        use key_wallet::managed_account::managed_account_trait::ManagedAccountTrait;
        if crate::network::dash() != dashcore::Network::Testnet {
            return Err(SharedError::NotTestnet);
        }
        let hash: dashcore::Txid = pro_tx
            .parse()
            .map_err(|_| SharedError::InvalidRegistrationId)?;
        let sync = self.status();
        let tip = shared_exit_tip(&sync)?;
        let list = self
            .masternode_list_summaries()
            .await
            .ok_or(SharedError::MasternodeListUnavailable)?;
        if !fork_v24(sync.masternodes_coinbase, list_has_v3(&list)) {
            return Err(SharedError::V24Inactive);
        }
        if !list
            .iter()
            .any(|entry| entry.pro_tx_hash == hash.to_byte_array() && !entry.is_evonode)
        {
            return Err(SharedError::RegistrationNotInActiveList);
        }
        let manager = wallet.wallet_manager().read().await;
        let (held, info) = manager
            .get_wallet_and_info(&wallet.wallet_id())
            .ok_or(SharedError::WalletNotReady)?;
        let stored = self.stored_history();
        let accounts = info.core_wallet.accounts.all_accounts();
        let (registration, height) = confirmed_registration(
            accounts
                .iter()
                .flat_map(|a| a.transactions().values())
                .chain(stored.iter()),
            hash,
        )?;
        let Some(TransactionPayload::ProviderRegistrationPayloadType(p)) =
            registration.special_transaction_payload.as_ref()
        else {
            return Err(SharedError::NotSharedRegistration);
        };
        let terms = crate::shared_terms::check_shared_registration(p)?;
        let owner = terms
            .shares
            .get(usize::from(actor))
            .ok_or(SharedError::UnknownShare)?
            .owner_key_hash;
        let owner_address = dashcore::Address::from_script(
            &dashcore::ScriptBuf::new_p2pkh(&owner),
            dashcore::Network::Testnet,
        )
        .map_err(|_| SharedError::MalformedAddress("owner"))?;
        let known = info
            .core_wallet
            .accounts
            .provider_owner_keys
            .as_ref()
            .and_then(|a| a.address_derivation_path(&owner_address));
        let path = match known {
            Some(path) => path,
            None => {
                let account = held
                    .accounts
                    .provider_owner_keys
                    .as_ref()
                    .ok_or(SharedError::OwnerKeyUnavailable)?;
                let parent = account
                    .derivation_path()
                    .map_err(|_| SharedError::Internal)?;
                let index = (0..PHRASE_VOTING_KEYS)
                    .find_map(|index| {
                        let child = key_wallet::bip32::ChildNumber::from_normal_idx(index).ok()?;
                        let key = account.account_xpub.derive_pub(&[child]).ok()?;
                        (dashcore::PublicKey::new(key.public_key).pubkey_hash() == owner)
                            .then_some(child)
                    })
                    .ok_or(SharedError::NotShareOwner)?;
                parent.child(index)
            }
        };
        let exit = crate::shared_exit::Exit::build(
            registration,
            height,
            tip.checked_add(1).ok_or(SharedError::InvalidHeight)?,
            actor,
            fee,
            path,
        )?;
        // Reading the list and the wallet can yield. Do not review or sign across tips.
        if shared_exit_tip(&self.status())? != tip {
            return Err(SharedError::MasternodeListNotSynced);
        }
        Ok(exit)
    }

    pub async fn review_shared_exit(
        &self,
        wallet: &PlatformWallet,
        pro_tx: &str,
        actor: u16,
        fee: u64,
    ) -> Result<evolite_api::SharedExitReview, evolite_api::SharedError> {
        Ok(self.shared_exit(wallet, pro_tx, actor, fee).await?.review)
    }

    pub async fn prepare_shared_exit(
        &self,
        wallet: &PlatformWallet,
        keys: &key_wallet::Wallet,
        approved: &evolite_api::SharedExitReview,
    ) -> Result<evolite_api::SharedExitFile, evolite_api::SharedError> {
        self.shared_exit(
            wallet,
            &approved.pro_tx,
            approved.share_index,
            approved
                .fee
                .try_into()
                .map_err(|_| evolite_api::SharedError::InvalidDissolutionFee)?,
        )
        .await?
        .sign(keys, approved)
    }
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

    #[tokio::test(flavor = "multi_thread")]
    async fn masternode_withdrawal_owner_hint_is_verified_after_restore() {
        use super::super::addresses::tests::{open_on, store_paths};
        use dashcore::hashes::hash160;
        use platform_wallet::wallet::ProviderKeyKind;

        let paths = store_paths("masternode-owner-lookup", true);
        let (chain, wallet, _) = open_on(&paths).await;
        tokio::task::spawn_blocking(move || {
            let owner = wallet
                .derive_provider_key_at_index(ProviderKeyKind::Owner, 3, None, false)
                .expect("restored wallet has a provider-owner account");
            let hash = hash160::Hash::hash(&owner.public_key_bytes).to_byte_array();
            let found = wallet
                .masternode_withdrawal_keys(Some(&hash), None, Some(2))
                .unwrap();
            assert_eq!(found.owner_key.map(|(index, _)| index), Some(3));
            let foreign = wallet
                .masternode_withdrawal_keys(Some(&[0x55; 20]), None, Some(3))
                .unwrap();
            assert!(!foreign.can_withdraw());
        })
        .await
        .unwrap();
        chain.stop().await;
    }

    /// The four stages before the checked lists are in never use a list, and the first stage
    /// past them does.
    #[test]
    fn the_list_is_used_only_after_the_list_stages() {
        use crate::sync::{Stage, SyncStatus};
        let mut status = SyncStatus::default();
        assert!(!lists_in(&status), "connecting");
        status.headers = Some(Stage {
            height: 900,
            target: 1_000,
            done: false,
        });
        assert!(!lists_in(&status), "headers");
        status.headers = Some(Stage {
            height: 1_000,
            target: 1_000,
            done: true,
        });
        status.masternodes = Some(Stage {
            height: 900,
            target: 1_000,
            done: false,
        });
        assert!(!lists_in(&status), "masternodes");
        status.lists_answered = true;
        assert!(!lists_in(&status), "quorums");
        status.masternodes = Some(Stage {
            height: 1_000,
            target: 1_000,
            done: true,
        });
        assert!(lists_in(&status), "past the lists");
    }

    /// A list restored from an earlier run is not this run's checked list until the sync passes
    /// the list stages: the node stays «Unknown», its voting key unavailable and voting
    /// ineligible; once the list stages are passed, the same list makes it «Active».
    /// Mutant: the restored list used before the lists are in → red.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_restored_list_is_not_used_before_the_list_stages() {
        use super::super::addresses::tests::{open_on, store_paths};
        let paths = store_paths("masternodes-before-lists", true);
        let (chain, wallet, _) = open_on(&paths).await;
        let tx = pro_reg_tx();
        let voting = [9u8; 20];
        chain.set_stored_history(std::sync::Arc::new(vec![stored(tx.clone())]));
        chain.set_test_masternode_list(vec![summary(tx.txid().to_byte_array(), true, voting)]);
        chain.set_status(|s| {
            s.headers = Some(crate::sync::Stage {
                height: 900,
                target: 1_000,
                done: false,
            });
            s.masternodes = Some(crate::sync::Stage {
                height: 900,
                target: 1_000,
                done: false,
            });
        });
        let typed: HashSet<[u8; 20]> = [voting].into();
        let before = chain.masternodes(&wallet, &typed).await;
        assert!(!before.list_loaded, "no checked list before the stages");
        assert_eq!(before.nodes.len(), 1);
        assert_eq!(before.nodes[0].status, MasternodeStatus::Unknown);
        assert_eq!(before.nodes[0].voting_key, None);
        assert_eq!(before.nodes[0].can_vote, evolite_api::VotingKeySource::No);

        // The list height does not move; only the sync passes headers and the list stages.
        let captured_before = chain.status();
        chain.set_status(|s| {
            s.headers = Some(crate::sync::Stage {
                height: 1_000,
                target: 1_000,
                done: true,
            });
            s.masternodes = Some(crate::sync::Stage {
                height: 900,
                target: 1_000,
                done: true,
            });
        });
        // A read against the captured status stays gated though the chain has advanced since.
        let raced = chain
            .masternodes_at(&wallet, &typed, &captured_before)
            .await;
        assert!(!raced.list_loaded);
        assert_eq!(raced.nodes.len(), 1);
        assert_eq!(raced.nodes[0].status, MasternodeStatus::Unknown);
        assert_eq!(raced.nodes[0].voting_key, None);
        assert_eq!(raced.nodes[0].can_vote, evolite_api::VotingKeySource::No);
        let after = chain.masternodes(&wallet, &typed).await;
        assert!(after.list_loaded);
        assert_eq!(after.nodes.len(), 1);
        assert_eq!(after.nodes[0].status, MasternodeStatus::Active);
        assert_eq!(after.nodes[0].voting_key, Some(voting));
        assert_eq!(after.nodes[0].can_vote, evolite_api::VotingKeySource::Typed);
        chain.stop().await;
    }

    fn placed(position: u32) -> Location {
        Location::Block(
            dashcore::BlockHash::from_byte_array([2; 32]),
            Some(position),
        )
    }

    fn txs_of(tx: &Transaction) -> ProviderTxs {
        let mut txs = ProviderTxs::new();
        txs.insert(tx.txid(), (100, placed(1), tx.clone()));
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

    /// AC-T1: a registration from the store (after a restart nothing of it is in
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

    /// AC-T2: no list yet → «Unknown», never «Active»; not in the list → «Retired».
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

    /// A registration (at height 100) absent from a list below it is «Pending», not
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

    /// The registration `tx` with `change` made to its payload: another transaction, another node.
    pub(super) fn registration(
        change: impl FnOnce(
            &mut dashcore::blockdata::transaction::special_transaction::provider_registration::ProviderRegistrationPayload,
        ),
    ) -> Transaction {
        use dashcore::transaction::TransactionPayload;
        let mut tx = pro_reg_tx();
        let Some(TransactionPayload::ProviderRegistrationPayloadType(p)) =
            &mut tx.special_transaction_payload
        else {
            panic!("a ProRegTx");
        };
        change(p);
        tx
    }

    /// What [`read_and_hold`] gives to hold for the store's `tx` against `list`.
    fn held_of(
        tx: &Transaction,
        list: Option<(&[MasternodeListSummary], Option<u32>)>,
    ) -> BTreeSet<dashcore::OutPoint> {
        let mut held = None;
        read_and_hold(
            (&[], &[stored(tx.clone())]),
            list,
            &nobody(),
            dashcore::Network::Testnet,
            |collateral| held = Some(collateral),
        );
        held.expect("held after the read")
    }

    /// After every read the collateral of the wallet's nodes is given to hold: an output of
    /// another transaction as the registration names it, and a registration's own output (named
    /// by a zero txid) as that registration's txid and index. Before the list is read, and while
    /// it has not reached the registration, it is held; a retired node's is not. Mutant: nothing
    /// given to hold → red; the zero txid kept as it is → red.
    #[test]
    fn the_collateral_of_every_node_but_a_retired_one_is_held() {
        let named = dashcore::OutPoint {
            txid: dashcore::Txid::from_byte_array([0x42; 32]),
            vout: 2,
        };
        let outside = registration(|p| p.collateral_outpoint = named);
        assert_ne!(outside.txid(), named.txid);
        assert_eq!(
            held_of(&outside, None),
            BTreeSet::from([named]),
            "no list yet"
        );
        assert_eq!(
            held_of(&outside, Some((&[], Some(99)))),
            BTreeSet::from([named]),
            "the list below the registration"
        );
        assert!(
            held_of(&outside, Some((&[], Some(5_000)))).is_empty(),
            "retired"
        );
        // Its own output: a zero txid and the index.
        let inside = registration(|p| {
            p.collateral_outpoint = dashcore::OutPoint {
                txid: dashcore::Txid::from_byte_array([0; 32]),
                vout: 1,
            };
        });
        let own = dashcore::OutPoint {
            txid: inside.txid(),
            vout: 1,
        };
        assert_eq!(held_of(&inside, None), BTreeSet::from([own]));
        let shown = wallet_masternodes(
            &[],
            &[stored(inside.clone())],
            None,
            &nobody(),
            dashcore::Network::Testnet,
        );
        assert_eq!(shown[0].collateral, Some(format!("{}:1", inside.txid())));
    }

    /// A registration not in a block yet is «Pending», whatever the list's height: no list can
    /// hold it, and its collateral stays held. Mutant: the height alone compared → red.
    #[test]
    fn an_unconfirmed_registration_is_pending() {
        let tx = pro_reg_tx();
        let mut txs = ProviderTxs::new();
        txs.insert(tx.txid(), (0, Location::Pending, tx.clone()));
        let found = masternodes_of(
            &txs,
            Some(&[]),
            Some(5_000),
            &nobody(),
            &[],
            dashcore::Network::Testnet,
        );
        assert_eq!(found[0].status, MasternodeStatus::Pending);
        assert_eq!(held_collateral(&found).len(), 1, "its collateral is held");
    }

    /// A coinbase paying `value` to `script`, in a block at `time`.
    fn reward(script: &[u8], value: u64, time: u32) -> TransactionRecord {
        let mut record = stored(Transaction {
            version: 3,
            lock_time: 0,
            input: vec![dashcore::TxIn {
                previous_output: dashcore::OutPoint::null(),
                ..Default::default()
            }],
            output: vec![dashcore::TxOut {
                value,
                script_pubkey: dashcore::ScriptBuf::from(script.to_vec()),
            }],
            special_transaction_payload: None,
        });
        record.context = key_wallet::transaction_checking::TransactionContext::InBlock(
            key_wallet::transaction_checking::BlockInfo::new(
                200,
                dashcore::BlockHash::from_byte_array([0; 32]),
                time,
            ),
        );
        record
    }

    /// «Last reward» is a coinbase output to this node's payout address, and only when no other
    /// node of the wallet is paid to the same address: shared, the reward may be the other's,
    /// and none is shown. Mutant: shown for a shared address too → red.
    #[test]
    fn the_last_reward_is_shown_only_for_a_payout_address_of_one_node() {
        let one = pro_reg_tx();
        let records = aggregate_masternodes([(100, 1, &one)].into_iter(), |_| {
            ListMembership::ListUnavailable
        });
        let payout = records[0].payout_script.clone().expect("one payout script");
        let paid = [reward(&payout, 175_000_000, 1_700_000_500)];
        let history: Vec<&TransactionRecord> = paid.iter().collect();
        let alone = masternodes_of(
            &txs_of(&one),
            None,
            None,
            &nobody(),
            &history,
            dashcore::Network::Testnet,
        );
        assert_eq!(
            alone[0].last_reward,
            evolite_api::LastReward::Known {
                at: 1_700_000_500,
                amount: 175_000_000,
            }
        );
        // A unique payout address with no coinbase reward in the history: «no payments».
        let none = masternodes_of(
            &txs_of(&one),
            None,
            None,
            &nobody(),
            &[],
            dashcore::Network::Testnet,
        );
        assert_eq!(none[0].last_reward, evolite_api::LastReward::NoPayments);
        // Another node of ours with the same payout address.
        let other = registration(|p| p.collateral_outpoint.vout += 1);
        let mut both = txs_of(&one);
        both.insert(other.txid(), (101, placed(1), other.clone()));
        let shared = masternodes_of(
            &both,
            None,
            None,
            &nobody(),
            &history,
            dashcore::Network::Testnet,
        );
        assert_eq!(shared.len(), 2);
        assert!(
            shared
                .iter()
                .all(|m| m.last_reward == evolite_api::LastReward::Unknown),
            "{shared:?}"
        );
    }

    /// A node whose stored registration names one of our voting keys, and neither an owner key
    /// nor a payout address of ours, is «voting only» before the list is read, its status
    /// «Unknown». With an owner key of ours it is our node.
    #[test]
    fn confirmed_masternode_records_win_in_either_order() {
        let registration = stored(pro_reg_tx());
        let paid = reward(&[0x51], 47, 1234);
        for confirmed in [&registration, &paid] {
            let mut pending = confirmed.clone();
            pending.context = key_wallet::transaction_checking::TransactionContext::Mempool;
            assert!(!same_masternode_history(
                std::slice::from_ref(&pending),
                std::slice::from_ref(confirmed)
            ));
            assert!(same_masternode_history(
                std::slice::from_ref(confirmed),
                std::slice::from_ref(confirmed)
            ));
            for records in [[&pending, confirmed], [confirmed, &pending]] {
                if confirmed.transaction.is_coin_base() {
                    assert_eq!(last_reward(records.into_iter(), &[0x51]), Some((1234, 47)));
                } else {
                    assert_eq!(provider_txs(records.into_iter())[&confirmed.txid].0, 100);
                }
            }
        }
    }

    #[test]
    fn a_stored_registration_of_our_voting_key_is_voting_only_before_the_list() {
        let tx = pro_reg_tx();
        let records = aggregate_masternodes([(100, 1, &tx)].into_iter(), |_| {
            ListMembership::ListUnavailable
        });
        let voting: HashSet<[u8; 20]> = [records[0].voting_key_hash.expect("a voting key")].into();
        let found = |scripts: &HashSet<Vec<u8>>| {
            masternodes_of(
                &txs_of(&tx),
                None,
                None,
                &Mine {
                    voting: &voting,
                    scripts,
                },
                &[],
                dashcore::Network::Testnet,
            )
        };
        let only = found(&HashSet::new());
        assert_eq!(only.len(), 1);
        assert!(only[0].voting_only);
        assert_eq!(only[0].status, MasternodeStatus::Unknown);
        let owner = p2pkh_of(&records[0].owner_key_hash.expect("an owner key"));
        assert!(!found(&[owner].into())[0].voting_only, "our own node");
    }

    /// The phrase's voting keys are looked at up to index 19, whatever the account's pool holds
    /// (it starts with five): a node of the list whose voting key is the phrase's eighth is
    /// found by the chain as «voting only», with the right signing index. Mutant: the pool alone → red.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_node_of_the_phrases_eighth_voting_key_is_found() {
        use super::super::addresses::tests::{open_on, store_paths};
        use key_wallet::managed_account::managed_account_trait::ManagedAccountTrait;

        let paths = store_paths("masternodes-eighth-voting-key", true);
        let (chain, wallet, keys) = open_on(&paths).await;
        let account = keys
            .accounts
            .provider_voting_keys
            .as_ref()
            .expect("the voting account");
        let coin = if account.account_xpub.network == dashcore::Network::Mainnet {
            5
        } else {
            1
        };
        let path: key_wallet::DerivationPath =
            format!("m/9'/{coin}'/3'/1'/7").parse().expect("a path");
        let eighth = dashcore::PublicKey::new(keys.derive_public_key(&path).expect("a key"));
        let hash = key_hash(
            dashcore::Address::p2pkh(&eighth, account.account_xpub.network)
                .script_pubkey()
                .as_bytes(),
        )
        .expect("a key hash");
        let voting = our_voting_keys(Some(&account.account_xpub), []);
        assert_eq!(voting.len(), PHRASE_VOTING_KEYS as usize);
        assert!(voting.contains(&hash), "index 7");
        assert!(
            our_voting_keys(None, [[3; 20]]).contains(&[3; 20]),
            "the pool's too"
        );
        {
            let manager = wallet.wallet_manager().read().await;
            let (_, info) = manager.get_wallet_and_info(&wallet.wallet_id()).unwrap();
            let mut pool = info
                .core_wallet
                .accounts
                .provider_voting_keys
                .iter()
                .flat_map(|a| a.managed_account_type().all_addresses())
                .filter_map(|address| key_hash(address.script_pubkey().as_bytes()));
            assert!(
                !pool.any(|key| key == hash),
                "index 7 must be outside the initial pool"
            );
        }
        chain.set_test_masternode_list(vec![summary([1; 32], true, hash)]);
        chain.set_status(|s| {
            let done = crate::sync::Stage {
                height: 1_000,
                target: 1_000,
                done: true,
            };
            s.headers = Some(done);
            s.masternodes = Some(done);
        });
        let found = chain.masternodes(&wallet, &HashSet::new()).await;
        assert!(found.list_loaded);
        assert_eq!(found.nodes.len(), 1);
        let node = &found.nodes[0];
        assert!(node.voting_only);
        assert_eq!(node.voting_key, Some(hash));
        assert_eq!(
            node.can_vote,
            evolite_api::VotingKeySource::FromPhrase { index: 7 }
        );
        chain.stop().await;
    }

    #[test]
    fn a_p2pkh_scripts_key_hash() {
        let mut script = vec![0x76, 0xa9, 0x14];
        script.extend([5u8; 20]);
        script.extend([0x88, 0xac]);
        assert_eq!(key_hash(&script), Some([5; 20]));
        script[24] = 0x51;
        assert_eq!(key_hash(&script), None);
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
    pub(super) fn shared(reward: dashcore::ScriptBuf, refund: dashcore::ScriptBuf) -> Transaction {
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

    /// AC-T1, AC-T4: our share found by its reward address alone (the refund is not
    /// ours): 250 of 1000 DASH, the 2nd of 3, the early period to the registration's height +
    /// 1000, the others' reward addresses (an empty reward is the refund). Mutant: only the
    /// refund script compared → red.
    #[test]
    fn a_share_is_ours_by_its_reward_address_too() {
        let tx = shared(p2pkh(42), p2pkh(43));
        let mut txs = ProviderTxs::new();
        txs.insert(tx.txid(), (100, placed(1), tx));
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
        assert!(
            nobodys.is_empty(),
            "a foreign share cannot become an ordinary node"
        );
    }

    #[test]
    fn no_early_deadline_without_a_period_or_confirmed_registration_height() {
        use dashcore::transaction::TransactionPayload;
        for (blocks, location) in [
            (0, placed(1)),
            (1000, Location::Pending),
            (1000, Location::Conflict),
        ] {
            let mut reg = shared(p2pkh(42), p2pkh(43));
            let Some(TransactionPayload::ProviderRegistrationPayloadType(p)) =
                &mut reg.special_transaction_payload
            else {
                unreachable!()
            };
            p.shared_collateral.as_mut().unwrap().early_period_blocks = blocks;
            let hash = reg.txid();
            let txs = ProviderTxs::from([(hash, (100, location, reg))]);
            let share = share_of(
                &txs,
                &hash.to_byte_array(),
                &ours(&[p2pkh(43)]),
                dashcore::Network::Testnet,
                None,
            )
            .unwrap();
            assert_eq!(share.early_until, None);
        }
    }

    fn share_update(
        pro_tx: dashcore::Txid,
        share_index: u16,
        to: dashcore::ScriptBuf,
    ) -> Transaction {
        use dashcore::blockdata::transaction::special_transaction::provider_update_share::ProviderUpdateSharePayload;
        use dashcore::transaction::TransactionPayload;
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
    }

    fn destination(tag: u8) -> String {
        dashcore::Address::from_script(&p2pkh(tag), dashcore::Network::Testnet)
            .unwrap()
            .to_string()
    }

    #[test]
    fn historical_share_rewards_follow_the_address_at_the_start_of_each_block() {
        use dashcore::blockdata::transaction::special_transaction::provider_dissolve::ProviderDissolvePayload;
        use dashcore::transaction::TransactionPayload;
        use key_wallet::managed_account::transaction_record::{OutputDetail, OutputRole};
        use key_wallet::transaction_checking::{BlockInfo, TransactionContext};
        let registration = shared(p2pkh(42), p2pkh(43));
        let hash = registration.txid();
        let at = |tx, height, position| {
            let mut r = stored(tx);
            r.context = TransactionContext::InBlock(
                BlockInfo::new(
                    height,
                    dashcore::BlockHash::from_byte_array([1; 32]),
                    1_700_000_000,
                )
                .with_position(position),
            );
            r
        };
        let records = [
            stored(registration),
            at(share_update(hash, 1, p2pkh(45)), 200, 3),
            at(share_update(hash, 1, p2pkh(44)), 200, 1),
            at(share_update(hash, 1, dashcore::ScriptBuf::new()), 300, 1),
            at(
                special(TransactionPayload::ProviderDissolvePayloadType(
                    ProviderDissolvePayload {
                        version: 1,
                        pro_tx_hash: hash,
                        actor_index: 0,
                        signatures: Vec::new(),
                    },
                )),
                400,
                1,
            ),
        ];
        let mine = Mine {
            voting: &HashSet::new(),
            scripts: &ours(&[p2pkh(43)]),
        };
        let network = dashcore::Network::Testnet;
        let nodes = wallet_masternodes(&[], &records, None, &mine, network);
        let shares = ShareRewards::from_history(&nodes, &records);
        for (height, tag, matched) in [
            (100, 42, false),
            (101, 42, true),
            (200, 42, true),
            (200, 45, false),
            (201, 42, false),
            (201, 44, false),
            (201, 45, true),
            (300, 45, true),
            (301, 43, true),
            (400, 43, true),
            (401, 43, false),
            (150, 11, false),
        ] {
            let script = p2pkh(tag);
            let mut payment = at(
                reward(script.as_bytes(), 100, 1_700_000_000).transaction,
                height,
                0,
            );
            payment.output_details.push(OutputDetail {
                index: 0,
                role: OutputRole::Received,
                address: Some(dashcore::Address::from_script(&script, network).unwrap()),
                value: 100,
            });
            let mut line = crate::convert::activity(&payment, 0, false);
            crate::convert::mark_reward_with_shares(
                &mut line,
                &payment,
                &HashMap::new(),
                &shares,
                500,
            );
            assert_eq!(
                matches!(line.kind, evolite_api::ActivityKind::MasternodeReward { pro_tx: Some(ref id), .. } if id == &hash.to_string()),
                matched,
                "height {height}, destination {tag}"
            );
        }
    }

    #[test]
    fn other_participants_see_the_same_confirmed_reward_destination() {
        use dashcore::transaction::TransactionPayload;
        use key_wallet::transaction_checking::{BlockInfo, TransactionContext};

        let network = dashcore::Network::Testnet;
        let mut reg = shared(p2pkh(31), p2pkh(21));
        let Some(TransactionPayload::ProviderRegistrationPayloadType(p)) =
            &mut reg.special_transaction_payload
        else {
            panic!("a ProRegTx");
        };
        let shares = &mut p.shared_collateral.as_mut().unwrap().shares;
        shares[0].script_reward = p2pkh(30);
        shares[2].script_reward = p2pkh(32);
        let mut change = stored(share_update(reg.txid(), 1, p2pkh(41)));
        change.context = TransactionContext::InBlock(
            BlockInfo::new(
                110,
                dashcore::BlockHash::from_byte_array([1; 32]),
                1_700_000_100,
            )
            .with_position(1),
        );
        let history = [stored(reg), change];
        // The same update in both sources, this run alone, then the store alone after restart.
        for (live, saved) in [
            (&history[1..], &history[..]),
            (&history[..], &[][..]),
            (&[][..], &history[..]),
        ] {
            for (index, refund, own, others) in [
                (1, 21, 41, [30, 32]),
                (0, 10, 30, [41, 32]),
                (2, 20, 32, [30, 41]),
            ] {
                let mine = Mine {
                    scripts: &ours(&[p2pkh(refund)]),
                    voting: &HashSet::new(),
                };
                let nodes = wallet_masternodes(live, saved, None, &mine, network);
                assert_eq!(nodes.len(), 1);
                let share = nodes[0].share.as_ref().expect("our share");
                assert_eq!((share.index, share.of), (index, 3));
                assert_eq!(share.refund_address, Some(destination(refund)));
                assert_eq!(share.reward_address, Some(destination(own)));
                assert_eq!(share.others, others.map(destination), "owner {index}");
            }
        }
    }

    /// AC-T2: the latest ProUpShareTx of our share (by height, then place in the
    /// block) is where our rewards go; another share's update does not count. Mutant: the first
    /// one wins → red.
    #[test]
    fn the_latest_share_update_sets_our_reward_address() {
        let reg = shared(p2pkh(42), p2pkh(43));
        let pro_tx = reg.txid();
        let update = |index, to| share_update(pro_tx, index, to);
        let mut txs = ProviderTxs::new();
        txs.insert(reg.txid(), (100, placed(1), reg));
        for (at, tx) in [
            ((200, 5), update(1, p2pkh(60))),
            ((200, 2), update(1, p2pkh(61))),
            ((150, 9), update(1, p2pkh(62))),
            ((300, 0), update(0, p2pkh(63))),
        ] {
            txs.insert(tx.txid(), (at.0, placed(at.1), tx));
        }
        let scripts = ours(&[p2pkh(42)]);
        let mine = Mine {
            voting: &HashSet::new(),
            scripts: &scripts,
        };
        let found = masternodes_of(&txs, None, None, &mine, &[], dashcore::Network::Testnet);
        assert_eq!(
            found[0].share.as_ref().unwrap().reward_address,
            Some(destination(60))
        );
        // Share 0 sees the same winning update and share 2's refund (empty reward).
        let peers = |txs: &ProviderTxs| {
            share_of(
                txs,
                &pro_tx.to_byte_array(),
                &ours(&[p2pkh(10)]),
                dashcore::Network::Testnet,
                None,
            )
            .unwrap()
            .others
        };
        assert_eq!(peers(&txs), [destination(60), destination(20)]);
        // A later valid update cannot make an impossible earlier update trustworthy.
        for (height, pos) in [(99, 2), (100, 0), (100, 1)] {
            let invalid = update(1, p2pkh(65));
            let id = invalid.txid();
            txs.insert(id, (height, placed(pos), invalid));
            let nodes = masternodes_of(&txs, None, None, &mine, &[], dashcore::Network::Testnet);
            assert!(nodes[0].share.as_ref().unwrap().reward_address.is_none());
            txs.remove(&id);
        }
        let unknown = update(1, p2pkh(64));
        txs.insert(
            unknown.txid(),
            (
                200,
                Location::Block(dashcore::BlockHash::from_byte_array([2; 32]), None),
                unknown,
            ),
        );
        let ambiguous = masternodes_of(&txs, None, None, &mine, &[], dashcore::Network::Testnet);
        // Ambiguity must not bring back share 1's original reward for its neighbours.
        assert_eq!(peers(&txs), [destination(20)]);
        assert!(
            ambiguous[0]
                .share
                .as_ref()
                .unwrap()
                .reward_address
                .is_none()
        );
    }

    /// AC-T3: a ProDisTx of the node: «Dissolved». Mutant: the ProDisTx ignored → red.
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
        txs.insert(reg.txid(), (100, placed(1), reg));
        let id = gone.txid();
        txs.insert(id, (0, Location::Pending, gone));
        let mine = Mine {
            voting: &HashSet::new(),
            scripts: &ours(&[p2pkh(43)]),
        };
        let pending = masternodes_of(&txs, None, None, &mine, &[], dashcore::Network::Testnet);
        assert_ne!(pending[0].status, MasternodeStatus::Dissolved);
        let row = txs.get_mut(&id).unwrap();
        row.0 = 500;
        row.1 = placed(1);
        let found = masternodes_of(
            &txs,
            Some(&[]),
            Some(1_000),
            &mine,
            &[],
            dashcore::Network::Testnet,
        );
        assert_eq!(found[0].status, MasternodeStatus::Dissolved);
    }

    /// AC-T5: v24 by checked data only — a coinbase of version 4 or later, or a v3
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
    #[test]
    fn shared_exit_uses_the_chainlocked_registration_height_in_either_order() {
        use key_wallet::transaction_checking::{BlockInfo, TransactionContext};
        let stale = stored(pro_reg_tx());
        let hash = stale.txid;
        let mut current = stale.clone();
        assert!(confirmed_registration([&stale].into_iter(), hash).is_err());
        let other = BlockInfo::new(108, dashcore::BlockHash::from_byte_array([2; 32]), 123);
        current.context = TransactionContext::InBlock(other);
        for records in [[&stale, &current], [&current, &stale]] {
            assert!(confirmed_registration(records.into_iter(), hash).is_err());
        }
        current.context = TransactionContext::InChainLockedBlock(other);
        for records in [[&stale, &current], [&current, &stale]] {
            assert_eq!(
                confirmed_registration(records.into_iter(), hash).unwrap().1,
                108
            );
        }
        let mut incompatible = stale;
        incompatible.context =
            TransactionContext::InChainLockedBlock(*incompatible.context.block_info().unwrap());
        for records in [[&incompatible, &current], [&current, &incompatible]] {
            assert!(confirmed_registration(records.into_iter(), hash).is_err());
        }
    }
}

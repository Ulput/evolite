//! Incremental reads of the Core budget, anchored to the active, verified tip.
mod snapshot;
mod synchronization;
pub(super) mod terminal;
#[cfg(test)]
mod tests;

use std::collections::{HashMap, HashSet};
use std::net::SocketAddr;
use std::str::FromStr;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use evolite_api::features::Feature;
use evolite_api::{
    BudgetError, BudgetOutcome, BudgetPeers, CollateralProofView, CollateralReason,
    CoreBudgetStatus, CoreError, Masternode, VotingKeySource,
};
use evolite_gov::{GovernanceObject, VoteOutcome};

use super::outpoints::{self, Index, Tip};
use super::store::OutpointRecord;
use super::{GovernanceService, Hash, db_error, gate, peers};
use crate::chain::Chain;

#[derive(Default)]
pub(super) struct SyncState {
    tip: Option<Tip>,
    vote_scope: Option<Hash>,
    published_tip: Option<Tip>,
    proofs: HashMap<Hash, CollateralProofView>,
    attempts: HashMap<Hash, Instant>,
    vote_attempts: HashMap<Hash, Instant>,
    object_sync: Option<Instant>,
    objects_complete: bool,
    synced_votes: HashMap<Hash, u8>,
    last_connect: Option<Instant>,
}

impl SyncState {
    fn invalidate_sources(&mut self) {
        self.object_sync = None;
        self.objects_complete = false;
        self.synced_votes.clear();
    }

    fn record_vote_round(&mut self, hash: Hash, complete: bool, peers: u8) {
        self.vote_attempts.insert(hash, Instant::now());
        if complete && peers >= 2 {
            self.synced_votes.insert(hash, peers);
        } else {
            self.synced_votes.remove(&hash);
        }
    }
}

pub(super) fn now() -> Result<i64, CoreError> {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()
        .and_then(|time| i64::try_from(time.as_secs()).ok())
        .ok_or(CoreError::Budget(BudgetError::ClockSkew))
}

pub(super) fn hex(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let mut result = String::with_capacity(bytes.len() * 2);
    for &byte in bytes {
        result.push(DIGITS[usize::from(byte >> 4)] as char);
        result.push(DIGITS[usize::from(byte & 15)] as char);
    }
    result
}

pub(super) fn display(hash: Hash) -> String {
    dashcore::Txid::from_byte_array(hash).to_string()
}

pub(super) fn hash_from_display(text: &str) -> Option<Hash> {
    let bytes = dashcore::Txid::from_str(text).ok()?.to_byte_array();
    (display(bytes) == text).then_some(bytes)
}

// A cleared network vote remains current for ordering and cooldown, but is
// neither an active user choice nor a weighted abstention.
pub(super) fn public_outcome(outcome: VoteOutcome) -> Option<BudgetOutcome> {
    match outcome {
        VoteOutcome::None => None,
        VoteOutcome::Yes => Some(BudgetOutcome::Yes),
        VoteOutcome::No => Some(BudgetOutcome::No),
        VoteOutcome::Abstain => Some(BudgetOutcome::Abstain),
    }
}

pub(super) fn endpoints(index: &Index, nodes: &[Masternode]) -> (Vec<SocketAddr>, Vec<SocketAddr>) {
    let owned: HashSet<_> = nodes
        .iter()
        .filter_map(|n| hash_from_display(&n.pro_tx))
        .collect();
    let mut own: Vec<_> = nodes
        .iter()
        .filter_map(|n| n.service.as_deref()?.parse().ok())
        .collect();
    let mut verified = Vec::new();
    for member in &index.members {
        if let Some(addr) = member.endpoint {
            if owned.contains(&member.pro_tx_hash) {
                own.push(addr);
            } else if member.active {
                verified.push(addr);
            }
        }
    }
    (verified, own)
}

impl GovernanceService {
    /// Inspect only this wallet's durable receipts. Opening the wallet must
    /// never replay a vote or contact the network to decide whether to resume.
    pub fn has_pending_votes(&self) -> Result<bool, CoreError> {
        self.store
            .has_pending_votes(&self.wallet_id)
            .map_err(db_error)
    }

    pub(super) fn peer_readiness(&mut self) {
        let all = self.session.peer_count();
        let announce = self.session.announce_endpoints().len();
        self.snapshot.peers.announce_ready = u8::try_from(announce).ok();
        self.snapshot.peers.echo_ready = u8::try_from(all.saturating_sub(announce)).ok();
    }

    pub(super) fn budget_tip(&self) -> Option<Tip> {
        self.sync_state.published_tip
    }

    /// An absent proposal requests the whole list. A targeted refresh prioritizes
    /// that object without discarding other proofs or sending another signature.
    pub async fn refresh(
        &mut self,
        chain: &Chain,
        nodes: &[Masternode],
        proposal: Option<&str>,
        retry: bool,
    ) -> Result<(), CoreError> {
        gate(self.network, Feature::GovernanceRead)?;
        let target = proposal
            .map(|text| hash_from_display(text).ok_or(CoreError::Budget(BudgetError::Malformed)))
            .transpose()?;
        self.sync_state.published_tip = None;
        let result = self.refresh_at_tip(chain, nodes, target, retry).await;
        if let Err(CoreError::Budget(error)) = &result {
            self.mark_offline(*error);
            if self.snapshot.proposals.is_empty() {
                self.restore_cache(nodes)?;
            }
        }
        result
    }

    pub(super) fn mark_offline(&mut self, error: BudgetError) {
        self.invalidate_plan();
        self.sync_state.tip = None;
        self.sync_state.vote_scope = None;
        self.sync_state.published_tip = None;
        self.sync_state.proofs.clear();
        self.sync_state.invalidate_sources();
        self.snapshot.status = match error {
            BudgetError::Syncing | BudgetError::Changed => CoreBudgetStatus::Syncing,
            _ => CoreBudgetStatus::Unavailable,
        };
        self.snapshot.offline = true;
        self.snapshot.last_error = Some(error);
        self.snapshot.clock = None;
        self.snapshot.peers = BudgetPeers::default();
        if error == BudgetError::NoPeers {
            self.peer_readiness();
        }
        self.snapshot.verified_peers = 0;
        for node in &mut self.snapshot.my_nodes {
            node.active = false;
            node.outpoint_proven = false;
            node.can_vote = VotingKeySource::No;
        }
        for row in &mut self.snapshot.proposals {
            row.verified = false;
            row.voting_open = false;
            row.passing = false;
            row.tally.complete = false;
            row.vote_disabled_reason = Some(error);
            row.collateral = CollateralProofView::Pending {
                reason: CollateralReason::Syncing,
                confirmations: None,
            };
        }
    }

    fn set_index(&mut self, index: &Index) -> Result<(), CoreError> {
        let tip = index.tip;
        let scope = synchronization::vote_scope(index);
        if self.sync_state.tip != Some(tip) || self.sync_state.vote_scope != Some(scope) {
            self.sync_state.proofs.clear();
            self.sync_state.synced_votes.clear();
            self.sync_state.tip = Some(tip);
            self.sync_state.vote_scope = Some(scope);
            self.invalidate_plan();
        }
        self.store.set_tip(tip.height, tip.hash).map_err(db_error)?;
        let rows: Vec<_> = index
            .members
            .iter()
            .filter_map(|member| {
                Some(OutpointRecord {
                    outpoint: member.outpoint?,
                    pro_tx_hash: member.pro_tx_hash,
                    voting_key_id: member.voting_key_id,
                    operator_key: member.operator_key,
                    is_evonode: member.is_evonode,
                    active: member.active,
                    checked_height: tip.height,
                })
            })
            .collect();
        self.store
            .replace_outpoints(tip.hash, &rows)
            .map_err(db_error)?;
        Ok(())
    }

    pub(super) async fn peer_candidates(
        &mut self,
        chain: &Chain,
        index: &Index,
        nodes: &[Masternode],
    ) -> Result<(Vec<SocketAddr>, Vec<SocketAddr>), CoreError> {
        let (mut verified, mut own) = endpoints(index, nodes);
        for peer in chain.core_peers().await {
            own.push(
                peer.address
                    .parse()
                    .map_err(|_| CoreError::Budget(BudgetError::NoPeers))?,
            );
        }
        verified.retain(|addr| peers::eligible(self.network, *addr, &own));
        self.verifier.set_peers(index.tip, &verified);
        let before = self.session.peer_count();
        self.session.retain_verified(&verified, &own);
        if self.session.peer_count() != before {
            self.sync_state.invalidate_sources();
        }
        Ok((verified, own))
    }

    async fn connect(
        &mut self,
        chain: &Chain,
        index: &Index,
        nodes: &[Masternode],
    ) -> Result<(), CoreError> {
        let (verified, own) = self.peer_candidates(chain, index, nodes).await?;
        // Core suppresses previously announced inventory on a live socket.
        // A fresh object round therefore needs a fresh set of connections.
        let rotate = self.sync_state.object_sync.is_some_and(|last| {
            last.elapsed() >= Duration::from_secs(self.params.fulfill_request_expire as u64)
        });
        if rotate
            || (!self.session.ready()
                && self
                    .sync_state
                    .last_connect
                    .is_none_or(|last| last.elapsed() >= Duration::from_secs(30)))
        {
            self.sync_state.last_connect = Some(Instant::now());
            self.sync_state.invalidate_sources();
            self.session
                .connect(&verified, &own, index.tip.height)
                .await
                .map_err(|_| CoreError::Budget(BudgetError::NoPeers))?;
        }
        if self.session.peer_count() == 0 {
            return Err(CoreError::Budget(BudgetError::NoPeers));
        }
        Ok(())
    }

    async fn refresh_at_tip(
        &mut self,
        chain: &Chain,
        nodes: &[Masternode],
        target: Option<Hash>,
        retry: bool,
    ) -> Result<(), CoreError> {
        let index = outpoints::load(chain)
            .await
            .ok_or(CoreError::Budget(BudgetError::Syncing))?;
        self.connect(chain, &index, nodes).await?;
        self.set_index(&index)?;
        let at = now()?;
        // Never let an incorrect computer clock delete the active chain's public cache.
        self.store.prune(index.tip.time.min(at)).map_err(db_error)?;
        let connected = self.session.peer_count();
        let updates = self.read_objects(at).await?;
        let objects = self.visible_objects(at)?;
        let live: HashSet<_> = objects.iter().map(GovernanceObject::hash).collect();
        self.sync_state
            .synced_votes
            .retain(|hash, _| live.contains(hash));
        self.sync_state
            .vote_attempts
            .retain(|hash, _| live.contains(hash));
        self.accept_updates(&index, &live, updates, at)?;
        self.check_objects(chain, &index, nodes, &objects, target, retry)
            .await?;
        if self.session.peer_count() == 0 {
            return Err(CoreError::Budget(BudgetError::NoPeers));
        }
        if self.session.peer_count() != connected {
            self.sync_state.invalidate_sources();
        }
        if outpoints::tip(chain).await != Some(index.tip) {
            return Err(CoreError::Budget(BudgetError::Changed));
        }
        let finished = now()?;
        self.build_snapshot(&index, nodes, finished)?;
        self.store
            .finish_sync(index.tip.hash, finished)
            .map_err(db_error)?;
        self.snapshot.last_synced_at = Some(finished);
        self.sync_state.published_tip = Some(index.tip);
        Ok(())
    }
}

use std::collections::HashSet;
use std::time::{Duration, Instant};

use evolite_api::{
    BudgetError, CollateralProofView as View, CollateralReason, CoreError, Masternode,
};
use evolite_gov::{GovernanceObject, GovernanceVote, VoteSignal, validate_proposal};
use sha2::{Digest, Sha256};

use super::super::collateral::Proof;
use super::super::outpoints::{Index, Tip};
use super::super::store::{ProofRecord, StoreError, VoteState};
use super::super::{GovernanceService, Hash, db_error, tally_view};
use super::now;
use crate::chain::Chain;

// Bound each pass even when the object inventory is full of plausible but
// unprovable proposals. Earlier failed probes must not starve fresh arrivals.
const PROBES_PER_PASS: usize = 8;
const VOTE_BATCHES_PER_PASS: usize = 8;
const MAX_ORPHANS_PER_PASS: usize = 2_000;
const PASS_BUDGET: Duration = Duration::from_secs(40);

/// A claim can become provable without the tip changing. Bind rejections to
/// the complete voting-key mapping, including unresolved registrations.
pub(super) fn vote_scope(index: &Index) -> Hash {
    let mut members: Vec<_> = index.members.iter().collect();
    members.sort_unstable_by_key(|member| member.pro_tx_hash);
    let mut scope = Sha256::new()
        .chain_update(b"governance/verified-voting-index")
        .chain_update(index.tip.hash);
    for member in members {
        scope.update(member.pro_tx_hash);
        scope.update(member.voting_key_id);
        scope.update([u8::from(member.outpoint.is_some())]);
        if let Some(point) = member.outpoint {
            scope.update(<[u8; 36]>::from(point));
        }
    }
    scope.finalize().into()
}

fn scoped_rejection(scope: Hash, digest: Hash) -> Hash {
    Sha256::new()
        .chain_update(b"governance/invalid-at-index")
        .chain_update(scope)
        .chain_update(digest)
        .finalize()
        .into()
}

pub(super) fn fingerprint(object: &GovernanceObject) -> Result<Hash, CoreError> {
    let bytes = object
        .encode()
        .map_err(|_| CoreError::Budget(BudgetError::Malformed))?;
    Ok(Sha256::digest(bytes).into())
}

impl GovernanceService {
    pub(super) async fn read_objects(&mut self, at: i64) -> Result<Vec<GovernanceVote>, CoreError> {
        let state = &mut self.sync_state;
        let mut objects = Vec::new();
        if state.object_sync.is_none_or(|last| {
            last.elapsed() >= Duration::from_secs(self.params.fulfill_request_expire as u64)
        }) {
            let batch = self.session.sync_objects().await;
            state.object_sync = Some(Instant::now());
            state.objects_complete =
                batch.complete && batch.responded >= 2 && batch.rejected.is_empty();
            for digest in batch.rejected {
                self.store.reject(digest, at).map_err(db_error)?;
            }
            state.synced_votes.clear();
            self.snapshot.peers.object_peers = batch.responded;
            objects = batch.items;
        }
        let updates = self.session.poll().await;
        state.objects_complete &= updates.complete && updates.rejected.is_empty();
        for digest in updates.rejected {
            self.store.reject(digest, at).map_err(db_error)?;
        }
        if self.session.peer_count() == 0 {
            return Err(CoreError::Budget(BudgetError::NoPeers));
        }
        objects.extend(updates.objects);
        for object in objects {
            if !object.is_proposal() {
                continue;
            }
            let digest = fingerprint(&object)?;
            if self.store.is_rejected(digest).map_err(db_error)? {
                continue;
            }
            let Ok(fields) = validate_proposal(&object.data, self.network, at, false, true) else {
                self.store.reject(digest, at).map_err(db_error)?;
                continue;
            };
            if fields.end_epoch <= at {
                continue;
            }
            match self.store.save_object(&object, fields.end_epoch, at) {
                Ok(()) => {}
                Err(StoreError::Capacity) => {
                    state.objects_complete = false;
                    break;
                }
                Err(error) => return Err(db_error(error)),
            }
        }
        Ok(updates.votes)
    }

    fn reconsider(&self, index: &Index, hash: Hash, at: i64) -> Result<(), CoreError> {
        for row in self.store.votes(hash).map_err(db_error)? {
            let state = tally_view::classify(self.network, index, hash, &row.vote, at);
            if state != row.state {
                self.store
                    .reclassify_vote(&row.vote, state)
                    .map_err(db_error)?;
            }
        }
        Ok(())
    }

    /// Invalid individual votes reduce the completeness of a round. A local
    /// storage failure, unlike peer input, must interrupt the whole update.
    fn ingest(&self, index: &Index, vote: &GovernanceVote, at: i64) -> Result<bool, CoreError> {
        if vote.signal != VoteSignal::Funding {
            return Ok(true);
        }
        let Ok(raw) = vote.encode() else {
            return Ok(false);
        };
        let digest: Hash = Sha256::digest(raw).into();
        if self.store.is_rejected(digest).map_err(db_error)? {
            return Ok(false);
        }
        if vote.signature.len() != 65 {
            self.store.reject(digest, at).map_err(db_error)?;
            return Ok(false);
        }
        // A future timestamp can become valid at this very tip. Do not write
        // a rejection that would survive the clock catching up.
        if !vote.valid_at(at) {
            return Ok(false);
        }
        let scope = self
            .sync_state
            .vote_scope
            .ok_or(CoreError::Budget(BudgetError::Syncing))?;
        let scoped = scoped_rejection(scope, digest);
        if self.store.is_rejected(scoped).map_err(db_error)? {
            return Ok(false);
        }
        let state = tally_view::classify(self.network, index, vote.parent_hash, vote, at);
        match state {
            VoteState::WrongKey | VoteState::Stale => {
                self.store.reject(scoped, at).map_err(db_error)?;
                Ok(false)
            }
            VoteState::Malformed => {
                self.store.reject(digest, at).map_err(db_error)?;
                Ok(false)
            }
            VoteState::Verified | VoteState::UnresolvedOutpoint => {
                self.store.save_vote(vote, state, at).map_err(db_error)?;
                Ok(true)
            }
        }
    }

    pub(super) fn accept_updates(
        &mut self,
        index: &Index,
        live: &HashSet<Hash>,
        votes: Vec<GovernanceVote>,
        at: i64,
    ) -> Result<(), CoreError> {
        let mut orphans = 0;
        let mut checked = HashSet::new();
        for vote in votes {
            if vote.signal != VoteSignal::Funding {
                continue;
            }
            if live.contains(&vote.parent_hash) {
                if checked.insert(vote.parent_hash) {
                    self.reconsider(index, vote.parent_hash, at)?;
                }
                if !self.ingest(index, &vote, at)? {
                    self.sync_state.synced_votes.remove(&vote.parent_hash);
                }
            } else if orphans < MAX_ORPHANS_PER_PASS && vote.signature.len() == 65 {
                match self.store.stash_orphan(&vote, at) {
                    Ok(()) => orphans += 1,
                    Err(StoreError::Capacity) => orphans = MAX_ORPHANS_PER_PASS,
                    Err(error) => return Err(db_error(error)),
                }
            }
        }
        Ok(())
    }

    pub(in crate::governance) async fn probe(
        &mut self,
        chain: &Chain,
        object: &GovernanceObject,
        tip: Tip,
        at: i64,
    ) -> Result<View, CoreError> {
        let first = self.store.first_seen(object.hash()).map_err(db_error)?;
        // A fallback borrows an existing governance connection. A failed
        // exchange can remove that peer, invalidating the previous readiness.
        let before = self.session.peer_count();
        let result = self
            .verifier
            .verify(chain, &mut self.session, object, first, tip)
            .await;
        if self.session.peer_count() != before {
            self.sync_state.invalidate_sources();
            self.peer_readiness();
        }
        let view = match result {
            Proof::Verified(evidence) => {
                if evidence.checked_anchor != tip.hash
                    || evidence.object_hash != object.hash()
                    || evidence.txid != object.collateral_hash
                    || evidence.amount < self.params.proposal_fee
                    || evidence.confirmations < self.params.fee_confirmations
                    || tip
                        .height
                        .checked_sub(evidence.height)
                        .and_then(|n| n.checked_add(1))
                        != Some(evidence.confirmations)
                {
                    return Err(CoreError::Budget(BudgetError::UnprovenCollateral));
                }
                let row = ProofRecord {
                    object_hash: evidence.object_hash,
                    txid: evidence.txid,
                    block_hash: evidence.block_hash,
                    height: evidence.height,
                    vout: evidence.vout,
                    amount: evidence.amount,
                    checked_anchor: evidence.checked_anchor,
                    checked_at: at,
                };
                self.store.save_proof(object, &row).map_err(db_error)?;
                View::Verified {
                    block_height: row.height,
                    confirmations: evidence.confirmations,
                }
            }
            Proof::Pending(count) => View::Pending {
                reason: CollateralReason::Confirming,
                confirmations: Some(count),
            },
            Proof::NotLocated => View::NotProven {
                reason: CollateralReason::NotLocated,
            },
            Proof::NotProven => View::NotProven {
                reason: CollateralReason::Invalid,
            },
            Proof::Unavailable => View::Unavailable {
                retry_at: at.saturating_add(30),
            },
        };
        Ok(view)
    }

    pub(in crate::governance) fn proof_view(
        &self,
        object: &GovernanceObject,
    ) -> Result<View, CoreError> {
        let digest = fingerprint(object)?;
        Ok(self
            .sync_state
            .proofs
            .get(&digest)
            .copied()
            .unwrap_or(View::Pending {
                reason: CollateralReason::Syncing,
                confirmations: None,
            }))
    }

    async fn read_votes(
        &mut self,
        chain: &Chain,
        index: &Index,
        hash: Hash,
        at: i64,
        force: bool,
    ) -> Result<(), CoreError> {
        self.reconsider(index, hash, at)?;
        self.check_pending(chain, index, hash).await?;
        for vote in self.store.orphans(hash, at).map_err(db_error)? {
            if !self.ingest(index, &vote, at)? {
                self.sync_state.synced_votes.remove(&hash);
            }
        }
        if force || !self.sync_state.synced_votes.contains_key(&hash) {
            let batch = self.session.sync_votes(hash).await;
            let mut complete = batch.complete && batch.rejected.is_empty();
            for digest in batch.rejected {
                self.store.reject(digest, at).map_err(db_error)?;
            }
            for vote in batch.items {
                if vote.parent_hash == hash {
                    complete &= self.ingest(index, &vote, at)?;
                } else {
                    complete = false;
                }
            }
            self.sync_state
                .record_vote_round(hash, complete, batch.responded);
        }
        Ok(())
    }

    pub(super) async fn check_objects(
        &mut self,
        chain: &Chain,
        index: &Index,
        nodes: &[Masternode],
        objects: &[GovernanceObject],
        target: Option<Hash>,
        retry: bool,
    ) -> Result<(), CoreError> {
        let started = Instant::now();
        let order = self.sync_state.probe_order(objects, target)?;
        let mut checks = 0;
        let mut rounds = 0;
        let mut verified = HashSet::new();
        let mut ready = Vec::new();
        for (position, digest) in order {
            let object = &objects[position];
            let hash = object.hash();
            if verified.contains(&hash) {
                continue;
            }
            let force = retry && target.is_none_or(|id| id == hash);
            let mut proof = self.proof_view(object)?;
            let due = state_due(self.sync_state.attempts.get(&digest));
            if checks < PROBES_PER_PASS
                && started.elapsed() < PASS_BUDGET
                && (force || (due && !matches!(proof, View::Verified { .. })))
            {
                checks += 1;
                self.sync_state.attempts.insert(digest, Instant::now());
                self.peer_candidates(chain, index, nodes).await?;
                proof = self.probe(chain, object, index.tip, now()?).await?;
                self.sync_state.proofs.insert(digest, proof);
            }
            if matches!(proof, View::Verified { .. }) && verified.insert(hash) {
                ready.push((hash, force));
            }
        }
        ready.sort_by_key(|(hash, _)| {
            (
                Some(*hash) != target,
                self.sync_state.vote_attempts.get(hash).copied(),
            )
        });
        for (hash, force) in ready {
            if rounds >= VOTE_BATCHES_PER_PASS || started.elapsed() >= PASS_BUDGET {
                break;
            }
            let pending = self
                .store
                .own_votes(&self.wallet_id, hash)
                .map_err(db_error)?
                .iter()
                .any(|v| !v.observed);
            if pending || force || !self.sync_state.synced_votes.contains_key(&hash) {
                rounds += 1;
                self.sync_state.vote_attempts.insert(hash, Instant::now());
                self.read_votes(chain, index, hash, now()?, force).await?;
            }
        }
        Ok(())
    }
}

impl super::SyncState {
    pub(super) fn probe_order(
        &mut self,
        objects: &[GovernanceObject],
        target: Option<Hash>,
    ) -> Result<Vec<(usize, Hash)>, CoreError> {
        let mut order = objects
            .iter()
            .enumerate()
            .map(|(i, obj)| Ok((i, fingerprint(obj)?)))
            .collect::<Result<Vec<_>, CoreError>>()?;
        let digests: HashSet<_> = order.iter().map(|(_, digest)| *digest).collect();
        self.proofs.retain(|digest, _| digests.contains(digest));
        self.attempts.retain(|digest, _| digests.contains(digest));
        order.sort_by_cached_key(|(i, digest)| {
            (
                Some(objects[*i].hash()) != target,
                self.attempts.get(digest).copied(),
            )
        });
        Ok(order)
    }
}

fn state_due(last: Option<&Instant>) -> bool {
    last.is_none_or(|time| time.elapsed() >= Duration::from_secs(30))
}

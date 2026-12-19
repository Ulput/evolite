use std::collections::HashSet;

use evolite_api::{
    BudgetError, BudgetOutcome, BudgetOwnVoteStatus, BudgetOwnVoteSummary, BudgetProposal,
    BudgetTally, BudgetVoteStatus, BudgetVotingNode, CollateralProofView as View, CoreBudgetClock,
    CoreBudgetStatus, CoreError, Masternode, VotingKeySource,
};
use evolite_gov::{
    GovernanceObject, GovernanceParams, GovernanceVote, estimate_block_time, nearest_superblocks,
    payments_requested, validate_proposal, voting_cutoff, voting_weight,
};

use super::super::outpoints::{Index, Member, Tip};
use super::super::store::{OwnVote, VoteState};
use super::super::{GovernanceService, Hash, db_error, tally_view};
use super::{display, hash_from_display, hex, public_outcome};

pub(super) fn clock(params: &GovernanceParams, tip: Tip) -> Option<CoreBudgetClock> {
    let pair = nearest_superblocks(params, tip.height).ok()?;
    let cutoff = voting_cutoff(params, pair.next).ok()?;
    Some(CoreBudgetClock {
        last_superblock: pair.last,
        next_superblock: pair.next,
        voting_cutoff: cutoff,
        voting_open: tip.height < cutoff,
        eta: estimate_block_time(pair.next, tip.height, tip.time).ok()?,
    })
}

fn wallet_node(index: &Index, node: &Masternode) -> BudgetVotingNode {
    let member = hash_from_display(&node.pro_tx).and_then(|id| index.by_pro_tx(&id));
    let proven = member.is_some_and(|m| m.outpoint.is_some());
    let matching = member.is_some_and(|m| Some(m.voting_key_id) == node.voting_key);
    BudgetVotingNode {
        pro_tx: node.pro_tx.clone(),
        weight: member.map(|m| voting_weight(m.is_evonode)),
        active: member.is_some_and(|m| m.active),
        can_vote: if proven && matching {
            node.can_vote
        } else {
            VotingKeySource::No
        },
        outpoint_proven: proven,
        // Time and choice are scoped to a proposal, never a global limit for a node.
        last_vote_time: None,
        next_change_at: None,
        already_voted: None,
    }
}

fn accumulate(
    previous: &mut Option<BudgetOutcome>,
    weight: &mut u32,
    vote: BudgetOutcome,
    votes: u32,
) {
    if *weight == 0 {
        *previous = Some(vote);
    } else if *previous != Some(vote) {
        *previous = None;
    }
    *weight = weight.saturating_add(votes);
}

struct CurrentVotes<'a> {
    index: &'a Index,
    proposal: Hash,
    votes: &'a [GovernanceVote],
    own: &'a [OwnVote],
    at: i64,
    network: dashcore::Network,
}

impl CurrentVotes<'_> {
    fn for_node(
        &self,
        node: &BudgetVotingNode,
        summary: &mut BudgetOwnVoteSummary,
    ) -> Option<BudgetOwnVoteStatus> {
        let member = self.index.by_pro_tx(&hash_from_display(&node.pro_tx)?)?;
        let point = member.outpoint?;
        let weight = voting_weight(member.is_evonode);
        let current = self.votes.iter().find(|vote| {
            vote.outpoint == point
                && tally_view::classify(self.network, self.index, self.proposal, vote, self.at)
                    == VoteState::Verified
        });
        let saved = self.own.iter().find(|vote| vote.outpoint == point);
        let pending = saved.filter(|v| {
            !v.observed && current.is_none_or(|old| (v.time, v.outcome) > (old.time, old.outcome))
        });
        let current_choice = current.and_then(|v| public_outcome(v.outcome));
        if let Some(choice) = current_choice {
            accumulate(
                &mut summary.outcome,
                &mut summary.confirmed_weight,
                choice,
                weight,
            );
        }
        // A cleared network vote has a timestamp and cooldown but no selectable answer.
        let time = pending
            .map(|v| v.time)
            .or_else(|| current.map(|v| v.time))?;
        let latest = saved.map_or(time, |v| v.sent_at.max(time));
        let next = latest.saturating_add(evolite_gov::UPDATE_MIN);
        summary.next_change_at = summary.next_change_at.max(Some(next));
        let (choice, vote_hash, status, receipt) = if let Some(vote) = pending {
            let choice = public_outcome(vote.outcome)?;
            accumulate(
                &mut summary.pending,
                &mut summary.pending_weight,
                choice,
                weight,
            );
            let status = if vote.accepted > 0 {
                BudgetVoteStatus::Sent
            } else {
                BudgetVoteStatus::Pending
            };
            (choice, vote.vote_hash, status, Some(vote))
        } else {
            let vote = current?;
            let own = saved.filter(|v| v.observed && v.vote_hash == vote.vote_hash());
            (
                current_choice?,
                vote.vote_hash(),
                BudgetVoteStatus::Confirmed,
                own,
            )
        };
        Some(BudgetOwnVoteStatus {
            proposal: display(self.proposal),
            vote_hash: display(vote_hash),
            pro_tx: node.pro_tx.clone(),
            outcome: choice,
            previous: pending.and(current_choice),
            time,
            next_change_at: next,
            status,
            accepted_peers: receipt.map_or(0, |v| v.accepted),
            confirmed_peers: receipt.map_or(0, |v| v.confirmed),
        })
    }
}

impl GovernanceService {
    fn proposal_view(
        &self,
        object: &GovernanceObject,
        at: i64,
        open: bool,
    ) -> Option<BudgetProposal> {
        let fields = validate_proposal(&object.data, self.network, at, true, true).ok()?;
        let collateral = self.proof_view(object).ok()?;
        let verified = matches!(collateral, View::Verified { .. });
        let reason = if !verified {
            Some(BudgetError::UnprovenCollateral)
        } else if !open || fields.end_epoch <= at {
            Some(BudgetError::Ended)
        } else {
            None
        };
        Some(BudgetProposal {
            hash: display(object.hash()),
            parent_hash: display(object.parent_hash),
            revision: object.revision,
            time_i64: object.time,
            name: fields.name,
            url: fields.url,
            payment_address: fields.payment_address,
            payment_amount: i64::try_from(fields.payment_amount).ok()?,
            payments_requested: payments_requested(
                fields.start_epoch,
                fields.end_epoch,
                self.params.superblock_cycle,
            )
            .ok()?,
            start_epoch: fields.start_epoch,
            end_epoch: fields.end_epoch,
            data_json: String::from_utf8(object.data.clone()).ok()?,
            data_hex: hex(&object.data),
            collateral_txid: display(object.collateral_hash),
            collateral,
            tally: BudgetTally::default(),
            passing: false,
            voting_open: reason.is_none(),
            vote_disabled_reason: reason,
            my_vote: None,
            verified,
        })
    }

    pub(in crate::governance) fn update_tally(
        &mut self,
        index: &Index,
        hash: Hash,
        at: i64,
    ) -> Result<(), CoreError> {
        let text = display(hash);
        let votes: Vec<_> = self
            .store
            .votes(hash)
            .map_err(db_error)?
            .into_iter()
            .map(|record| record.vote)
            .collect();
        let own = self
            .store
            .own_votes(&self.wallet_id, hash)
            .map_err(db_error)?;
        let tally = tally_view::tally(self.network, index, hash, &votes, at)
            .ok_or(CoreError::Budget(BudgetError::Malformed))?;
        let current = CurrentVotes {
            index,
            proposal: hash,
            votes: &votes,
            own: &own,
            at,
            network: self.network,
        };
        let snapshot = &mut self.snapshot;
        let row = snapshot
            .proposals
            .iter_mut()
            .find(|row| row.hash == text)
            .ok_or(CoreError::Budget(BudgetError::Changed))?;
        let mut summary = BudgetOwnVoteSummary::default();
        snapshot.my_votes.retain(|v| v.proposal != text);
        for node in &snapshot.my_nodes {
            if let Some(status) = current.for_node(node, &mut summary) {
                snapshot.my_votes.push(status);
            }
        }
        row.my_vote = summary.next_change_at.is_some().then_some(summary);
        row.passing = row.verified && tally.passing;
        row.tally = BudgetTally {
            yes: tally.yes,
            no: tally.no,
            abstain: tally.abstain,
            absolute_yes: tally.absolute_yes,
            threshold: tally.threshold,
            valid_weighted: tally.valid_weighted,
            voters_regular: tally.voters_regular,
            voters_evo: tally.voters_evo,
            unresolved_votes: tally.unresolved_votes,
            inactive_votes: tally.inactive_votes,
            complete: row.verified
                && tally.complete
                && self.sync_state.objects_complete
                && self.sync_state.synced_votes.contains_key(&hash),
        };
        snapshot.peers.confirmed_peers = snapshot
            .my_votes
            .iter()
            .map(|vote| vote.confirmed_peers)
            .max()
            .unwrap_or_default(); // default-ok: no local votes means no observed echoes
        Ok(())
    }

    fn populate_rows(
        &mut self,
        index: &Index,
        nodes: &[Masternode],
        at: i64,
        open: bool,
    ) -> Result<(), CoreError> {
        let mut unique = HashSet::new();
        let mut keys = Vec::new();
        let mut rows = Vec::new();
        for object in self.visible_objects(at)? {
            if unique.insert(object.hash())
                && let Some(view) = self.proposal_view(&object, at, open)
            {
                keys.push(object.hash());
                rows.push(view);
            }
        }
        self.snapshot.proposals = rows;
        self.snapshot.my_nodes = nodes.iter().map(|node| wallet_node(index, node)).collect();
        self.snapshot.my_votes.clear();
        self.snapshot.peers.confirmed_peers = 0;
        for hash in keys {
            self.update_tally(index, hash, at)?;
        }
        Ok(())
    }

    pub(super) fn build_snapshot(
        &mut self,
        index: &Index,
        nodes: &[Masternode],
        at: i64,
    ) -> Result<(), CoreError> {
        let clock =
            clock(&self.params, index.tip).ok_or(CoreError::Budget(BudgetError::Syncing))?;
        self.populate_rows(index, nodes, at, clock.voting_open)?;
        self.peer_readiness();
        let snapshot = &mut self.snapshot;
        snapshot.clock = Some(clock);
        snapshot.peers.connected = u8::try_from(self.session.peer_count())
            .map_err(|_| CoreError::Budget(BudgetError::Unavailable))?;
        snapshot.verified_peers = snapshot.peers.connected;
        snapshot.peers.vote_peers = self
            .sync_state
            .synced_votes
            .values()
            .copied()
            .min()
            .unwrap_or_default(); // default-ok: no synchronized vote set has any contributing peer
        snapshot.status = if self.sync_state.objects_complete
            && snapshot.proposals.iter().all(|row| row.tally.complete)
        {
            CoreBudgetStatus::Ready
        } else {
            CoreBudgetStatus::Incomplete
        };
        snapshot.offline = false;
        snapshot.last_error = None;
        Ok(())
    }

    pub(super) fn restore_cache(&mut self, nodes: &[Masternode]) -> Result<(), CoreError> {
        let Some((height, hash, time)) = self.store.last_sync().map_err(db_error)? else {
            return Ok(());
        };
        let members = self
            .store
            .outpoints(hash)
            .map_err(db_error)?
            .into_iter()
            .map(|row| Member {
                pro_tx_hash: row.pro_tx_hash,
                voting_key_id: row.voting_key_id,
                operator_key: row.operator_key,
                active: row.active,
                is_evonode: row.is_evonode,
                outpoint: Some(row.outpoint),
                endpoint: None,
            })
            .collect();
        let cached = Index::new(Tip { height, hash, time }, members)
            .ok_or(CoreError::Budget(BudgetError::Storage))?;
        self.populate_rows(&cached, nodes, time, false)?;
        self.snapshot.last_synced_at = Some(time);
        self.mark_offline(self.snapshot.last_error.unwrap_or(BudgetError::Offline));
        Ok(())
    }
}

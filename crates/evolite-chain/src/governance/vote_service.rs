//! Password verification stays in the real core. No keys are held by a plan,
//! the network session or the journal.
mod delivery;
#[cfg(test)]
mod tests;

pub(super) use delivery::{announce_ids, excluded_peers};

use std::collections::{HashMap, HashSet};

use dashcore::OutPoint;
use evolite_api::features::Feature;
use evolite_api::{
    BudgetError, BudgetOutcome, BudgetVoteCast, BudgetVotePlan, BudgetVotingNode,
    CollateralProofView, CoreError, Masternode, VotingKeySource,
};
use evolite_gov::{GovernanceVote, VoteOutcome};

use super::outpoints::{self, Index, Tip};
use super::runtime::{display, hash_from_display, hex, now, public_outcome};
use super::store::{Store, VoteRecord, VoteState};
use super::{GovernanceService, Hash, db_error, gate, tally_view};
use crate::chain::Chain;
use crate::voting::VotingKey;

type Signers = HashMap<String, (VotingKey, VotingKeySource)>;

#[derive(PartialEq, Eq)]
struct Voter {
    view: BudgetVotingNode,
    key: [u8; 20],
    outpoint: OutPoint,
}

#[derive(PartialEq, Eq)]
struct Selection {
    tip: Tip,
    proposal: Hash,
    collateral: Hash,
    outcome: BudgetOutcome,
    voters: Vec<Voter>,
}

pub(super) struct Plan {
    token: String,
    selection: Selection,
}

impl Plan {
    fn new(selection: Selection) -> Result<Self, CoreError> {
        // An opaque, unguessable handle to the exact immutable selection.
        let mut token = [0; 32];
        getrandom::fill(&mut token).map_err(|_| CoreError::Budget(BudgetError::Unavailable))?;
        Ok(Self {
            token: hex(&token),
            selection,
        })
    }

    fn view(&self) -> Result<BudgetVotePlan, CoreError> {
        let nodes: Vec<_> = self
            .selection
            .voters
            .iter()
            .map(|v| v.view.clone())
            .collect();
        let invalid = || CoreError::Budget(BudgetError::InvalidSelection);
        let total_weight = nodes
            .iter()
            .try_fold(0_u32, |sum, n| sum.checked_add(n.weight?))
            .ok_or_else(invalid)?;
        Ok(BudgetVotePlan {
            plan: self.token.clone(),
            proposal: display(self.selection.proposal),
            outcome: self.selection.outcome,
            node_count: u32::try_from(nodes.len()).map_err(|_| invalid())?,
            total_weight,
            next_change_at: nodes.iter().filter_map(|n| n.next_change_at).max(),
            nodes,
        })
    }

    fn ids(&self) -> Vec<String> {
        self.selection
            .voters
            .iter()
            .map(|v| v.view.pro_tx.clone())
            .collect()
    }
}

fn outcome(value: BudgetOutcome) -> VoteOutcome {
    match value {
        BudgetOutcome::Yes => VoteOutcome::Yes,
        BudgetOutcome::No => VoteOutcome::No,
        BudgetOutcome::Abstain => VoteOutcome::Abstain,
    }
}

fn check_clock(tip: Tip, timestamp: i64, end: i64) -> Result<(), BudgetError> {
    if timestamp.abs_diff(tip.time) > 3600 {
        return Err(BudgetError::ClockSkew);
    }
    if timestamp.max(tip.time) >= end {
        return Err(BudgetError::Ended);
    }
    Ok(())
}

fn cooldown(at: i64, observed: Option<i64>, sent: Option<i64>) -> Result<Option<i64>, BudgetError> {
    let last = observed.into_iter().chain(sent).max();
    if let Some(retry_at) = last.and_then(|time| evolite_gov::too_soon(at, time)) {
        return Err(BudgetError::UpdateTooSoon { retry_at });
    }
    Ok(last)
}

struct Ballot<'a> {
    index: &'a Index,
    wallet: &'a [Masternode],
    observed: &'a [VoteRecord],
    store: &'a Store,
    time: i64,
    network: dashcore::Network,
    proposal: Hash,
}

impl Ballot<'_> {
    fn voter(&self, id: &str) -> Result<Voter, BudgetError> {
        let hash = hash_from_display(id).ok_or(BudgetError::InvalidSelection)?;
        let member = self.index.by_pro_tx(&hash).ok_or(BudgetError::NotInSml)?;
        let node = self
            .wallet
            .iter()
            .find(|n| n.pro_tx == id)
            .ok_or(BudgetError::InvalidSelection)?;
        if !member.active {
            return Err(BudgetError::Inactive);
        }
        let outpoint = member.outpoint.ok_or(BudgetError::UnprovenOutpoint)?;
        if node.can_vote == VotingKeySource::No {
            return Err(BudgetError::NoVotingKey);
        }
        if node.voting_key != Some(member.voting_key_id) {
            return Err(BudgetError::WrongKey);
        }
        let observed = self.observed.iter().find(|record| {
            record.vote.outpoint == outpoint
                && tally_view::classify(
                    self.network,
                    self.index,
                    self.proposal,
                    &record.vote,
                    self.time,
                ) == VoteState::Verified
        });
        // A voting key can be imported in more than one wallet. Local rate
        // limiting therefore covers the outpoint across wallets on this network.
        let sent = self
            .store
            .last_sent(self.proposal, outpoint)
            .map_err(|_| BudgetError::Storage)?;
        let last = cooldown(self.time, observed.map(|v| v.vote.time), sent)?;
        Ok(Voter {
            view: BudgetVotingNode {
                pro_tx: id.to_owned(),
                weight: Some(evolite_gov::voting_weight(member.is_evonode)),
                active: true,
                can_vote: node.can_vote,
                outpoint_proven: true,
                last_vote_time: last,
                next_change_at: None,
                already_voted: observed.and_then(|v| public_outcome(v.vote.outcome)),
            },
            key: member.voting_key_id,
            outpoint,
        })
    }

    fn voters(&self, ids: &[String]) -> Result<Vec<Voter>, BudgetError> {
        if ids.is_empty() || ids.len() > self.wallet.len() {
            return Err(BudgetError::InvalidSelection);
        }
        let mut seen = HashSet::new();
        ids.iter()
            .map(|id| {
                let voter = self.voter(id)?;
                if !seen.insert(voter.outpoint) {
                    return Err(BudgetError::InvalidSelection);
                }
                Ok(voter)
            })
            .collect()
    }
}

// A caller cannot pass an unprobed session to the signing step. Consume this
// capability once, after checking the tip again at the end of the network probe.
struct ProofReady {
    index: Index,
}

impl ProofReady {
    fn checked(index: Index, alive: bool, current: Option<Tip>) -> Result<Self, CoreError> {
        if !alive {
            return Err(CoreError::Budget(BudgetError::NoPeers));
        }
        if current != Some(index.tip) {
            return Err(CoreError::Budget(BudgetError::Changed));
        }
        Ok(Self { index })
    }

    fn sign_batch(
        self,
        network: dashcore::Network,
        selected: &Selection,
        mut keys: Signers,
        time: i64,
    ) -> Result<(Index, Vec<GovernanceVote>), BudgetError> {
        if self.index.tip != selected.tip
            || selected.voters.is_empty()
            || keys.len() != selected.voters.len()
            || selected.voters.iter().any(|v| {
                let current = self.index.member(&v.outpoint);
                if !current.is_some_and(|m| {
                    m.active
                        && m.voting_key_id == v.key
                        && display(m.pro_tx_hash) == v.view.pro_tx
                        && Some(evolite_gov::voting_weight(m.is_evonode)) == v.view.weight
                }) {
                    return true;
                }
                !keys
                    .get(&v.view.pro_tx)
                    .is_some_and(|(key, source)| key.hash == v.key && *source == v.view.can_vote)
            })
        {
            return Err(BudgetError::Changed);
        }
        // Complete the whole batch and verify every recovered identity before any I/O.
        let votes = selected
            .voters
            .iter()
            .map(|v| {
                let (key, _) = keys.remove(&v.view.pro_tx).ok_or(BudgetError::Changed)?;
                let unsigned = GovernanceVote::funding(
                    v.outpoint,
                    selected.proposal,
                    outcome(selected.outcome),
                    time,
                );
                let signed = key
                    .sign_budget_vote(network, unsigned)
                    .map_err(|_| BudgetError::SigningFailed)?;
                drop(key);
                if !signed.verify_voting_key(network, &v.key) {
                    return Err(BudgetError::SigningFailed);
                }
                Ok(signed)
            })
            .collect::<Result<Vec<_>, BudgetError>>()?;
        Ok((self.index, votes))
    }
}

impl GovernanceService {
    pub fn invalidate_plan(&mut self) {
        self.plan = None;
    }

    pub fn planned_nodes(&self, token: &str) -> Result<Vec<String>, CoreError> {
        let plan = self
            .plan
            .as_ref()
            .filter(|plan| plan.token == token)
            .ok_or(CoreError::Budget(BudgetError::Changed))?;
        self.check_vote_target(plan.selection.proposal, plan.selection.collateral, now()?)?;
        Ok(plan.ids())
    }

    fn take_plan(&mut self, token: &str) -> Result<Plan, CoreError> {
        self.plan
            .take()
            .filter(|plan| plan.token == token)
            .ok_or(CoreError::Budget(BudgetError::Changed))
    }

    async fn voting_index(
        &mut self,
        chain: &Chain,
        nodes: &[Masternode],
        proposal: Hash,
    ) -> Result<ProofReady, CoreError> {
        gate(self.network, Feature::GovernanceVote)?;
        let object = self.vote_object(proposal, now()?)?;
        let index = outpoints::load(chain)
            .await
            .ok_or(CoreError::Budget(BudgetError::Syncing))?;
        if self.budget_tip() != Some(index.tip) {
            return Err(CoreError::Budget(BudgetError::Changed));
        }
        self.peer_candidates(chain, &index, nodes).await?;
        self.peer_readiness();
        if self.snapshot.offline || !self.session.ready() {
            return Err(CoreError::Budget(BudgetError::NoPeers));
        }
        if !matches!(
            self.proof_view(&object)?,
            CollateralProofView::Verified { .. }
        ) || !matches!(
            self.probe(chain, &object, index.tip, now()?).await?,
            CollateralProofView::Verified { .. }
        ) {
            return Err(CoreError::Budget(BudgetError::UnprovenCollateral));
        }
        let alive = self.session.probe().await;
        let current = outpoints::tip(chain).await;
        let result = ProofReady::checked(index, alive, current);
        if let Err(CoreError::Budget(error)) = &result {
            self.mark_offline(*error);
        }
        result
    }

    fn selection(
        &self,
        index: &Index,
        nodes: &[Masternode],
        proposal: Hash,
        choice: BudgetOutcome,
        ids: &[String],
        time: i64,
    ) -> Result<Selection, CoreError> {
        let text = display(proposal);
        let row = self
            .snapshot
            .proposals
            .iter()
            .find(|row| row.hash == text)
            .ok_or(CoreError::Budget(BudgetError::Changed))?;
        check_clock(index.tip, time, row.end_epoch).map_err(CoreError::Budget)?;
        if !row.verified {
            return Err(CoreError::Budget(BudgetError::UnprovenCollateral));
        }
        if !row.voting_open {
            return Err(CoreError::Budget(
                row.vote_disabled_reason.unwrap_or(BudgetError::Ended),
            ));
        }
        let proof = self
            .store
            .proof(proposal, index.tip.hash)
            .map_err(db_error)?
            .filter(|proof| display(proof.txid) == row.collateral_txid)
            .ok_or(CoreError::Budget(BudgetError::Changed))?;
        let observed = self.store.votes(proposal).map_err(db_error)?;
        let voters = Ballot {
            index,
            wallet: nodes,
            observed: &observed,
            store: &self.store,
            time,
            network: self.network,
            proposal,
        }
        .voters(ids)
        .map_err(CoreError::Budget)?;
        Ok(Selection {
            tip: index.tip,
            proposal,
            collateral: proof.txid,
            outcome: choice,
            voters,
        })
    }

    pub async fn prepare_vote(
        &mut self,
        chain: &Chain,
        nodes: &[Masternode],
        proposal: &str,
        choice: BudgetOutcome,
        selected: &[String],
    ) -> Result<BudgetVotePlan, CoreError> {
        self.invalidate_plan();
        let hash = hash_from_display(proposal).ok_or(CoreError::Budget(BudgetError::Malformed))?;
        let index = self.voting_index(chain, nodes, hash).await?.index;
        let selection = self.selection(&index, nodes, hash, choice, selected, now()?)?;
        let plan = Plan::new(selection)?;
        let view = plan.view()?;
        self.plan = Some(plan);
        Ok(view)
    }

    pub async fn cast_vote(
        &mut self,
        chain: &Chain,
        nodes: &[Masternode],
        token: &str,
        signers: HashMap<String, (VotingKey, VotingKeySource)>,
    ) -> Result<Vec<BudgetVoteCast>, CoreError> {
        let plan = self.take_plan(token)?;
        self.check_vote_target(plan.selection.proposal, plan.selection.collateral, now()?)?;
        let ready = self
            .voting_index(chain, nodes, plan.selection.proposal)
            .await?;
        let index = &ready.index;
        let time = now()?;
        let selection = &plan.selection;
        if index.tip != selection.tip {
            return Err(CoreError::Budget(BudgetError::Changed));
        }
        let current = self
            .selection(
                index,
                nodes,
                selection.proposal,
                selection.outcome,
                &plan.ids(),
                time,
            )
            .map_err(|error| match error {
                CoreError::Budget(
                    BudgetError::NotInSml
                    | BudgetError::Inactive
                    | BudgetError::WrongKey
                    | BudgetError::NoVotingKey
                    | BudgetError::UnprovenOutpoint,
                ) => CoreError::Budget(BudgetError::Changed),
                other => other,
            })?;
        if current != *selection {
            return Err(CoreError::Budget(BudgetError::Changed));
        }
        self.check_vote_target(selection.proposal, selection.collateral, time)?;
        let announced = announce_ids(index, &self.session, selection.proposal)?;
        let (index, votes) = ready
            .sign_batch(self.network, selection, signers, time)
            .map_err(CoreError::Budget)?;
        if outpoints::tip(chain).await != Some(index.tip) {
            return Err(CoreError::Budget(BudgetError::Changed));
        }
        self.store
            .record_own_votes(&self.wallet_id, &votes, time, &announced)
            .map_err(db_error)?;
        self.deliver(chain, &index, selection, &votes).await
    }
}

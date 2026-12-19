//! A receipt is qualified by its source and the whole signed payload. Inventory
//! identifiers alone omit signatures and are never enough to count a vote.
use std::collections::HashSet;
use std::net::SocketAddr;

use evolite_api::{BudgetError, BudgetVoteCast, BudgetVoteStatus, CoreError};
use evolite_gov::GovernanceVote;
use sha2::{Digest, Sha256};

use super::super::outpoints::{self, Index};
use super::super::runtime::{display, now};
use super::super::session::Session;
use super::super::store::{OwnVote, VoteState};
use super::super::{GovernanceService, Hash, db_error, tally_view};
use super::Selection;
use crate::chain::Chain;

fn peer_tag(proposal: Hash, pro_tx: Hash) -> Hash {
    Sha256::new()
        .chain_update(b"evolite/governance/announce/v1")
        .chain_update(proposal)
        .chain_update(pro_tx)
        .finalize()
        .into()
}

pub(in crate::governance) fn announce_ids(
    index: &Index,
    session: &Session,
    proposal: Hash,
) -> Result<Vec<Hash>, CoreError> {
    let endpoints = session.announce_endpoints();
    let mut ids = Vec::new();
    for endpoint in endpoints {
        let mut matches = index
            .members
            .iter()
            .filter(|m| m.active && m.endpoint == Some(endpoint));
        let member = matches
            .next()
            .ok_or(CoreError::Budget(BudgetError::NoPeers))?;
        let tag = peer_tag(proposal, member.pro_tx_hash);
        if matches.next().is_some() || ids.contains(&tag) {
            return Err(CoreError::Budget(BudgetError::NoPeers));
        }
        ids.push(tag);
    }
    if ids.len() != 3 {
        return Err(CoreError::Budget(BudgetError::NoPeers));
    }
    Ok(ids)
}

pub(in crate::governance) fn excluded_peers(
    index: &Index,
    proposal: Hash,
    tags: &[Hash],
) -> Vec<SocketAddr> {
    let excluded: HashSet<_> = tags.iter().copied().collect();
    index
        .members
        .iter()
        .filter(|m| excluded.contains(&peer_tag(proposal, m.pro_tx_hash)))
        .filter_map(|m| m.endpoint)
        .collect()
}

fn matches_receipt(vote: &GovernanceVote, pending: &OwnVote) -> bool {
    vote.vote_hash() == pending.vote_hash
        && vote.encode().is_ok_and(|bytes| {
            let digest: Hash = Sha256::digest(bytes).into();
            digest == pending.wire_digest
        })
}

fn status(accepted: u8, confirmed: u8) -> BudgetVoteStatus {
    if confirmed > 0 {
        BudgetVoteStatus::Confirmed
    } else if accepted > 0 {
        BudgetVoteStatus::Sent
    } else {
        BudgetVoteStatus::Pending
    }
}

impl GovernanceService {
    // All reservations have been committed before entering this method. Do not retry
    // transmission on an ambiguous result, even if a later cache update fails.
    pub(super) async fn deliver(
        &mut self,
        chain: &Chain,
        index: &Index,
        selection: &Selection,
        votes: &[GovernanceVote],
    ) -> Result<Vec<BudgetVoteCast>, CoreError> {
        let results = self
            .session
            .deliver_votes(votes)
            .await
            .ok()
            .filter(|batch| batch.len() == votes.len());
        let current = outpoints::tip(chain).await == Some(index.tip);
        let at = now()?;
        let mut casts = Vec::with_capacity(votes.len());
        for (i, (voter, vote)) in selection.voters.iter().zip(votes).enumerate() {
            let receipt = results
                .as_ref()
                .and_then(|all| all.get(i))
                .filter(|r| r.accepted <= 3 && r.confirmed <= 2);
            let accepted = receipt.map_or(0, |r| r.accepted);
            let confirmed = if current
                && tally_view::classify(self.network, index, selection.proposal, vote, at)
                    == VoteState::Verified
            {
                receipt.map_or(0, |r| r.confirmed)
            } else {
                0
            };
            let hash = vote.vote_hash();
            self.store
                .update_delivery(hash, accepted, confirmed)
                .map_err(db_error)?;
            if confirmed > 0 {
                self.store
                    .save_vote(vote, VoteState::Verified, at)
                    .map_err(db_error)?;
            }
            casts.push(BudgetVoteCast {
                pro_tx: voter.view.pro_tx.clone(),
                vote_hash: display(hash),
                outcome: selection.outcome,
                status: status(accepted, confirmed),
                accepted_peers: accepted,
                confirmed_peers: confirmed,
                error: receipt.is_none().then_some(BudgetError::Unavailable),
            });
        }
        self.peer_readiness();
        if current {
            self.update_tally(index, selection.proposal, at)?;
        } else {
            self.mark_offline(BudgetError::Syncing);
        }
        Ok(casts)
    }

    pub(in crate::governance) async fn check_pending(
        &mut self,
        chain: &Chain,
        index: &Index,
        proposal: Hash,
    ) -> Result<(), CoreError> {
        let pending: Vec<_> = self
            .store
            .own_votes(&self.wallet_id, proposal)
            .map_err(db_error)?
            .into_iter()
            .filter(|v| !v.observed)
            .collect();
        if pending.is_empty() {
            return Ok(());
        }
        let tags: Vec<_> = pending
            .iter()
            .flat_map(|v| v.announced.iter().copied())
            .collect();
        let exclude = super::excluded_peers(index, proposal, &tags);
        let wanted: Vec<_> = pending
            .iter()
            .map(|v| (v.vote_hash, v.wire_digest))
            .collect();
        let Ok(receipts) = self
            .session
            .confirm_votes(proposal, &wanted, &exclude)
            .await
        else {
            return Ok(());
        };
        if outpoints::tip(chain).await != Some(index.tip) {
            return Err(CoreError::Budget(BudgetError::Changed));
        }
        let at = now()?;
        for (row, (count, vote)) in pending.iter().zip(receipts) {
            let Some(vote) = vote else { continue };
            if !(1..=2).contains(&count)
                || !matches_receipt(&vote, row)
                || tally_view::classify(self.network, index, proposal, &vote, at)
                    != VoteState::Verified
            {
                continue;
            }
            // Never add a restarted session's count to the previous session's receipts.
            self.store
                .update_delivery(row.vote_hash, row.accepted, count)
                .map_err(db_error)?;
            self.store
                .save_vote(&vote, VoteState::Verified, at)
                .map_err(db_error)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::governance::outpoints::{Member, Tip};
    use crate::governance::store::tests::{Sandbox, candidate};
    use dashcore::{Network, OutPoint, Txid};
    use evolite_gov::{VoteOutcome, sign_funding};
    use zeroize::Zeroizing;

    #[test]
    fn only_a_verified_echo_marks_a_vote_confirmed() {
        assert_eq!(status(0, 0), BudgetVoteStatus::Pending);
        assert_eq!(status(3, 0), BudgetVoteStatus::Sent);
        assert_eq!(status(1, 1), BudgetVoteStatus::Confirmed);
        assert_eq!(status(3, 2), BudgetVoteStatus::Confirmed);
    }

    #[test]
    fn changing_only_the_signature_cannot_promote_a_saved_pending_vote() {
        let dir = Sandbox::new();
        let db = dir.open();
        let object = candidate(1);
        db.save_object(&object, 20_000, 1_000).unwrap();
        let vote = GovernanceVote::funding(
            OutPoint::new(Txid::from_byte_array([7; 32]), 1),
            object.hash(),
            VoteOutcome::Yes,
            2_000,
        );
        let sign =
            |i| sign_funding(Network::Testnet, vote.clone(), &Zeroizing::new([i; 32])).unwrap();
        let first = sign(1);
        let other = sign(2);
        assert!(first.vote_hash() == other.vote_hash());
        db.record_own_votes(
            "open",
            std::slice::from_ref(&first),
            2_000,
            &[[1; 32], [2; 32], [3; 32]],
        )
        .unwrap();
        let rows = db.own_votes("open", object.hash()).unwrap();
        assert!(matches_receipt(&first, &rows[0]));
        assert!(!matches_receipt(&other, &rows[0]));
    }

    #[test]
    fn an_announce_identity_stays_excluded_after_endpoint_rotation() {
        let proposal = [9; 32];
        let pro_tx = [7; 32];
        let tags = [peer_tag(proposal, pro_tx)];
        assert!(tags[0] != peer_tag([8; 32], pro_tx));
        let tip = Tip {
            height: 3,
            hash: [1; 32],
            time: 4,
        };
        for port in [31_001, 31_002] {
            let endpoint = SocketAddr::from(([192, 0, 2, 1], port));
            let index = Index::new(
                tip,
                vec![Member {
                    pro_tx_hash: pro_tx,
                    voting_key_id: [0; 20],
                    operator_key: [0; 48],
                    active: true,
                    is_evonode: false,
                    outpoint: None,
                    endpoint: Some(endpoint),
                }],
            )
            .unwrap();
            assert!(excluded_peers(&index, proposal, &tags) == vec![endpoint]);
        }
    }
}

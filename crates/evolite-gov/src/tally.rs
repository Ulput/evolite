use crate::{Error, GovernanceVote, UPDATE_MIN, VoteOutcome, voting_weight};

pub fn threshold(valid_weighted: u32, min_quorum: u32) -> u32 {
    min_quorum.max(valid_weighted / 10)
}

pub fn delete_threshold(valid_weighted: u32, min_quorum: u32) -> u32 {
    min_quorum.max((u64::from(valid_weighted) * 2 / 3) as u32)
}

/// Only compare votes sharing the same outpoint, object and signal. The
/// identical vote is a no-op, even when a peer changes its signature bytes.
pub fn newer_or_equal(new: &GovernanceVote, old: &GovernanceVote) -> bool {
    new.outpoint == old.outpoint
        && new.parent_hash == old.parent_hash
        && new.signal == old.signal
        && (new.time, new.outcome) >= (old.time, old.outcome)
}

pub fn too_soon(now: i64, last_update: i64) -> Option<i64> {
    let retry_at = last_update.saturating_add(UPDATE_MIN);
    (now < retry_at).then_some(retry_at)
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ProposalStatus {
    Passing,
    NotPassing,
    Incomplete,
}

/// One already verified, latest funding vote per outpoint. Inactive members
/// still contribute votes. Only the denominator excludes them.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct TallyInput {
    pub outcome: VoteOutcome,
    pub is_evonode: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Tally {
    pub yes: u32,
    pub no: u32,
    pub abstain: u32,
    pub absolute_yes: i64,
    pub threshold: u32,
    pub delete_threshold: u32,
    pub valid_funding: bool,
}

impl Tally {
    pub fn count(
        votes: impl IntoIterator<Item = TallyInput>,
        valid_weighted: u32,
        min_quorum: u32,
    ) -> Result<Self, Error> {
        let (mut yes, mut no, mut abstain) = (0_u32, 0_u32, 0_u32);
        for vote in votes {
            let count = match vote.outcome {
                // Core CountMatchingVotes assigns no weight to a current
                // None, though GetUniqueVoterCount still sees its outpoint.
                VoteOutcome::None => continue,
                VoteOutcome::Yes => &mut yes,
                VoteOutcome::No => &mut no,
                VoteOutcome::Abstain => &mut abstain,
            };
            *count = count
                .checked_add(voting_weight(vote.is_evonode))
                .ok_or(Error::Arithmetic)?;
        }
        let absolute_yes = i64::from(yes) - i64::from(no);
        let threshold = threshold(valid_weighted, min_quorum);
        Ok(Self {
            yes,
            no,
            abstain,
            absolute_yes,
            threshold,
            delete_threshold: delete_threshold(valid_weighted, min_quorum),
            valid_funding: valid_weighted != 0 && absolute_yes >= i64::from(threshold),
        })
    }

    pub fn status(&self, complete: bool) -> ProposalStatus {
        if !complete {
            ProposalStatus::Incomplete
        } else if self.valid_funding {
            ProposalStatus::Passing
        } else {
            ProposalStatus::NotPassing
        }
    }
}

//! Public data for contested-name votes.
use std::collections::BTreeMap;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Choice {
    For(String),
    Lock,
    Abstain,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Readiness {
    Ready,
    Last,
    SameChoice,
    Unclear,
    Unread,
    NoVotesLeft,
    KeyRefused,
    NoKey,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct NodeVote {
    pub current: Option<Choice>,
    pub used: u16,
    pub allowed: u16,
    pub unclear: bool,
    pub read: bool,
    pub key_refused: bool,
    pub has_key: bool,
}

impl NodeVote {
    pub fn ready_for(&self, choice: &Choice) -> Readiness {
        if self.unclear {
            return Readiness::Unclear;
        }
        if !self.has_key {
            return Readiness::NoKey;
        }
        if self.key_refused {
            return Readiness::KeyRefused;
        }
        if !self.read {
            return Readiness::Unread;
        }
        if self.current.as_ref() == Some(choice) {
            return Readiness::SameChoice;
        }
        match self.allowed.saturating_sub(self.used) {
            0 => Readiness::NoVotesLeft,
            1 => Readiness::Last,
            _ => Readiness::Ready,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Contender {
    pub identity: String,
    pub label: String,
    pub votes: u32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Contest {
    pub normalized: String,
    pub contenders: Vec<Contender>,
    pub locked: u32,
    pub abstained: u32,
    /// Unix seconds when the vote ends; `None` when the deadline was not read.
    pub ends_at: Option<crate::Timestamp>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct VotesByNode {
    pub has_key: bool,
    pub allowed: u16,
    pub read: bool,
    pub key_refused: bool,
    pub votes: BTreeMap<String, (Choice, u16)>,
    /// Proved execution codes by contested name and signed transaction hash. Zero is success.
    pub results: BTreeMap<(String, [u8; 32]), u32>,
    pub unresolved: std::collections::BTreeSet<String>,
}

impl VotesByNode {
    pub fn for_contest(&self, label: &str, unclear: bool) -> NodeVote {
        let vote = self.votes.get(label);
        NodeVote {
            current: vote.map(|(choice, _)| choice.clone()),
            used: vote.map_or(0, |(_, used)| *used),
            allowed: self.allowed,
            unclear: unclear || self.unresolved.contains(label),
            read: self.read,
            key_refused: self.key_refused,
            has_key: self.has_key,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum NotSent {
    Readiness(Readiness),
    Locked,
    Password(crate::CoreError),
    MissingNode,
    InvalidChoice,
    LastConfirmation,
    Storage,
    Preparation,
    Busy,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Outcome {
    Counted,
    Unclear,
    NotSent(NotSent),
    Rejected { code: u32 },
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn readiness_accounts_for_every_refusal_and_last_vote() {
        let mut v = NodeVote::default();
        assert_eq!(v.ready_for(&Choice::Lock), Readiness::NoKey);
        v.has_key = true;
        assert_eq!(v.ready_for(&Choice::Lock), Readiness::Unread);
        v.key_refused = true;
        assert_eq!(v.ready_for(&Choice::Lock), Readiness::KeyRefused);
        v.key_refused = false;
        v.read = true;
        assert_eq!(v.ready_for(&Choice::Lock), Readiness::NoVotesLeft);
        v.allowed = 2;
        assert_eq!(v.ready_for(&Choice::Lock), Readiness::Ready);
        v.used = 1;
        assert_eq!(v.ready_for(&Choice::Lock), Readiness::Last);
        v.current = Some(Choice::Lock);
        assert_eq!(v.ready_for(&Choice::Lock), Readiness::SameChoice);
        v.unclear = true;
        assert_eq!(v.ready_for(&Choice::Lock), Readiness::Unclear);
    }
}

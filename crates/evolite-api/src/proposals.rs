//! FEAT-0069: masternode proposals — the DecisionProposals system contract of Platform protocol 15.
//! Any identity asks a yes/no question; masternodes answer (a masternode weighs 1, an evonode 4).
//! The result only signals the network's view: nothing is carried out.

use crate::{Duffs, Timestamp};
use std::ops::RangeInclusive;

/// The fund a yes/no question pays into the masternodes' vote (protocol 15): 0.5 DASH, in duffs,
/// on top of the document's fee. Not returned, whatever the result (R-5).
pub const QUESTION_FUND: Duffs = 50_000_000;
/// The contract's limits (`decision-proposals-contract` v1), in characters.
pub const TITLE_MAX: usize = 128;
pub const DESCRIPTION_MAX: usize = 4096;
pub const URL_MAX: usize = 512;
/// «Yes» must be more than this share of «yes» and «no»: the contract takes 50 to 80.
pub const PASS_PERCENTS: RangeInclusive<u8> = 50..=80;
/// «Yes» and «no» together must reach this share of all voting power: 0 to 50.
pub const TURNOUT_PERCENTS: RangeInclusive<u8> = 0..=50;
/// How long the poll runs: Platform takes a week to four weeks.
pub const DAYS: RangeInclusive<u8> = 7..=28;

/// FEAT-0069 stage 3: a yes/no question to the masternodes, as the form fills it.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Question {
    pub title: String,
    pub description: String,
    pub url: Option<String>,
    pub pass_percent: u8,
    pub min_turnout_percent: u8,
    /// The poll closes this many days from now (the SDK moves a week or four weeks exactly an
    /// hour inside Platform's window).
    pub ends_in_days: u8,
}

/// Only review data crosses into the UI. The signed transition stays in the wallet.
#[derive(Clone, PartialEq, Eq)]
pub struct ProposalRetry {
    pub may_have_sent: bool,
    pub owner: String,
    pub hash: [u8; 32],
    pub question: Question,
    pub end_date: Timestamp,
}

impl ProposalRetry {
    pub fn within_window(&self, now: Timestamp) -> bool {
        (7 * 86_400..=28 * 86_400).contains(&self.end_date.saturating_sub(now))
    }
}

impl std::fmt::Debug for ProposalRetry {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("ProposalRetry(..)")
    }
}

/// What of a [`Question`] does not fit the contract — checked before the password, so nothing
/// is paid for a refusal.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum QuestionFault {
    Title,
    Description,
    Url,
    PassPercent,
    Turnout,
    Days,
}

impl Question {
    /// The question as it is sent: its text as plain text ([`plain`]), trimmed; an empty link
    /// is no link.
    pub fn plain(&self) -> Question {
        Question {
            title: plain(self.title.trim()),
            description: plain(self.description.trim()),
            url: self
                .url
                .as_deref()
                .map(|u| plain(u.trim()))
                .filter(|u| !u.is_empty()),
            ..self.clone()
        }
    }

    /// The first part that does not fit the contract's limits, if any (the text as sent:
    /// [`Self::plain`]).
    pub fn fault(&self) -> Option<QuestionFault> {
        let q = self.plain();
        let fits = |s: &str, max: usize| (1..=max).contains(&s.chars().count());
        if !fits(&q.title, TITLE_MAX) {
            Some(QuestionFault::Title)
        } else if !fits(&q.description, DESCRIPTION_MAX) {
            Some(QuestionFault::Description)
        } else if q.url.as_deref().is_some_and(|u| {
            !fits(u, URL_MAX) || !(u.starts_with("https://") || u.starts_with("http://"))
        }) {
            Some(QuestionFault::Url)
        } else if !PASS_PERCENTS.contains(&q.pass_percent) {
            Some(QuestionFault::PassPercent)
        } else if !TURNOUT_PERCENTS.contains(&q.min_turnout_percent) {
            Some(QuestionFault::Turnout)
        } else if !DAYS.contains(&q.ends_in_days) {
            Some(QuestionFault::Days)
        } else {
            None
        }
    }
}

/// One proposal as read with proof: its document and its poll.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Proposal {
    /// The `proposal` document's id (base58).
    pub id: String,
    /// The question and its text, as plain text ([`plain`]): shown as words, never as markup.
    pub title: String,
    pub description: String,
    /// A link the author gave, shown as text with «Copy», never as a link (R-4).
    pub url: Option<String>,
    /// Who asked: `@name`, or the identity's id when it has none.
    pub author: String,
    /// «Yes» must be strictly more than this share of «yes» and «no» ([`passing`]).
    pub pass_percent: u8,
    /// «Yes» and «no» together must reach this share of all voting power.
    pub min_turnout_percent: u8,
    /// When the poll closes (Unix seconds).
    pub end_date: Timestamp,
    pub state: ProposalState,
}

/// Where a proposal's poll stands. Voting power: a masternode 1, an evonode 4.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ProposalState {
    /// Taking votes. `total_estimate`: all the voting power of the masternode list this wallet
    /// sees now — an estimate: the network measures it in the block that closes the poll.
    Open {
        yes: u64,
        no: u64,
        abstain: u64,
        total_estimate: Option<u64>,
    },
    /// Closed: «yes» was more than the pass share, with the turnout reached.
    Passed {
        yes: u64,
        no: u64,
        abstain: u64,
        required: u64,
    },
    /// Closed with the turnout reached, «yes» not enough.
    Failed {
        yes: u64,
        no: u64,
        abstain: u64,
        required: u64,
    },
    /// Closed without the turnout: «yes» and «no» together under `required`.
    NoTurnout {
        yes: u64,
        no: u64,
        abstain: u64,
        required: u64,
    },
}

/// A page of proposals ([`crate::Command::ReadProposals`]): `next` asks for the page after it.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct ProposalsPage {
    pub items: Vec<Proposal>,
    pub next: Option<String>,
    /// When it was read (Unix seconds): a page is kept for a while, not read again each time.
    pub read_at: Timestamp,
}

/// How a closed poll ended, from the network's record: `passed` as the network decided it; not
/// passed, it is [`ProposalState::NoTurnout`] when «yes» and «no» together stayed under
/// `required`, else [`ProposalState::Failed`].
pub fn closed(passed: bool, yes: u64, no: u64, abstain: u64, required: u64) -> ProposalState {
    if passed {
        ProposalState::Passed {
            yes,
            no,
            abstain,
            required,
        }
    } else if yes.saturating_add(no) < required {
        ProposalState::NoTurnout {
            yes,
            no,
            abstain,
            required,
        }
    } else {
        ProposalState::Failed {
            yes,
            no,
            abstain,
            required,
        }
    }
}

/// Whether «yes» is strictly more than `pass_percent` of «yes» and «no», as the network decides
/// (`DecisionProposalInput`); abstaining counts for nothing. No votes yet: not passing.
pub fn passing(yes: u64, no: u64, pass_percent: u8) -> bool {
    let cast = u128::from(yes) + u128::from(no);
    cast > 0 && u128::from(yes) * 100 > u128::from(pass_percent) * cast
}

/// The voting power of a masternode list: each valid masternode 1, each valid evonode 4; a
/// PoSe-banned one counts for nothing. `nodes`: `(is_valid, is_evonode)` of each.
pub fn voting_power(nodes: impl IntoIterator<Item = (bool, bool)>) -> u64 {
    nodes
        .into_iter()
        .filter(|(valid, _)| *valid)
        .map(|(_, evonode)| if evonode { 4 } else { 1 })
        .sum()
}

/// Text of a proposal as plain text (R-4): the bidi overrides and isolates (U+202A–202E,
/// U+2066–2069), the zero-width and invisible marks (U+200B–200F, U+2060–2064, U+FEFF) and other
/// control characters taken out, so that the words cannot be made to read otherwise than they
/// are; line breaks and tabs kept.
pub fn plain(text: &str) -> String {
    text.chars()
        .filter(|c| {
            !matches!(
                c,
                '\u{202A}'..='\u{202E}'
                    | '\u{2066}'..='\u{2069}'
                    | '\u{200B}'..='\u{200F}'
                    | '\u{2060}'..='\u{2064}'
                    | '\u{FEFF}'
            ) && (!c.is_control() || matches!(c, '\n' | '\t'))
        })
        .collect()
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Answer {
    Yes,
    No,
    Abstain,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Node {
    pub pro_tx: String,
    pub current: Option<Answer>,
    pub left: u16,
    pub used: u16,
    pub pending: Option<Answer>,
    /// Last proved local choice and execution code, even after the poll is closed.
    pub receipt: Option<(Answer, u32)>,
    pub read: bool,
}

impl Node {
    pub fn selectable(&self, choice: Answer) -> bool {
        self.read && self.pending.is_none() && self.left > 0 && self.current != Some(choice)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn proposal_retry_window_keeps_the_original_deadline() {
        let retry = ProposalRetry {
            owner: "owner".into(),
            hash: [7; 32],
            may_have_sent: true,
            end_date: 30 * 86400,
            question: Question {
                title: "question".into(),
                description: "details".into(),
                url: None,
                pass_percent: 60,
                min_turnout_percent: 20,
                ends_in_days: 14,
            },
        };
        assert!(!retry.within_window(2 * 86400 - 1));
        assert!(retry.within_window(2 * 86400));
        assert!(retry.within_window(23 * 86400));
        assert!(!retry.within_window(23 * 86400 + 1));
        assert_eq!(format!("{retry:?}"), "ProposalRetry(..)");
    }

    #[test]
    fn proposal_votes_exclude_same_exhausted_unread_and_pending_nodes() {
        let mut node = Node {
            pro_tx: "example".into(),
            current: Some(Answer::No),
            left: 1,
            used: 4,
            pending: None,
            receipt: None,
            read: true,
        };
        assert!(!node.selectable(Answer::No));
        assert!(node.selectable(Answer::Yes));
        assert!(node.selectable(Answer::Abstain));
        node.pending = Some(Answer::Yes);
        assert!(!node.selectable(Answer::Abstain));
        node.pending = None;
        node.read = false;
        assert!(!node.selectable(Answer::Yes));
        node.read = true;
        node.left = 0;
        assert!(!node.selectable(Answer::Yes));
    }

    /// AC-T4: a closed poll as the network recorded it — passed; not passed for want of turnout;
    /// not passed with it.
    #[test]
    fn a_closed_poll_is_passed_failed_or_without_turnout() {
        assert!(matches!(
            closed(true, 70, 30, 5, 80),
            ProposalState::Passed { .. }
        ));
        assert!(matches!(
            closed(false, 40, 30, 50, 80),
            ProposalState::NoTurnout { .. }
        ));
        assert!(matches!(
            closed(false, 40, 60, 0, 80),
            ProposalState::Failed { .. }
        ));
        // Turnout exactly reached is turnout.
        assert!(matches!(
            closed(false, 40, 40, 0, 80),
            ProposalState::Failed { .. }
        ));
    }

    /// AC-T4: «yes» must be strictly more than the pass share of «yes» and «no»: 60 % at 60 is
    /// not passing; abstaining counts for nothing; no votes is not passing. Mutant `>` → `>=`
    /// → red.
    #[test]
    fn yes_passes_only_strictly_above_the_share() {
        assert!(!passing(60, 40, 60), "exactly at the share");
        assert!(passing(61, 39, 60));
        assert!(!passing(0, 0, 50), "no votes");
        assert!(passing(1, 0, 99));
        assert!(!passing(50, 50, 50));
        assert!(passing(u64::MAX, 0, 100 - 1), "no overflow");
    }

    /// AC-T5: a valid masternode 1, a valid evonode 4, a banned one nothing. Mutant: an evonode
    /// weighing 1 → red.
    #[test]
    fn evonodes_weigh_four_and_banned_nodes_nothing() {
        let nodes = [
            (true, false),
            (true, true),
            (false, true),
            (false, false),
            (true, true),
        ];
        assert_eq!(voting_power(nodes), 1 + 4 + 4);
        assert_eq!(voting_power([]), 0);
    }

    fn question() -> Question {
        Question {
            title: "Raise the evonode count?".into(),
            description: "More load for the beta.".into(),
            url: None,
            pass_percent: 60,
            min_turnout_percent: 20,
            ends_in_days: 14,
        }
    }

    /// AC-T9: a question within the contract's limits fits; each limit just past is its own
    /// fault, at both ends; the text is measured as sent (invisible marks out, trimmed).
    #[test]
    fn a_question_fits_the_contracts_limits() {
        assert_eq!(question().fault(), None);
        let with = |f: fn(&mut Question)| {
            let mut q = question();
            f(&mut q);
            q.fault()
        };
        assert_eq!(
            with(|q| q.title = "  \u{200B} ".into()),
            Some(QuestionFault::Title)
        );
        assert_eq!(
            with(|q| q.title = "x".repeat(TITLE_MAX + 1)),
            Some(QuestionFault::Title)
        );
        assert_eq!(with(|q| q.title = "x".repeat(TITLE_MAX)), None);
        assert_eq!(
            with(|q| q.description = String::new()),
            Some(QuestionFault::Description)
        );
        assert_eq!(
            with(|q| q.url = Some("javascript:x".into())),
            Some(QuestionFault::Url)
        );
        assert_eq!(
            with(|q| q.url = Some("  ".into())),
            None,
            "an empty link is none"
        );
        assert_eq!(with(|q| q.url = Some("https://dash.org".into())), None);
        assert_eq!(
            with(|q| q.pass_percent = 49),
            Some(QuestionFault::PassPercent)
        );
        assert_eq!(
            with(|q| q.pass_percent = 81),
            Some(QuestionFault::PassPercent)
        );
        assert_eq!(
            with(|q| q.min_turnout_percent = 51),
            Some(QuestionFault::Turnout)
        );
        assert_eq!(with(|q| q.min_turnout_percent = 0), None);
        assert_eq!(with(|q| q.ends_in_days = 6), Some(QuestionFault::Days));
        assert_eq!(with(|q| q.ends_in_days = 29), Some(QuestionFault::Days));
        assert_eq!(with(|q| q.ends_in_days = 7), None);
        assert_eq!(with(|q| q.ends_in_days = 28), None);
    }

    /// AC-T6: bidi overrides, isolates, zero-width marks and control characters go; the words,
    /// line breaks and other scripts stay.
    #[test]
    fn a_proposal_reads_as_plain_text() {
        let tricky = "Pay\u{202E}evil\u{202C} to\u{200B} me\u{2066}x\u{2069}\u{FEFF}\u{7}";
        assert_eq!(plain(tricky), "Payevil to mex");
        assert_eq!(plain("Да или нет?\nلا\tok"), "Да или нет?\nلا\tok");
    }
}

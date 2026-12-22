//! Voting for contested names: the contest list, the vote window, node choice, sending and the
//! result. The state lives under the masternodes screen; the list covers it while open.

mod list;
mod strings;
mod vote;

use crate::components::Assets;
use crate::context::Ctx;
use crate::screen_state::{ScreenState, Why};
use crate::secret::Secret;
use egui::Ui;
use evolite_api::voting::{Choice, Contest, NodeVote, Outcome, VotesByNode};
use evolite_api::{Command, CoreError, Masternode, MasternodeKind, MasternodeStatus, Timestamp};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

static NEXT_ASK: AtomicU64 = AtomicU64::new(1);
const READING_SLOW_AFTER: Duration = Duration::from_secs(60);

/// The header button's text, in the masternodes screen's header.
pub(super) fn header_title() -> &'static str {
    strings::title()
}

pub(super) fn next_ask() -> u64 {
    NEXT_ASK.fetch_add(1, Ordering::Relaxed)
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(super) enum Filter {
    #[default]
    All,
    NotAllVoted,
}

pub(super) struct Background {
    pub(super) ask: u64,
    pub(super) left: usize,
}

pub(super) struct VoteDialog {
    pub(super) contest: Contest,
    pub(super) step: Step,
    pub(super) choice: Option<Choice>,
    pub(super) selected: BTreeSet<String>,
    pub(super) search: String,
    pub(super) password: Secret<String>,
    pub(super) show_nodes: bool,
    pub(super) attempt_nodes: Vec<String>,
    pub(super) outcomes: BTreeMap<String, Outcome>,
    prior_results: BTreeMap<String, BTreeSet<[u8; 32]>>,
    pub(super) ask: Option<u64>,
    pub(super) cut: crate::screens::pause::Cut,
    pub(super) refused: Option<Timestamp>,
    pub(super) password_error: Option<CoreError>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Step {
    Vote,
    Nodes,
    Sending,
    Result,
    Ended,
}

impl VoteDialog {
    fn remember_receipts(&mut self, votes: &BTreeMap<String, VotesByNode>) {
        self.prior_results.clear();
        for node in &self.attempt_nodes {
            if let Some(view) = votes.get(node) {
                let hashes = view
                    .results
                    .keys()
                    .filter_map(|(name, hash)| (name == &self.contest.normalized).then_some(*hash))
                    .collect();
                self.prior_results.insert(node.clone(), hashes);
            }
        }
    }

    pub(super) fn new(contest: Contest) -> Self {
        Self {
            contest,
            step: Step::Vote,
            choice: None,
            selected: BTreeSet::new(),
            search: String::new(),
            password: Secret::empty(),
            show_nodes: false,
            attempt_nodes: Vec::new(),
            outcomes: BTreeMap::new(),
            prior_results: BTreeMap::new(),
            ask: None,
            cut: Default::default(),
            refused: None,
            password_error: None,
        }
    }
}

#[derive(Default)]
pub struct Voting {
    pub(super) open: bool,
    pub(super) contests: Option<Vec<Contest>>,
    pub(super) contests_partial: bool,
    pub(super) contests_error: bool,
    pub(super) contests_ask: Option<u64>,
    pub(super) votes: BTreeMap<String, VotesByNode>,
    pub(super) votes_ask: Option<u64>,
    pub(super) votes_read: usize,
    pub(super) votes_total: usize,
    pub(super) votes_done: bool,
    pub(super) filter: Filter,
    pub(super) search: String,
    pub(super) updated: Option<chrono::DateTime<chrono::Local>>,
    pub(super) dialog: Option<VoteDialog>,
    pub(super) background: Option<Background>,
    pub(super) pending_refresh: bool,
    reading_since: Option<Instant>,
    #[cfg(feature = "dev-tools")]
    pub(super) preset: Option<&'static str>,
    #[cfg(feature = "dev-tools")]
    preset_applied: bool,
    #[cfg(feature = "dev-tools")]
    pending_dialog_preset: Option<&'static str>,
}

impl ScreenState for Voting {
    fn forget(&mut self, _why: Why) {
        if let Some(dialog) = &mut self.dialog {
            dialog.password.forget();
        }
        *self = Self::default();
    }

    #[cfg(all(test, demo_core, feature = "dev-tools"))]
    fn flows(&mut self) -> Vec<&mut dyn crate::components::spend_flow::AnyFlow> {
        Vec::new()
    }
}

impl Voting {
    /// The header button «Voting for names» was pressed.
    pub(crate) fn open(&mut self, cx: &mut Ctx) {
        self.close();
        self.open = true;
        self.filter = Filter::All;
        self.search.clear();
        self.refresh(cx);
    }

    pub(super) fn close(&mut self) {
        if let Some(dialog) = &mut self.dialog {
            dialog.password.forget();
        }
        self.dialog = None;
        self.open = false;
        self.contests = None;
        self.contests_partial = false;
        self.contests_error = false;
        self.contests_ask = None;
        self.votes.clear();
        self.votes_ask = None;
        self.votes_read = 0;
        self.votes_total = 0;
        self.votes_done = false;
        self.filter = Filter::All;
        self.search.clear();
        self.updated = None;
        self.background = None;
        self.pending_refresh = false;
        self.reading_since = None;
    }

    /// The screen was left (another tab, a lock): nothing typed stays.
    pub(crate) fn leave(&mut self) {
        self.close();
        #[cfg(feature = "dev-tools")]
        {
            self.preset_applied = false;
            self.pending_dialog_preset = None;
        }
    }

    fn begin_reading(&mut self) {
        self.reading_since = Some(Instant::now());
    }

    pub(super) fn reading_slow(&self) -> bool {
        self.reading_since
            .is_some_and(|since| since.elapsed() >= READING_SLOW_AFTER)
    }

    pub(super) fn reading_left(&self) -> Option<Duration> {
        let since = self.reading_since?;
        let elapsed = since.elapsed();
        (elapsed < READING_SLOW_AFTER).then(|| READING_SLOW_AFTER - elapsed)
    }

    pub(super) fn refresh(&mut self, cx: &mut Ctx) {
        self.pending_refresh = false;
        self.contests = None;
        self.contests_partial = false;
        self.contests_error = false;
        self.votes.clear();
        self.votes_read = 0;
        self.votes_total = 0;
        self.votes_done = false;
        self.begin_reading();
        let cask = next_ask();
        let vask = next_ask();
        self.contests_ask = Some(cask);
        self.votes_ask = Some(vask);
        cx.send(Command::ReadVotingContests { ask: cask });
        cx.send(Command::ReadNodeVotes {
            ask: vask,
            nodes: None,
        });
    }

    pub(super) fn recheck_contests(&mut self, cx: &mut Ctx) {
        let ask = next_ask();
        self.contests_ask = Some(ask);
        cx.send(Command::ReadVotingContests { ask });
    }

    pub(super) fn recheck(&mut self, cx: &mut Ctx) {
        self.contests_ask = None;
        self.refresh(cx);
    }

    /// «Check again» on the result: only reads the votes and contests, sends nothing.
    pub(super) fn recheck_reads(&mut self, cx: &mut Ctx) {
        self.begin_reading();
        let vask = next_ask();
        self.votes_ask = Some(vask);
        cx.send(Command::ReadNodeVotes {
            ask: vask,
            nodes: None,
        });
        let cask = next_ask();
        self.contests_ask = Some(cask);
        cx.send(Command::ReadVotingContests { ask: cask });
    }

    pub(super) fn open_dialog(&mut self, contest: Contest, cx: &mut Ctx) {
        self.dialog = Some(VoteDialog::new(contest));
        self.recheck_contests(cx);
    }

    pub(crate) fn on_contests_read(&mut self, ask: u64, contests: &[Contest], partial: bool) {
        if self.contests_ask != Some(ask) {
            return;
        }
        self.contests_ask = None;
        let error = contests.is_empty() && partial;
        self.contests_error = error;
        self.contests_partial = partial && !error;
        self.contests = Some(contests.to_vec());
        self.updated = Some(chrono::Local::now());
        self.sync_dialog_contest();
    }

    fn sync_dialog_contest(&mut self) {
        let (Some(dialog), Some(contests)) = (&mut self.dialog, &self.contests) else {
            return;
        };
        if !matches!(dialog.step, Step::Vote | Step::Nodes) {
            return;
        }
        if let Some(current) = contests
            .iter()
            .find(|contest| contest.normalized == dialog.contest.normalized)
        {
            // Even a partial list contains complete rows for the contests it includes.
            dialog.contest.clone_from(current);
            let Some(Choice::For(id)) = &dialog.choice else {
                return;
            };
            if current.contenders.iter().any(|c| &c.identity == id) {
                return;
            }
            dialog.step = Step::Vote;
        } else if self.contests_partial || self.contests_error {
            // A missing row in an incomplete read cannot establish that voting ended.
            dialog.password.forget();
            self.dialog = None;
            return;
        } else {
            dialog.step = Step::Ended;
        }
        dialog.choice = None;
        dialog.selected.clear();
        dialog.search.clear();
        dialog.password.forget();
        dialog.password_error = None;
    }

    pub(crate) fn on_node_votes_read(
        &mut self,
        ask: u64,
        node: Option<&str>,
        votes: &VotesByNode,
        read: usize,
        total: usize,
    ) {
        if self.votes_ask != Some(ask) {
            return;
        }
        if let Some(node) = node {
            self.votes.insert(node.to_owned(), votes.clone());
            self.votes_read = read;
            self.votes_total = total;
            if read >= total && total > 0 {
                self.votes_done = true;
            }
            self.resolve_unclear(node, votes);
        } else {
            self.votes_done = true;
            self.votes_read = 0;
            self.votes_total = 0;
        }
    }

    fn resolve_unclear(&mut self, node: &str, votes: &VotesByNode) {
        let Some(dialog) = &mut self.dialog else {
            return;
        };
        if dialog.step != Step::Result {
            return;
        }
        let is_unclear = matches!(dialog.outcomes.get(node), Some(Outcome::Unclear));
        if !is_unclear {
            return;
        }
        let label = &dialog.contest.normalized;
        if votes.unresolved.contains(label) {
            return;
        }
        let Some(prior) = dialog.prior_results.get(node) else {
            return;
        };
        // Map order is hash order, not submission order. Only one new receipt is unambiguous.
        let mut fresh = votes.results.iter().filter_map(|((name, hash), code)| {
            (name == label && !prior.contains(hash)).then_some(*code)
        });
        if let (Some(code), None) = (fresh.next(), fresh.next()) {
            let outcome = if code == 0 {
                Outcome::Counted
            } else {
                Outcome::Rejected { code }
            };
            dialog.outcomes.insert(node.to_owned(), outcome);
        }
    }

    pub(crate) fn on_vote_outcome(&mut self, ask: u64, node: &str, outcome: &Outcome) {
        if self.background.as_ref().is_some_and(|b| b.ask == ask) {
            if let Some(background) = &mut self.background {
                background.left = background.left.saturating_sub(1);
                if background.left == 0 {
                    self.background = None;
                    self.pending_refresh = true;
                }
            }
            return;
        }
        let Some(dialog) = &mut self.dialog else {
            return;
        };
        if dialog.ask != Some(ask) || dialog.step != Step::Sending {
            return;
        }
        if !dialog.attempt_nodes.iter().any(|n| n == node) {
            return;
        }
        if let Outcome::NotSent(evolite_api::voting::NotSent::Password(CoreError::TooManyTries {
            until,
        })) = outcome
        {
            dialog.refused = Some(*until);
        }
        dialog.outcomes.insert(node.to_owned(), outcome.clone());
        if dialog.outcomes.len() < dialog.attempt_nodes.len() {
            return;
        }
        let all_password = !dialog.outcomes.is_empty()
            && dialog.outcomes.values().all(|outcome| {
                matches!(
                    outcome,
                    Outcome::NotSent(evolite_api::voting::NotSent::Password(
                        CoreError::WrongPassword | CoreError::TooManyTries { .. }
                    ))
                )
            });
        if all_password {
            let error = dialog
                .outcomes
                .values()
                .find_map(|outcome| match outcome {
                    Outcome::NotSent(evolite_api::voting::NotSent::Password(error)) => {
                        Some(error.clone())
                    }
                    _ => None,
                })
                .unwrap_or(CoreError::WrongPassword);
            dialog.password.forget();
            dialog.password_error = Some(error);
            dialog.outcomes.clear();
            dialog.attempt_nodes.clear();
            dialog.ask = None;
            dialog.step = Step::Vote;
            // The recheck may have arrived while the attempt was in flight.
            self.sync_dialog_contest();
            return;
        }
        dialog.step = Step::Result;
    }

    pub(super) fn show(&mut self, ui: &mut Ui, a: &mut Assets, cx: &mut Ctx) -> bool {
        #[cfg(feature = "dev-tools")]
        self.apply_dev_preset(cx);
        if !self.open {
            return false;
        }
        if self.pending_refresh && self.dialog.is_none() {
            self.pending_refresh = false;
            self.refresh(cx);
        }
        #[cfg(feature = "dev-tools")]
        self.try_apply_dialog_preset(cx);
        list::draw(ui, a, cx, self);
        if let Some(mut dialog) = self.dialog.take() {
            let keep = vote::draw(ui, a, cx, self, &mut dialog);
            if keep {
                self.dialog = Some(dialog);
            } else if dialog.step == Step::Result {
                // The list shows the votes as the core has them now.
                self.refresh(cx);
            }
        }
        true
    }
}

pub(super) fn weight(node: &Masternode) -> u32 {
    if node.kind == MasternodeKind::Evonode {
        4
    } else {
        1
    }
}

pub(super) fn short_id(id: &str) -> String {
    let chars: Vec<char> = id.chars().collect();
    if chars.len() <= 14 {
        return id.to_owned();
    }
    let head: String = chars[..8].iter().collect();
    let tail: String = chars[chars.len() - 5..].iter().collect();
    format!("{head}…{tail}")
}

fn normalized_label(label: &str) -> String {
    label
        .to_lowercase()
        .chars()
        .map(|c| match c {
            'o' => '0',
            'i' | 'l' => '1',
            c => c,
        })
        .collect()
}

pub(super) fn display_name(contest: &Contest) -> String {
    contest
        .contenders
        .iter()
        .find(|c| normalized_label(&c.label) == contest.normalized)
        .or_else(|| contest.contenders.first())
        .map_or_else(|| contest.normalized.clone(), |c| c.label.clone())
}

/// Soonest first; a contest without a read deadline goes last; equal deadlines fall back to the
/// displayed name.
pub(super) fn by_deadline(a: &Contest, b: &Contest) -> std::cmp::Ordering {
    let by_name = || {
        display_name(a)
            .to_lowercase()
            .cmp(&display_name(b).to_lowercase())
    };
    match (a.ends_at, b.ends_at) {
        (Some(x), Some(y)) => x.cmp(&y).then_with(by_name),
        (Some(_), None) => std::cmp::Ordering::Less,
        (None, Some(_)) => std::cmp::Ordering::Greater,
        (None, None) => by_name(),
    }
}

pub(super) fn eligible_nodes<'a>(
    wallet: &'a evolite_api::Wallet,
    votes: &BTreeMap<String, VotesByNode>,
) -> Vec<&'a Masternode> {
    wallet
        .masternodes
        .iter()
        .filter(|node| {
            node.can_vote != evolite_api::VotingKeySource::No || votes.contains_key(&node.pro_tx)
        })
        .collect()
}

pub(super) fn node_vote(
    votes: &BTreeMap<String, VotesByNode>,
    node: &Masternode,
    contest: &Contest,
) -> NodeVote {
    match votes.get(&node.pro_tx) {
        Some(votes) => votes.for_contest(&contest.normalized, false),
        None => NodeVote::default(),
    }
}

fn choice_key(choice: &Choice) -> String {
    match choice {
        Choice::For(id) => format!("for:{id}"),
        Choice::Lock => "lock".into(),
        Choice::Abstain => "abstain".into(),
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum ContestState {
    NotConfirmed(usize),
    NotVoted,
    Differently,
    Voted(usize, usize),
    Abstained(usize, usize),
}

pub(super) struct ContestSummary {
    pub(super) state: ContestState,
    pub(super) needs_vote: bool,
}

pub(super) fn contest_state(
    wallet: &evolite_api::Wallet,
    votes: &BTreeMap<String, VotesByNode>,
    contest: &Contest,
) -> ContestSummary {
    let nodes = eligible_nodes(wallet, votes);
    let total = nodes.len();
    let mut voted = 0usize;
    let mut unclear = 0usize;
    let mut choices: BTreeSet<String> = BTreeSet::new();
    let mut abstain = true;
    for node in &nodes {
        let vote = node_vote(votes, node, contest);
        if vote.unclear {
            unclear += 1;
        }
        if let Some(current) = &vote.current
            && !vote.unclear
        {
            voted += 1;
            choices.insert(choice_key(current));
            abstain &= matches!(current, Choice::Abstain);
        }
    }
    let state = if unclear > 0 {
        ContestState::NotConfirmed(unclear)
    } else if total == 0 || voted == 0 {
        ContestState::NotVoted
    } else if voted < total {
        if choices.len() > 1 {
            ContestState::Differently
        } else {
            ContestState::Voted(voted, total)
        }
    } else if choices.len() > 1 {
        ContestState::Differently
    } else if abstain {
        ContestState::Abstained(total, total)
    } else {
        ContestState::Voted(total, total)
    };
    let needs_vote = total == 0 || unclear > 0 || voted < total || choices.len() > 1;
    ContestSummary { state, needs_vote }
}

pub(super) fn is_nodes_loading(wallet: &evolite_api::Wallet) -> bool {
    wallet
        .masternodes
        .iter()
        .any(|node| node.status == MasternodeStatus::Unknown)
}

#[cfg(feature = "dev-tools")]
pub(super) fn ready_nodes<'a>(
    wallet: &'a evolite_api::Wallet,
    votes: &BTreeMap<String, VotesByNode>,
    contest: &Contest,
    choice: &Choice,
) -> Vec<&'a Masternode> {
    wallet
        .masternodes
        .iter()
        .filter(|node| {
            node_vote(votes, node, contest).ready_for(choice)
                == evolite_api::voting::Readiness::Ready
        })
        .collect()
}

#[cfg(test)]
impl Voting {
    pub(crate) fn backdate_reading(&mut self, elapsed: Duration) {
        self.reading_since = Instant::now().checked_sub(elapsed);
    }

    pub(crate) fn reading_started_ago(&self) -> Option<Duration> {
        self.reading_since.map(|since| since.elapsed())
    }
}

#[cfg(feature = "dev-tools")]
mod preset_impl {
    use super::*;
    use evolite_core::scenario::{VotingFixture, fixture_outcome, voting_node_index};

    fn list_fixture(name: &str) -> Option<(VotingFixture, Filter, bool)> {
        Some(match name {
            "voting-contests" => (VotingFixture::Contests, Filter::All, true),
            "voting-contests-loading" => (VotingFixture::Contests, Filter::All, false),
            "voting-contests-partial" => (VotingFixture::ContestsPartial, Filter::All, true),
            "voting-contests-error" => (VotingFixture::ContestsError, Filter::All, true),
            "voting-contests-empty" => (VotingFixture::EmptyContests, Filter::All, true),
            "voting-contests-nodes-loading" => (VotingFixture::NodesLoading, Filter::All, true),
            "voting-all-voted" => (VotingFixture::AllVoted, Filter::NotAllVoted, true),
            _ => return None,
        })
    }

    fn dialog_fixture(name: &str) -> Option<(VotingFixture, &'static str)> {
        Some(match name {
            "voting-vote"
            | "voting-vote-selected"
            | "voting-vote-nodes"
            | "voting-vote-sending" => (VotingFixture::VoteFlow, "nakam0t0-dev"),
            "voting-vote-five" => (VotingFixture::Contests, "b0b"),
            "voting-vote-result" => (VotingFixture::OutcomesMixed, "nakam0t0-dev"),
            "voting-vote-ended" => (VotingFixture::ContestEnded, "nakam0t0-dev"),
            "voting-vote-no-nodes" => (VotingFixture::NoNodes, "nakam0t0-dev"),
            _ => return None,
        })
    }

    impl Voting {
        pub(super) fn apply_dev_preset(&mut self, cx: &mut Ctx) {
            if self.preset_applied {
                return;
            }
            let Some(name) = self.preset else {
                return;
            };
            if cx.snap.wallet.is_none() {
                return;
            }
            self.preset_applied = true;
            if let Some((_, filter, load)) = list_fixture(name) {
                self.open = true;
                self.filter = filter;
                if load {
                    self.refresh(cx);
                } else {
                    self.begin_reading();
                }
                return;
            }
            if dialog_fixture(name).is_some() {
                self.open = true;
                self.filter = Filter::All;
                self.pending_dialog_preset = Some(name);
                self.refresh(cx);
            }
        }

        pub(super) fn try_apply_dialog_preset(&mut self, cx: &mut Ctx) {
            let Some(name) = self.pending_dialog_preset else {
                return;
            };
            let Some((fixture, contest_name)) = dialog_fixture(name) else {
                self.pending_dialog_preset = None;
                return;
            };
            if !self.votes_done || self.contests.is_none() {
                return;
            }
            let Some(contest) = self
                .contests
                .as_ref()
                .and_then(|contests| {
                    contests
                        .iter()
                        .find(|contest| contest.normalized == contest_name)
                })
                .cloned()
            else {
                return;
            };
            self.pending_dialog_preset = None;
            let wallet = cx.wallet();
            let mut dialog = VoteDialog::new(contest.clone());
            let ready_for = |choice: &Choice| -> Vec<String> {
                ready_nodes(wallet, &self.votes, &contest, choice)
                    .iter()
                    .map(|node| node.pro_tx.clone())
                    .collect()
            };
            match name {
                "voting-vote" => {}
                "voting-vote-selected"
                | "voting-vote-nodes"
                | "voting-vote-sending"
                | "voting-vote-result" => {
                    if let Some(contender) = contest.contenders.get(1) {
                        let choice = Choice::For(contender.identity.clone());
                        let ready = ready_for(&choice);
                        dialog.selected = ready.iter().cloned().collect();
                        if name == "voting-vote-nodes" {
                            dialog.step = Step::Nodes;
                        }
                        if name == "voting-vote-sending" {
                            dialog.step = Step::Sending;
                            dialog.attempt_nodes = ready.clone();
                            for (i, node) in dialog.attempt_nodes.iter().enumerate().take(12) {
                                let outcome = if i == 11 {
                                    Outcome::Unclear
                                } else {
                                    Outcome::Counted
                                };
                                dialog.outcomes.insert(node.clone(), outcome);
                            }
                        }
                        if name == "voting-vote-result" {
                            dialog.step = Step::Result;
                            dialog.attempt_nodes = ready.clone();
                            for node in &dialog.attempt_nodes {
                                let outcome = voting_node_index(node)
                                    .and_then(|index| fixture_outcome(fixture, Some(index)))
                                    .unwrap_or(Outcome::Counted);
                                dialog.outcomes.insert(node.clone(), outcome);
                            }
                        }
                        dialog.choice = Some(choice);
                    }
                }
                "voting-vote-five" => {}
                "voting-vote-ended" => {
                    dialog.step = Step::Vote;
                }
                "voting-vote-no-nodes" => {
                    if let Some(contender) = contest.contenders.first() {
                        dialog.choice = Some(Choice::For(contender.identity.clone()));
                    }
                }
                _ => {}
            }
            self.dialog = Some(dialog);
            if name == "voting-vote-ended" {
                self.recheck_contests(cx);
            }
        }
    }
}

#[cfg(feature = "dev-tools")]
impl Voting {
    pub(crate) fn preset(&mut self, name: &'static str) {
        if name.starts_with("voting-") {
            self.preset = Some(name);
        }
    }
}

#[cfg(test)]
#[path = "../../../../../tests/reliability/dpns/screen.rs"]
mod reliability_dpns;

#[cfg(test)]
mod tests {
    use super::*;
    use evolite_api::voting::Contender;

    fn contest(normalized: &str, label: &str, ends_at: Option<Timestamp>) -> Contest {
        Contest {
            normalized: normalized.into(),
            contenders: vec![Contender {
                identity: "id".into(),
                label: label.into(),
                votes: 1,
            }],
            locked: 0,
            abstained: 0,
            ends_at,
        }
    }

    #[test]
    fn only_a_single_new_vote_receipt_can_resolve_an_unknown_outcome() {
        let mut voting = Voting::default();
        let mut dialog = VoteDialog::new(contest("name", "name", None));
        dialog.step = Step::Result;
        dialog.attempt_nodes.push("node".into());
        dialog.outcomes.insert("node".into(), Outcome::Unclear);
        let mut votes = VotesByNode::default();
        votes.results.insert(("name".into(), [1; 32]), 0);
        dialog.remember_receipts(&BTreeMap::new());
        voting.dialog = Some(dialog);
        voting.resolve_unclear("node", &votes);
        assert!(matches!(
            voting.dialog.as_ref().unwrap().outcomes["node"],
            Outcome::Unclear
        ));
        voting
            .dialog
            .as_mut()
            .unwrap()
            .remember_receipts(&BTreeMap::from([("node".into(), votes.clone())]));
        voting.resolve_unclear("node", &votes);
        assert!(matches!(
            voting.dialog.as_ref().unwrap().outcomes["node"],
            Outcome::Unclear
        ));
        votes.results.insert(("name".into(), [2; 32]), 17);
        votes.results.insert(("name".into(), [3; 32]), 0);
        voting.resolve_unclear("node", &votes);
        assert!(matches!(
            voting.dialog.as_ref().unwrap().outcomes["node"],
            Outcome::Unclear
        ));
        votes.results.remove(&("name".into(), [3; 32]));
        voting.resolve_unclear("node", &votes);
        assert!(matches!(
            voting.dialog.as_ref().unwrap().outcomes["node"],
            Outcome::Rejected { code: 17 }
        ));
    }

    #[test]
    fn only_a_complete_contest_read_can_establish_that_a_vote_ended() {
        let mut voting = Voting::default();
        for partial in [true, false] {
            voting.dialog = Some(VoteDialog::new(contest("name", "name", None)));
            voting.contests_ask = Some(2);
            voting.on_contests_read(2, &[], partial);
            assert_eq!(voting.contests_error, partial);
            if partial {
                assert!(voting.dialog.is_none());
            } else {
                assert!(matches!(
                    voting.dialog.as_ref().map(|d| d.step),
                    Some(Step::Ended)
                ));
            }
        }
    }

    #[test]
    fn a_complete_refresh_cannot_leave_a_removed_contender_selected() {
        let original = contest("100m", "Loom", Some(160));
        let mut replacement = original.clone();
        replacement.contenders[0].identity = "second".into();
        for step in [Step::Vote, Step::Nodes] {
            let mut dialog = VoteDialog::new(original.clone());
            dialog.step = step;
            dialog.choice = Some(Choice::For("id".into()));
            dialog.selected.insert("node".into());
            dialog.search = "node".into();
            dialog.password = Secret::new("demo".into());
            dialog.password_error = Some(CoreError::WrongPassword);
            let mut voting = Voting {
                open: true,
                contests: Some(vec![original.clone()]),
                dialog: Some(dialog),
                contests_ask: Some(7),
                ..Voting::default()
            };
            let fresh = std::slice::from_ref(&replacement);
            voting.on_contests_read(6, fresh, false);
            let unchanged = voting.dialog.as_ref().unwrap();
            assert_eq!(unchanged.contest, original);
            assert_eq!(unchanged.choice, Some(Choice::For("id".into())));
            assert!(unchanged.step == step && unchanged.selected.contains("node"));
            assert_eq!(voting.contests_ask, Some(7));

            voting.on_contests_read(7, fresh, false);
            assert_eq!(voting.contests.as_deref(), Some(fresh));
            let dialog = voting.dialog.as_ref().unwrap();
            assert!(dialog.step == Step::Vote);
            assert_eq!(dialog.choice, None);
            assert_eq!(dialog.contest, replacement);
            assert!(dialog.selected.is_empty() && dialog.search.is_empty());
            assert!(dialog.password.is_empty() && dialog.password_error.is_none());
        }
    }

    #[test]
    fn a_complete_refresh_shows_new_contenders_and_keeps_valid_choices() {
        let original = contest("100m", "Loom", None);
        let mut current = original.clone();
        current.ends_at = Some(160);
        current.contenders[0].votes = 4;
        current.contenders.insert(
            0,
            Contender {
                identity: "second".into(),
                label: "loom".into(),
                votes: 1,
            },
        );
        for choice in [Choice::For("id".into()), Choice::Lock, Choice::Abstain] {
            let mut dialog = VoteDialog::new(original.clone());
            dialog.step = Step::Nodes;
            dialog.choice = Some(choice.clone());
            dialog.selected.insert("node".into());
            let mut voting = Voting {
                dialog: Some(dialog),
                contests_ask: Some(7),
                ..Voting::default()
            };
            voting.on_contests_read(
                7,
                &[contest("other", "Other", None), current.clone()],
                false,
            );
            let dialog = voting.dialog.unwrap();
            assert_eq!(dialog.contest, current);
            assert!(dialog.step == Step::Nodes);
            assert_eq!(dialog.choice, Some(choice));
            assert!(dialog.selected.contains("node"));
        }
    }

    #[test]
    fn a_password_retry_uses_the_refresh_received_while_sending() {
        let original = contest("100m", "Loom", Some(160));
        let mut current = original.clone();
        current.contenders[0].identity = "second".into();
        let mut dialog = VoteDialog::new(original.clone());
        dialog.step = Step::Sending;
        dialog.choice = Some(Choice::For("id".into()));
        dialog.selected.insert("node".into());
        dialog.ask = Some(8);
        dialog.attempt_nodes.push("node".into());
        let mut voting = Voting {
            dialog: Some(dialog),
            contests_ask: Some(7),
            ..Voting::default()
        };
        voting.on_contests_read(7, std::slice::from_ref(&current), false);
        let sending = voting.dialog.as_ref().unwrap();
        assert!(sending.step == Step::Sending);
        assert_eq!(sending.contest, original);
        assert_eq!(sending.choice, Some(Choice::For("id".into())));

        voting.on_vote_outcome(
            8,
            "node",
            &Outcome::NotSent(evolite_api::voting::NotSent::Password(
                CoreError::TooManyTries { until: 150 },
            )),
        );
        let retry = voting.dialog.unwrap();
        assert!(retry.step == Step::Vote);
        assert_eq!(retry.contest, current);
        assert!(retry.choice.is_none() && retry.selected.is_empty());
        assert_eq!(retry.refused, Some(150));
    }

    #[test]
    fn partial_contests_respect_the_request_and_in_progress_vote() {
        let mut voting = Voting::default();
        let other = contest("other", "other", None);
        let current = contest("name", "name", None);
        for step in [Step::Vote, Step::Nodes, Step::Sending, Step::Result] {
            let mut dialog = VoteDialog::new(current.clone());
            dialog.step = step;
            voting.dialog = Some(dialog);
            voting.contests_ask = Some(7);
            voting.on_contests_read(6, std::slice::from_ref(&other), false);
            assert_eq!(voting.contests_ask, Some(7));
            assert!(voting.dialog.as_ref().unwrap().step == step);
            voting.on_contests_read(7, &[other.clone(), current.clone()], true);
            assert!(voting.contests_partial && !voting.contests_error);
            assert!(voting.dialog.as_ref().unwrap().step == step);
            voting.contests_ask = Some(8);
            voting.on_contests_read(8, std::slice::from_ref(&other), true);
            assert!(voting.contests_partial && !voting.contests_error);
            if matches!(step, Step::Vote | Step::Nodes) {
                assert!(voting.dialog.is_none());
            } else {
                assert!(voting.dialog.as_ref().unwrap().step == step);
            }
        }
    }

    #[test]
    fn contests_sort_by_deadline_with_undated_last_and_names_as_tie_break() {
        let mut list = [
            contest("a11ce", "alice", Some(11)),
            contest("sat0sh1", "satoshi", Some(13)),
            contest("b0b", "bob", Some(1)),
            contest("zzz", "zed", None),
            contest("aaa", "amy", None),
            contest("car0l", "carol", Some(1)),
        ];
        list.sort_by(by_deadline);
        let names: Vec<String> = list.iter().map(display_name).collect();
        assert_eq!(names, ["bob", "carol", "alice", "satoshi", "amy", "zed"]);
    }

    #[test]
    fn time_left_speaks_days_hours_and_minutes() {
        crate::i18n::set(crate::i18n::Lang::En);
        assert_eq!(strings::left_time(8 * 86_400), "8 days");
        assert_eq!(strings::left_time(20 * 3_600), "20 hours");
        assert_eq!(strings::left_time(45 * 60), "45 minutes");
    }

    #[test]
    fn a_foreign_background_batch_does_not_swallow_the_dialog_outcome() {
        let mut voting = Voting::default();
        let mut dialog = VoteDialog::new(contest("b0b", "bob", Some(1)));
        dialog.step = Step::Sending;
        dialog.ask = Some(2);
        dialog.attempt_nodes = vec!["node".into()];
        voting.dialog = Some(dialog);
        voting.background = Some(Background { ask: 1, left: 1 });
        voting.on_vote_outcome(2, "node", &Outcome::Counted);
        assert!(matches!(
            voting.dialog.as_ref().map(|d| d.step),
            Some(Step::Result)
        ));
        assert!(voting.background.is_some(), "the old batch is untouched");
        voting.on_vote_outcome(1, "other", &Outcome::Counted);
        assert!(voting.background.is_none());
        assert!(voting.pending_refresh);
    }

    #[test]
    fn the_wait_changes_after_a_minute_and_a_new_read_resets_it() {
        let mut voting = Voting::default();
        assert!(!voting.reading_slow());
        voting.begin_reading();
        assert!(!voting.reading_slow());
        voting.backdate_reading(Duration::from_secs(59));
        assert!(!voting.reading_slow());
        voting.backdate_reading(Duration::from_secs(60));
        assert!(voting.reading_slow());
        assert_eq!(voting.reading_left(), None);
        voting.begin_reading();
        assert!(!voting.reading_slow());
        assert!(
            voting
                .reading_started_ago()
                .is_some_and(|elapsed| elapsed < Duration::from_secs(5))
        );
    }

    #[test]
    fn answers_to_a_superseded_read_do_not_end_the_wait() {
        let mut voting = Voting {
            contests_ask: Some(12),
            votes_ask: Some(13),
            ..Voting::default()
        };
        voting.backdate_reading(Duration::from_secs(60));
        let contests = [contest("b0b", "bob", None)];
        voting.on_contests_read(10, &contests, false);
        voting.on_node_votes_read(11, None, &Default::default(), 0, 0);
        assert!(voting.contests.is_none());
        assert!(!voting.votes_done);
        assert!(voting.reading_slow());
    }
}

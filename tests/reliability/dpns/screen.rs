//! Headless tests registered directly under screens::voting.
use super::{Step, VoteDialog, Voting, next_ask};
use crate::screen_state::{ScreenState, Why};
use evolite_api::voting::{Choice, Contender, Contest, Outcome, VotesByNode};

fn contest(normalized: &str, label: &str, candidate: &str) -> Contest {
    Contest {
        normalized: normalized.into(),
        contenders: vec![Contender {
            identity: candidate.into(),
            label: label.into(),
            votes: 4,
        }],
        locked: 1,
        abstained: 0,
        ends_at: Some(160),
    }
}

fn sending(contest: Contest, ask: u64) -> VoteDialog {
    let mut dialog = VoteDialog::new(contest);
    dialog.step = Step::Sending;
    dialog.ask = Some(ask);
    dialog.attempt_nodes.push("node".into());
    dialog
}

#[test]
fn only_a_current_complete_list_can_end_the_missing_contest() {
    let first = contest("100m", "Loom", "first");
    let other = contest("m0ss", "Moss", "second");
    let mut view = Voting::default();
    let initial = next_ask();
    view.contests_ask = Some(initial);
    view.on_contests_read(initial, &[first.clone(), other.clone()], false);
    assert_eq!(view.contests.as_ref().unwrap().len(), 2);

    let mut dialog = VoteDialog::new(first.clone());
    dialog.step = Step::Nodes;
    dialog.choice = Some(Choice::Lock);
    dialog.selected.insert("node".into());
    view.dialog = Some(dialog);
    let partial = next_ask();
    view.contests_ask = Some(partial);
    let remaining = std::slice::from_ref(&other);
    view.on_contests_read(initial, remaining, false);
    assert_eq!(view.contests_ask, Some(partial));
    assert!(view.dialog.as_ref().unwrap().step == Step::Nodes);
    view.on_contests_read(partial, remaining, true);
    assert!(view.contests_partial && !view.contests_error);
    assert_eq!(view.contests.as_deref(), Some(remaining));
    assert!(
        view.dialog.is_none(),
        "partial list falsely ended the missing contest"
    );

    let retry = next_ask();
    view.contests_ask = Some(retry);
    view.on_contests_read(retry, &[other.clone(), first.clone()], false);
    assert_eq!(view.contests.as_ref().unwrap()[1], first);
    let mut dialog = VoteDialog::new(first);
    dialog.choice = Some(Choice::Lock);
    dialog.selected.insert("node".into());
    view.dialog = Some(dialog);
    let latest = next_ask();
    view.contests_ask = Some(latest);
    view.on_contests_read(latest, remaining, false);
    let ended = view.dialog.as_ref().unwrap();
    assert!(ended.step == Step::Ended && ended.choice.is_none() && ended.selected.is_empty());
    assert_eq!(ended.contest.normalized, "100m");
    assert_eq!(view.contests.as_deref(), Some(remaining));
    assert!(!view.contests_partial && !view.contests_error);
}

#[test]
fn a_wallet_switch_rejects_all_late_replies_even_for_the_same_node_and_name() {
    let old_list = next_ask();
    let old_votes = next_ask();
    let old_send = next_ask();
    let first = contest("100m", "Loom", "first");
    let second = contest("100m", "Loom", "second");
    let mut view = Voting {
        open: true,
        contests: Some(vec![first.clone()]),
        contests_ask: Some(old_list),
        votes_ask: Some(old_votes),
        dialog: Some(sending(first.clone(), old_send)),
        ..Default::default()
    };
    view.on_node_votes_read(old_votes, Some("node"), &VotesByNode::default(), 1, 2);
    assert_eq!(view.votes.len(), 1);
    view.forget(Why::WalletSwitch);
    assert!(
        !view.open && view.contests.is_none() && view.votes.is_empty() && view.dialog.is_none()
    );
    assert!(view.votes_ask.is_none() && view.contests_ask.is_none());
    let list = next_ask();
    let votes = next_ask();
    let send = next_ask();
    view.open = true;
    view.contests_ask = Some(list);
    view.votes_ask = Some(votes);
    view.dialog = Some(sending(second.clone(), send));

    view.on_contests_read(old_list, &[first], false);
    assert!(view.contests.is_none() && view.contests_ask == Some(list));
    view.on_node_votes_read(old_votes, Some("node"), &VotesByNode::default(), 2, 2);
    assert!(view.votes.is_empty() && !view.votes_done && view.votes_read == 0);
    view.on_vote_outcome(old_send, "node", &Outcome::Counted);
    let current = view.dialog.as_ref().unwrap();
    assert!(
        current.outcomes.is_empty(),
        "old wallet outcome entered the new dialog"
    );
    assert!(current.step == Step::Sending && current.contest == second);

    view.on_contests_read(list, std::slice::from_ref(&second), false);
    view.on_node_votes_read(votes, Some("node"), &VotesByNode::default(), 1, 1);
    view.on_vote_outcome(send, "node", &Outcome::Rejected { code: 17 });
    assert_eq!(view.contests, Some(vec![second]));
    assert!(view.votes_done && view.votes.len() == 1);
    let current = view.dialog.as_ref().unwrap();
    assert!(current.step == Step::Result);
    assert_eq!(current.outcomes["node"], Outcome::Rejected { code: 17 });
}

#[test]
fn a_foreign_receipt_cannot_settle_another_contests_unknown_vote() {
    let old = next_ask();
    let new = next_ask();
    let mut view = Voting {
        dialog: Some(sending(contest("100m", "Loom", "first"), old)),
        ..Default::default()
    };
    view.leave();
    assert!(view.dialog.is_none());
    let mut dialog = sending(contest("m0ss", "Moss", "second"), new);
    view.votes.insert("node".into(), VotesByNode::default());
    dialog.remember_receipts(&view.votes);
    view.dialog = Some(dialog);
    view.on_vote_outcome(old, "node", &Outcome::Counted);
    assert!(view.dialog.as_ref().unwrap().outcomes.is_empty());
    view.on_vote_outcome(new, "node", &Outcome::Unclear);
    let mut history = VotesByNode::default();
    history.results.insert(("100m".into(), [1; 32]), 0);
    let mut check = |history: &VotesByNode, expected| {
        let ask = next_ask();
        view.votes_ask = Some(ask);
        view.on_node_votes_read(ask, Some("node"), history, 1, 1);
        let dialog = view.dialog.as_ref().unwrap();
        assert!(dialog.step == Step::Result);
        assert_eq!(dialog.outcomes.len(), 1);
        assert_eq!(
            dialog.outcomes["node"], expected,
            "receipt crossed contest boundary"
        );
    };
    check(&history, Outcome::Unclear);
    history.results.insert(("m0ss".into(), [2; 32]), 19);
    history.unresolved.insert("m0ss".into());
    check(&history, Outcome::Unclear);
    history.unresolved.clear();
    check(&history, Outcome::Rejected { code: 19 });
}

#[test]
fn a_complete_refresh_cannot_leave_a_removed_contender_selected() {
    let first = contest("100m", "Loom", "first");
    let replacement = contest("100m", "Loom", "second");
    let mut dialog = VoteDialog::new(first);
    dialog.choice = Some(Choice::For("first".into()));
    dialog.selected.insert("node".into());
    let ask = next_ask();
    let mut view = Voting {
        open: true,
        dialog: Some(dialog),
        contests_ask: Some(ask),
        ..Default::default()
    };
    view.on_contests_read(ask, std::slice::from_ref(&replacement), false);
    assert_eq!(view.contests, Some(vec![replacement]));
    assert!(
        !view
            .dialog
            .as_ref()
            .is_some_and(|dialog| dialog.step == Step::Ended)
    );
    assert!(
        !view.dialog.as_ref().is_some_and(|dialog| {
            matches!(dialog.step, Step::Vote | Step::Nodes)
                && dialog.choice == Some(Choice::For("first".into()))
        }),
        "removed contender remains selected after a complete refresh"
    );
}

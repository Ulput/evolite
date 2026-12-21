//! Registered under real::ops::voting. Inject only the per-node history read.
use super::{history_for_display, read_nodes};
use evolite_api::voting::{Choice, Readiness, VotesByNode};
use evolite_api::{Event, VotingKeySource};
use std::cell::Cell;
use std::sync::mpsc;
use std::time::Duration;
use tokio::sync::watch;

fn nodes() -> Vec<(String, [u8; 20], VotingKeySource)> {
    ["first", "second", "third"]
        .into_iter()
        .map(|node| (node.into(), [0; 20], VotingKeySource::Typed))
        .collect()
}

fn history() -> VotesByNode {
    VotesByNode {
        read: true,
        allowed: 3,
        votes: [
            ("100m".into(), (Choice::Lock, 2)),
            ("m0ss".into(), (Choice::Abstain, 1)),
        ]
        .into(),
        ..Default::default()
    }
}

#[tokio::test]
async fn one_failed_history_preserves_the_other_node_events_and_contest_limits() {
    let (_hold, lock) = watch::channel(());
    let (out, events) = mpsc::channel();
    let calls = Cell::new(0);
    read_nodes(nodes(), true, 41, lock, &out, |node, _, _| {
        calls.set(calls.get() + 1);
        let result = match node.as_str() {
            "first" => Ok(history()),
            "second" => Err("offline".into()),
            "third" => {
                let mut view = history();
                view.unresolved.insert("100m".into());
                Ok(view)
            }
            _ => panic!("unexpected history request"),
        };
        let mut view = history_for_display(result);
        // Model the availability flag added by the journal, without a signer.
        view.has_key = true;
        std::future::ready(Some(view))
    })
    .await;
    assert_eq!(calls.get(), 3);
    for (index, expected) in ["first", "second", "third"].into_iter().enumerate() {
        let Event::NodeVotesRead {
            ask,
            node,
            read,
            total,
            votes,
        } = events.try_recv().unwrap()
        else {
            panic!("unexpected event instead of node history");
        };
        assert_eq!(
            (ask, node.as_deref(), read, total),
            (41, Some(expected), index + 1, 3)
        );
        let loom = votes.for_contest("100m", false);
        let moss = votes.for_contest("m0ss", false);
        if index == 1 {
            assert!(!votes.read && votes.votes.is_empty());
            assert_eq!(loom.ready_for(&Choice::Lock), Readiness::Unread);
            assert_eq!(moss.ready_for(&Choice::Lock), Readiness::Unread);
        } else {
            assert_eq!(votes.votes.len(), 2);
            let expected = if index == 0 {
                Readiness::Last
            } else {
                Readiness::Unclear
            };
            assert_eq!(loom.ready_for(&Choice::Abstain), expected);
            assert_eq!(moss.ready_for(&Choice::Lock), Readiness::Ready);
            assert_eq!((loom.current, loom.used), (Some(Choice::Lock), 2));
            assert_eq!((moss.current, moss.used), (Some(Choice::Abstain), 1));
        }
    }
    assert!(matches!(events.try_recv(), Err(mpsc::TryRecvError::Empty)));
}

#[tokio::test]
async fn lost_or_racing_second_reply_cannot_complete_a_cancelled_read() {
    for lost in [true, false] {
        let (cancel, lock) = watch::channel(());
        let (out, events) = mpsc::channel();
        let calls = Cell::new(0);
        let reading = read_nodes(nodes(), true, 42, lock, &out, |node, _, _| {
            let cancel = &cancel;
            let calls = &calls;
            async move {
                calls.set(calls.get() + 1);
                if node == "second" {
                    cancel.send_replace(());
                    if lost {
                        std::future::pending::<()>().await;
                    }
                }
                Some(history())
            }
        });
        tokio::time::timeout(Duration::from_secs(3), reading)
            .await
            .expect("cancelled history read stalled");
        assert_eq!(calls.get(), 2);
        let received: Vec<_> = events.try_iter().collect();
        assert_eq!(
            received.len(),
            1,
            "a cancelled reply escaped into the event stream"
        );
        assert!(matches!(&received[0], Event::NodeVotesRead {
            ask: 42, node: Some(node), votes, read: 1, total: 3
        } if node == "first" && votes == &history()));
    }
}

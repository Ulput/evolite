//! On the demo core: voting for contested names — the contest list and its states, the open
//! window, the nodes choice, sending, the result and the header action that opens the list.

use super::*;

fn opened(preset: &str, lang: &str) -> (std::sync::MutexGuard<'static, ()>, Kit) {
    demo_app_with_args(preset, lang, &["--network", "testnet"])
}

/// Waits for `what` and lets the frame settle: a dialog takes its place on the next frame, so a
/// click on the frame its words first appear could miss a control that moved.
fn wait_shown(kit: &mut Kit, what: &str, done: impl Fn(&Kit) -> bool) {
    wait_for(kit, what, done);
    kit.run_steps(3);
}

fn contest_row<'k>(kit: &'k Kit, name: &str) -> egui_kittest::Node<'k> {
    let prefix = format!("{name}, ");
    kit.query_all_by_role(Role::Button)
        .find(|n| {
            n.accesskit_node()
                .label()
                .is_some_and(|l| l.starts_with(&prefix))
        })
        .unwrap_or_else(|| panic!("no contest row for {name}"))
}

fn has_contest_row(kit: &Kit, name: &str) -> bool {
    let prefix = format!("{name}, ");
    kit.query_all_by_role(Role::Button).any(|n| {
        n.accesskit_node()
            .label()
            .is_some_and(|l| l.starts_with(&prefix))
    })
}

/// The dialog's own «Close» button in its footer (the header cross keeps the same name).
fn footer_close(kit: &Kit) {
    kit.query_all_by_role_and_label(Role::Button, "Close")
        .last()
        .expect("the footer Close")
        .click();
}

fn option<'k>(kit: &'k Kit, name: &str) -> egui_kittest::Node<'k> {
    kit.query_all_by_role(Role::RadioButton)
        .find(|n| {
            n.accesskit_node()
                .label()
                .is_some_and(|l| l.starts_with(name))
        })
        .unwrap_or_else(|| panic!("no option starting with {name}"))
}

#[test]
fn list_shows_the_contests_and_the_window_sends_a_vote() {
    let (_turn, mut kit) = opened("voting-contests", "en");
    kit.set_size(egui::vec2(1024.0, 1024.0));
    wait_shown(&mut kit, "the contests", |kit| {
        has_words(kit, "5 contenders · lock: 30 votes") && has_words(kit, "All · 6")
    });
    assert!(has_words(
        &kit,
        "Names in dispute are decided by masternode votes. Voting is free. Soonest first."
    ));
    assert!(has_words(&kit, "Where not everyone voted · 5"));
    assert!(has_words(&kit, "voted 31 of 37"));
    assert!(has_words(&kit, "2 votes not confirmed"));
    assert!(has_words(&kit, "nodes: differently"));
    assert!(has_words(&kit, "37 of 37: abstained"));
    contest_row(&kit, "bob").click();
    kit.run_steps(3);
    wait_shown(&mut kit, "the vote window", |kit| {
        has_words(kit, "Name bob")
    });
    assert!(has_words(
        &kit,
        "Give the name to a contender (spelling · identity id)"
    ));
    assert!(has_words(
        &kit,
        "Choose an option — evolite will count and mark all ready nodes."
    ));
    assert!(!enabled(&kit, "Cast vote"), "no choice and no password yet");
    option(&kit, "bob 8rd3Ux7p").click();
    kit.run_steps(3);
    assert!(has_words(&kit, "All ready: 6 nodes · weight 6"));
    assert!(has_words(&kit, "Unavailable 31: already votes so: 31"));
    assert!(has_words(
        &kit,
        "A vote by several nodes at once shows that one person owns them."
    ));
    assert!(has_words(
        &kit,
        "Weight: an evonode gives 4 votes, a masternode — 1."
    ));
    type_password(&mut kit, "demo");
    wait_shown(&mut kit, "the cast button on", |kit| {
        enabled(kit, "Cast vote · 6 nodes")
    });
    button(&kit, "Cast vote · 6 nodes").click();
    wait_shown(&mut kit, "the result", |kit| has_words(kit, "Counted 6"));
    assert!(has_words(&kit, "Vote for the contender"));
    button(&kit, "Done").click();
    kit.run_steps(3);
    assert!(!has_words(&kit, "Name bob"), "the window closed");
    assert!(has_words(&kit, "Voting for names"));
}

#[test]
fn list_sorts_by_deadline_and_shows_the_time_left() {
    let (_turn, mut kit) = opened("voting-contests", "en");
    kit.set_size(egui::vec2(1024.0, 1024.0));
    wait_shown(&mut kit, "the contests", |kit| has_words(kit, "All · 6"));
    let names = ["bob", "dash", "nakamoto-dev", "alice", "carol", "satoshi"];
    let tops: Vec<f32> = names
        .iter()
        .map(|name| contest_row(&kit, name).rect().top())
        .collect();
    assert!(
        tops.windows(2).all(|pair| pair[0] < pair[1]),
        "deadline order, not the fixture or name order: {tops:?}"
    );
    assert!(
        contest_row(&kit, "alice").rect().top() > contest_row(&kit, "bob").rect().top(),
        "deadline order differs from name order"
    );
    assert!(has_words(
        &kit,
        "20 hours left · 5 contenders · lock: 30 votes"
    ));
    contest_row(&kit, "nakamoto-dev").click();
    kit.run_steps(3);
    wait_shown(&mut kit, "the vote window", |kit| {
        has_words(kit, "Name nakamoto-dev")
    });
    assert!(has_words(&kit, "8 days left"));
    assert!(has_words(&kit, "result ≈"));
}

#[test]
fn search_narrows_the_list_and_the_filter_counts_the_rest() {
    let (_turn, mut kit) = opened("voting-contests", "en");
    kit.set_size(egui::vec2(1024.0, 1024.0));
    wait_shown(&mut kit, "the contests", |kit| {
        has_words(kit, "5 contenders · lock: 30 votes") && has_words(kit, "All · 6")
    });
    kit.get_by_role_and_label(Role::Button, "Where not everyone voted · 5")
        .click();
    kit.run_steps(3);
    assert!(has_words(&kit, "Shown 5 of 6"));
    assert!(!has_contest_row(&kit, "satoshi"));
    kit.get_by_role_and_label(Role::Button, "All · 6").click();
    kit.run_steps(3);
    retype(&mut kit, "Name", "bob");
    wait_for(&mut kit, "the search result", |kit| {
        has_words(kit, "Shown 1 of 6")
    });
    assert!(has_contest_row(&kit, "bob"));
    assert!(!has_contest_row(&kit, "alice"));
}

#[test]
fn list_reading_failed_partial_empty_and_nodes_loading() {
    {
        let (_turn, mut kit) = opened("voting-contests-loading", "en");
        wait_for(&mut kit, "the loading words", |kit| {
            has_words(kit, "Reading contests...")
        });
        assert!(has_words(
            &kit,
            "The network's answers are checked by proof, it takes up to a minute."
        ));
        assert!(!has_contest_row(&kit, "bob"));
    }
    {
        let (_turn, mut kit) = opened("voting-contests-error", "en");
        wait_shown(&mut kit, "the read failure", |kit| {
            has_words(kit, "Could not read contests")
        });
        assert!(has_words(
            &kit,
            "No answer from the network. Your votes have not changed."
        ));
        button(&kit, "Check again").click();
        kit.run_steps(3);
        wait_for(&mut kit, "the failure again", |kit| {
            has_words(kit, "Could not read contests")
        });
    }
    {
        let (_turn, mut kit) = opened("voting-contests-partial", "en");
        wait_for(&mut kit, "the partial list", |kit| {
            has_words(kit, "Not all contests were read")
        });
        assert!(has_contest_row(&kit, "bob"));
    }
    {
        let (_turn, mut kit) = opened("voting-contests-empty", "en");
        wait_for(&mut kit, "the empty list", |kit| {
            has_words(kit, "There are no open name contests now")
        });
        assert!(has_words(&kit, "Votes proved by Platform · updated "));
    }
    {
        let (_turn, mut kit) = opened("voting-contests-nodes-loading", "en");
        wait_shown(&mut kit, "the loading nodes", |kit| {
            has_words(kit, "The masternode list is still loading")
        });
        assert!(!has_contest_row(&kit, "bob"));
    }
}

/// After a minute without an answer the promise of a minute gives way to the existing
/// no-answer line and a read-only «Check again»; clicking it starts a fresh wait.
#[test]
fn a_slow_read_offers_a_read_only_check_again_after_a_minute() {
    let (_turn, mut kit) = opened("voting-contests-loading", "en");
    wait_for(&mut kit, "the loading words", |kit| {
        has_words(kit, "Reading contests...")
    });
    let proof = "The network's answers are checked by proof, it takes up to a minute.";
    let no_answer = "No answer from the network. Your votes have not changed.";
    assert!(has_words(&kit, proof));
    assert!(!has_words(&kit, "Check again"));

    kit.state_mut()
        .voting
        .backdate_reading(Duration::from_secs(59));
    kit.run_steps(2);
    assert!(has_words(&kit, proof), "under a minute the promise stays");
    assert!(!has_words(&kit, no_answer));
    assert!(!has_words(&kit, "Check again"));

    kit.state_mut()
        .voting
        .backdate_reading(Duration::from_secs(60));
    kit.run_steps(2);
    assert!(has_words(&kit, "Reading contests..."));
    assert!(!has_words(&kit, proof));
    assert!(has_words(&kit, no_answer));
    assert!(enabled(&kit, "Check again"));
    assert!(
        !has_words(&kit, "Cast vote"),
        "nothing to sign or vote here"
    );

    button(&kit, "Check again").click();
    wait_for(&mut kit, "the contests read", |kit| {
        has_words(kit, "All · 6")
    });
    assert!(
        kit.state()
            .voting
            .reading_started_ago()
            .is_some_and(|elapsed| elapsed < Duration::from_secs(5)),
        "Check again starts a new read and resets the wait"
    );
    assert!(!has_words(&kit, no_answer));
    assert!(
        !has_words(&kit, "Cast vote"),
        "checking again votes nothing"
    );
}

#[test]
fn all_voted_filter_offers_every_contest() {
    let (_turn, mut kit) = opened("voting-all-voted", "en");
    wait_shown(&mut kit, "all voted", |kit| {
        has_words(kit, "All your nodes have voted")
    });
    assert!(has_words(
        &kit,
        "There are no open contests left where your nodes have not voted yet."
    ));
    button(&kit, "Show all contests").click();
    kit.run_steps(3);
    wait_for(&mut kit, "the contests", |kit| has_words(kit, "All · 6"));
    assert!(has_contest_row(&kit, "bob"));
}

#[test]
fn vote_window_offers_the_options_before_a_choice() {
    let (_turn, mut kit) = opened("voting-vote", "en");
    wait_for(&mut kit, "the empty choice", |kit| {
        has_words(
            kit,
            "Choose an option — evolite will count and mark all ready nodes.",
        )
    });
    assert!(has_words(&kit, "Name nakamoto-dev"));
    assert!(has_words(
        &kit,
        "Give the name to a contender (identity id)"
    ));
    assert!(has_words(&kit, "Block the name"));
    assert!(has_words(&kit, "Abstain"));
    assert!(!has_words(&kit, "All ready:"));
    assert!(!enabled(&kit, "Cast vote"));
}

#[test]
fn vote_window_marks_the_ready_nodes_and_counts_the_weight() {
    let (_turn, mut kit) = opened("voting-vote-selected", "en");
    wait_for(&mut kit, "the selected choice", |kit| {
        has_words(kit, "All ready: 31 nodes · weight 49")
    });
    assert!(has_words(&kit, "3 not marked: their last vote"));
    assert!(has_words(
        &kit,
        "Unavailable 3: already votes so: 1 · previous vote not confirmed: 1 · key refused by the network, possibly changed: 1"
    ));
    assert!(has_words(
        &kit,
        "A vote by several nodes at once shows that one person owns them."
    ));
    assert!(has_words(
        &kit,
        "Weight: an evonode gives 4 votes, a masternode — 1."
    ));
    assert!(has_words(&kit, "Cast vote · 31 nodes"));
    assert!(!enabled(&kit, "Cast vote · 31 nodes"));
}

#[test]
fn vote_window_with_five_contenders_shows_spellings_and_ids() {
    let (_turn, mut kit) = opened("voting-vote-five", "en");
    wait_for(&mut kit, "the five contenders", |kit| {
        has_words(kit, "Give the name to a contender (spelling · identity id)")
    });
    assert!(has_words(&kit, "Name bob"));
    assert!(has_words(&kit, "20 hours left · 5 contenders · result ≈"));
    assert!(has_words(&kit, "bob 8rd3Ux7p"));
    assert!(has_words(&kit, "Bob 8rd3Ux7p"));
    assert_eq!(
        kit.query_all_by_role(Role::RadioButton).count(),
        7,
        "five contenders, blocking and abstaining"
    );
}

#[test]
fn nodes_choice_searches_counts_and_returns_to_the_window() {
    let (_turn, mut kit) = opened("voting-vote-nodes", "en");
    wait_shown(&mut kit, "the nodes choice", |kit| {
        has_words(kit, "Marked 31 of 37 · weight 49")
    });
    assert!(has_words(&kit, "Which nodes"));
    assert!(has_words(&kit, "Name nakamoto-dev"));
    assert!(has_words(&kit, "All ready"));
    assert!(has_words(&kit, "Clear all"));
    assert!(has_words(
        &kit,
        "Checking a node with its last vote spends it: after that the node cannot vote in this contest."
    ));
    assert!(has_words(&kit, "last vote"));
    retype(&mut kit, "IP", "100.10");
    wait_shown(&mut kit, "one node found", |kit| {
        has_words(kit, "Shown 1 of 37")
    });
    assert!(has_words(&kit, "Masternode · 198.51.100.10:19999"));
    button(&kit, "Clear all").click();
    kit.run_steps(3);
    assert!(has_words(&kit, "Marked 0 of 37 · weight 0"));
    button(&kit, "All ready").click();
    kit.run_steps(3);
    assert!(has_words(&kit, "Marked 31 of 37 · weight 49"));
    button(&kit, "Done").click();
    kit.run_steps(3);
    wait_for(&mut kit, "back in the window", |kit| {
        has_words(kit, "All ready: 31 nodes · weight 49")
    });
    assert!(has_words(&kit, "Name nakamoto-dev"));
    assert!(has_words(&kit, "Cast vote · 31 nodes"));
}

#[test]
fn sending_shows_the_progress_and_closes_to_the_list() {
    let (_turn, mut kit) = opened("voting-vote-sending", "en");
    wait_shown(&mut kit, "the sending progress", |kit| {
        has_words(kit, "Processed 12 of 31")
    });
    assert!(has_words(&kit, "Vote for the contender"));
    assert!(has_words(&kit, "Counted 11"));
    assert!(has_words(&kit, "Unclear 1"));
    assert!(has_words(&kit, "Queued 19"));
    assert!(has_words(
        &kit,
        "The vote could have passed. The check runs after a restart and by “Check again” on the result screen."
    ));
    assert!(has_words(
        &kit,
        "If the wallet locks, these votes will not be sent."
    ));
    assert!(has_words(
        &kit,
        "Sending continues if you close the window."
    ));
    footer_close(&kit);
    kit.run_steps(3);
    assert!(!has_words(&kit, "Processed 12 of 31"), "the window closed");
    assert!(has_words(&kit, "Voting for names"));
}

#[test]
fn result_groups_outcomes_and_checks_the_network_again() {
    let (_turn, mut kit) = opened("voting-vote-result", "en");
    wait_shown(&mut kit, "the result", |kit| has_words(kit, "Counted 26"));
    assert!(has_words(&kit, "Vote for the contender"));
    assert!(has_words(&kit, "Unclear 2"));
    assert!(has_words(&kit, "Unsent 2"));
    assert!(has_words(&kit, "Rejected 1"));
    assert!(has_words(
        &kit,
        "Votes could have passed. evolite will check the network after a restart and by “Check again”; for now these nodes cannot vote in this contest."
    ));
    assert!(has_words(&kit, "2 nodes did not reach the network:"));
    assert!(has_words(&kit, "already votes so: 1"));
    assert!(has_words(
        &kit,
        "The network rejected the vote: such a vote already exists (code 40304)."
    ));
    button(&kit, "Show nodes").click();
    kit.run_steps(3);
    assert!(has_words(&kit, "Hide nodes"));
    assert!(has_words(&kit, "Masternode · 198.51.100.30:19999"));
    button(&kit, "Check again").click();
    kit.run_steps(3);
    wait_shown(&mut kit, "the result after the check", |kit| {
        has_words(kit, "Counted 26")
    });
    button(&kit, "Done").click();
    kit.run_steps(3);
    assert!(!has_words(&kit, "Counted 26"));
    assert!(has_words(&kit, "Voting for names"));
}

#[test]
fn an_unclear_vote_blocks_a_reopened_contest_until_a_confirmed_result() {
    use evolite_api::Command;
    use evolite_api::voting::{Choice, Outcome, VotesByNode};
    use evolite_core::scenario::{
        VotingFixture, fixture_contests, fixture_outcome, voting_node_index,
    };

    let (_turn, mut kit) = opened("voting-vote-result", "en");
    kit.set_size(egui::vec2(1024.0, 1024.0));
    wait_shown(&mut kit, "the unclear result", |kit| {
        has_words(kit, "Unclear 2")
    });
    button(&kit, "Done").click();
    wait_shown(&mut kit, "back at the contests", |kit| {
        !has_words(kit, "Unclear 2") && has_contest_row(kit, "nakamoto-dev")
    });

    // Isolate one of the result's unclear nodes so no other node can enable the button.
    let fixture = VotingFixture::OutcomesMixed;
    let node = wallet_of(&kit)
        .masternodes
        .into_iter()
        .find(|n| fixture_outcome(fixture, voting_node_index(&n.pro_tx)) == Some(Outcome::Unclear))
        .expect("an unclear node");
    let contests = fixture_contests(fixture, chrono::Utc::now().timestamp());
    let contest = contests
        .iter()
        .find(|c| c.normalized == "nakam0t0-dev")
        .unwrap();
    let name = &contest.normalized;
    let mut votes = VotesByNode {
        has_key: true,
        allowed: 5,
        read: true,
        ..Default::default()
    };
    votes.unresolved.insert(name.clone());

    // Answer the screen's own read requests. The demo result preset does not persist attempts.
    let reopen = |kit: &mut Kit, votes: &VotesByNode| {
        kit.get_by_role_and_label(Role::Link, "Back: Masternodes")
            .click();
        wait_shown(kit, "the masternodes header", |kit| {
            has_words(kit, "Create masternode")
        });
        with_wallet(kit, |w| w.masternodes = vec![node.clone()]);
        let app = kit.state_mut();
        let mut commands = Vec::new();
        app.voting.open(&mut crate::context::Ctx::new(
            app.snapshot.as_ref().unwrap(),
            &mut commands,
            &mut None,
        ));
        for command in commands {
            match command {
                Command::ReadVotingContests { ask } => {
                    app.voting.on_contests_read(ask, &contests, false)
                }
                Command::ReadNodeVotes { ask, nodes: None } => {
                    app.voting
                        .on_node_votes_read(ask, Some(&node.pro_tx), votes, 1, 1);
                }
                _ => panic!("reopening voting should only read contests and node votes"),
            }
        }
        wait_shown(kit, "the reopened list", |kit| {
            has_contest_row(kit, "nakamoto-dev")
        });
        contest_row(kit, "nakamoto-dev").click();
        wait_shown(kit, "the reopened vote window", |kit| {
            has_words(kit, "Name nakamoto-dev")
        });
        // A different choice would be ready even if the original choice is now visible.
        option(kit, "Block the name").click();
        kit.run_steps(3);
    };
    let assert_blocked = |kit: &mut Kit| {
        assert!(has_words(kit, "No node can vote"));
        assert!(has_words(kit, "previous vote not confirmed: 1"));
        assert!(!has_words(kit, "Cast vote"));
        assert!(kit.query_all_by_role(Role::PasswordInput).next().is_none());
        footer_close(kit);
        kit.run_steps(3);
    };

    reopen(&mut kit, &votes);
    assert_blocked(&mut kit);
    let choice = Choice::For(contest.contenders[1].identity.clone());
    votes.votes.insert(name.clone(), (choice, 1));
    reopen(&mut kit, &votes);
    assert_blocked(&mut kit);

    votes.results.insert((name.clone(), [1; 32]), 0);
    votes.unresolved.remove(name);
    reopen(&mut kit, &votes);
    type_password(&mut kit, "demo");
    assert!(enabled(&kit, "Cast vote · 1 node"));
}

#[test]
fn ended_contest_and_no_voting_nodes_close_without_a_password() {
    {
        let (_turn, mut kit) = opened("voting-vote-ended", "en");
        wait_shown(&mut kit, "the ended contest", |kit| {
            has_words(kit, "The contest ended")
        });
        assert!(has_words(
            &kit,
            "This contest ended while the window was open. No vote was sent; your votes have not changed."
        ));
        assert!(has_words(&kit, "Choose another contest in the list."));
        assert!(kit.query_all_by_role(Role::PasswordInput).next().is_none());
        footer_close(&kit);
        kit.run_steps(3);
        assert!(!has_words(&kit, "The contest ended"));
        assert!(has_words(&kit, "Voting for names"));
        assert!(!has_contest_row(&kit, "nakamoto-dev"));
    }
    {
        let (_turn, mut kit) = opened("voting-vote-no-nodes", "en");
        wait_shown(&mut kit, "no nodes can vote", |kit| {
            has_words(kit, "No node can vote")
        });
        assert!(has_words(&kit, "All 37 nodes are unavailable:"));
        assert!(has_words(&kit, "· already voting so: 31"));
        assert!(has_words(&kit, "· previous vote not confirmed: 2"));
        assert!(has_words(
            &kit,
            "· key refused by the network, possibly changed: 4"
        ));
        assert!(kit.query_all_by_role(Role::PasswordInput).next().is_none());
        footer_close(&kit);
        kit.run_steps(3);
        assert!(!has_words(&kit, "No node can vote"));
        assert!(has_words(&kit, "Voting for names"));
    }
}

#[test]
fn header_action_opens_voting_and_the_back_link_returns() {
    let (_turn, mut kit) = opened("masternodes", "en");
    wait_shown(&mut kit, "the masternodes header", |kit| {
        has_words(kit, "Create masternode")
    });
    assert!(has_words(&kit, "Voting for names"));
    button(&kit, "Voting for names").click();
    kit.run_steps(3);
    wait_shown(&mut kit, "the voting list", |kit| {
        link_to(kit, "Masternodes")
    });
    assert!(has_words(&kit, "Voting for names"));
    assert!(!has_words(&kit, "Create masternode"));
    kit.get_by_role_and_label(Role::Link, "Back: Masternodes")
        .click();
    kit.run_steps(3);
    assert!(has_words(&kit, "Create masternode"));
}

fn voting_in_dialog(kit: &Kit, n: &egui_kittest::Node<'_>) -> bool {
    let Some(dialog) = crate::components::dialog_seen(&kit.ctx) else {
        return false;
    };
    let mut parent = n.accesskit_node().parent();
    while let Some(up) = parent {
        if dialog.nodes.contains(&up.locate().0.0) {
            return true;
        }
        parent = up.parent();
    }
    false
}

fn voting_label_rect(kit: &Kit, part: &str) -> egui::Rect {
    kit.query_all_by_role(Role::Label)
        .filter(|n| voting_in_dialog(kit, n))
        .find(|n| {
            n.accesskit_node().label().is_some_and(|l| says(&l, part))
                || n.value().is_some_and(|v| says(&v, part))
        })
        .map(|n| n.rect())
        .unwrap_or_else(|| panic!("no label containing {part:?}"))
}

fn voting_labelled_near(kit: &Kit, title: egui::Rect) -> egui::Rect {
    let same = |a: egui::Rect, b: egui::Rect| {
        (a.min - b.min).length() < 0.5 && (a.max - b.max).length() < 0.5
    };
    let distance = |rect: egui::Rect| {
        let dx = (rect.left() - title.right())
            .max(0.0)
            .max(title.left() - rect.right());
        let dy = (rect.top() - title.bottom())
            .max(0.0)
            .max(title.top() - rect.bottom());
        dx.hypot(dy)
    };
    kit.query_all_by_role(Role::Label)
        .filter(|n| voting_in_dialog(kit, n))
        .map(|n| n.rect())
        .filter(|rect| !same(*rect, title))
        .min_by(|a, b| distance(*a).total_cmp(&distance(*b)))
        .unwrap_or_else(|| panic!("no label near {title:?}"))
}

fn voting_scroll_bar_rects(kit: &Kit) -> Vec<egui::Rect> {
    let Some(dialog) = crate::components::dialog_seen(&kit.ctx) else {
        return Vec::new();
    };
    kit.query_all_by_role(Role::ScrollBar)
        .filter(|n| {
            let mut parent = n.accesskit_node().parent();
            while let Some(up) = parent {
                if dialog.nodes.contains(&up.locate().0.0) {
                    return true;
                }
                parent = up.parent();
            }
            false
        })
        .map(|n| n.rect())
        .collect()
}

fn voting_has_label(kit: &Kit, text: &str) -> bool {
    kit.query_all(By::new().role(Role::Label).value(text))
        .next()
        .is_some()
}

fn voting_shown_rect(kit: &Kit, lang: crate::i18n::Lang) -> egui::Rect {
    for shown in 1..6 {
        let key = format!("Shown {shown} of 6");
        let translated = crate::i18n::t_in(lang, &key).into_owned();
        let marked = crate::i18n::own(&translated);
        let shown_text = crate::i18n::visual(&marked).replace(['\u{2068}', '\u{2069}'], "");
        let spoken = crate::i18n::spoken(&key);
        if let Some(node) = kit.query_all_by_role(Role::Label).find(|n| {
            n.accesskit_node()
                .label()
                .is_some_and(|l| l == shown_text || l == spoken)
                || n.value().is_some_and(|v| v == shown_text || v == spoken)
        }) {
            return node.rect();
        }
    }
    panic!("no visible-count line for {lang:?}");
}

fn voting_updated_rect(kit: &Kit) -> egui::Rect {
    kit.query_all_by_role(Role::Label)
        .find(|n| n.value().is_some_and(|v| says(&v, "Platform")))
        .map(|n| n.rect())
        .unwrap_or_else(|| panic!("no updated line"))
}

fn voting_wheel(kit: &mut Kit, at: egui::Pos2, delta_y: f32) {
    kit.hover_at(at);
    kit.event(egui::Event::MouseWheel {
        unit: egui::MouseWheelUnit::Point,
        delta: egui::vec2(0.0, delta_y),
        phase: egui::TouchPhase::Move,
        modifiers: Default::default(),
    });
    kit.run_steps(4);
}

#[test]
fn node_picker_rows_and_scroll_stay_inside_the_dialog_in_all_languages() {
    let sizes = [
        egui::vec2(800.0, 440.0),
        egui::vec2(1024.0, 768.0),
        egui::vec2(1280.0, 800.0),
    ];
    for lang in ["ru", "en", "de", "ar"] {
        let (_turn, mut kit) = opened("voting-vote-nodes", lang);
        wait_shown(&mut kit, "the node picker", |kit| {
            has_words(kit, "198.51.100.4:19999") && dialog_has_words(kit, "198.51.100.4:19999")
        });
        for size in sizes {
            kit.set_size(size);
            kit.run_steps(4);
            for _ in 0..16 {
                let dialog = crate::components::dialog_seen(&kit.ctx)
                    .unwrap_or_else(|| panic!("{lang} {size:?}: no dialog"));
                let view = dialog.scrolled.unwrap_or(dialog.rect);
                let title = voting_label_rect(&kit, "198.51.100.4:19999");
                let status = voting_labelled_near(&kit, title);
                if view.contains_rect(title) && view.contains_rect(status) {
                    break;
                }
                voting_wheel(&mut kit, view.center(), 120.0);
            }
            let dialog = crate::components::dialog_seen(&kit.ctx)
                .unwrap_or_else(|| panic!("{lang} {size:?}: no dialog"));
            let frame = dialog.rect.expand2(egui::vec2(28.0, 24.0)).expand(1.0);
            let title = voting_label_rect(&kit, "198.51.100.4:19999");
            let status = voting_labelled_near(&kit, title);
            assert!(
                !title.intersects(status) && gap(title, status) >= 0.5,
                "{lang} {size:?}: selected node title {title:?} and status {status:?}"
            );
            assert!(
                frame.contains_rect(title) && frame.contains_rect(status),
                "{lang} {size:?}: selected node out of dialog frame {frame:?}: {title:?} {status:?}"
            );
            for _ in 0..16 {
                let dialog = crate::components::dialog_seen(&kit.ctx)
                    .unwrap_or_else(|| panic!("{lang} {size:?}: no dialog"));
                let view = dialog.scrolled.unwrap_or(dialog.rect);
                let title9 = voting_label_rect(&kit, "198.51.100.9:19999");
                let status9 = voting_labelled_near(&kit, title9);
                if view.contains_rect(title9) && view.contains_rect(status9) {
                    break;
                }
                voting_wheel(&mut kit, view.center(), -120.0);
            }
            let dialog = crate::components::dialog_seen(&kit.ctx)
                .unwrap_or_else(|| panic!("{lang} {size:?}: no dialog"));
            let frame = dialog.rect.expand2(egui::vec2(28.0, 24.0)).expand(1.0);
            let title9 = voting_label_rect(&kit, "198.51.100.9:19999");
            let status9 = voting_labelled_near(&kit, title9);
            assert!(
                !title9.intersects(status9) && gap(title9, status9) >= 0.5,
                "{lang} {size:?}: unavailable node title {title9:?} and status {status9:?}"
            );
            assert!(
                frame.contains_rect(title9) && frame.contains_rect(status9),
                "{lang} {size:?}: unavailable node out of dialog frame {frame:?}: {title9:?} {status9:?}"
            );
            let bars = voting_scroll_bar_rects(&kit);
            assert!(!bars.is_empty(), "{lang} {size:?}: no scroll bar");
            let rtl = lang == "ar";
            for bar in &bars {
                assert!(
                    frame.contains_rect(*bar),
                    "{lang} {size:?}: scroll bar {bar:?} out of dialog frame {frame:?}"
                );
                let in_gutter = if rtl {
                    bar.right() <= dialog.rect.left() + 1.0
                        && bar.left() >= dialog.rect.left() - 10.5
                } else {
                    bar.left() >= dialog.rect.right() - 1.0
                        && bar.right() <= dialog.rect.right() + 10.5
                };
                assert!(
                    in_gutter,
                    "{lang} {size:?}: scroll bar {bar:?} is not in the gutter of {:?}",
                    dialog.rect
                );
            }
            let fade = dialog
                .fade
                .unwrap_or_else(|| panic!("{lang} {size:?}: no bottom fade"));
            assert!(
                frame.contains_rect(fade),
                "{lang} {size:?}: fade {fade:?} out of dialog frame {frame:?}"
            );
            let aligned = if rtl {
                (fade.left() - bars[0].right()).abs()
            } else {
                (fade.right() - bars[0].left()).abs()
            };
            assert!(
                aligned <= 1.0,
                "{lang} {size:?}: fade {fade:?} not aligned with bar {:?}",
                bars[0]
            );
        }
    }
}

#[test]
fn list_keeps_the_visible_count_inside_a_low_window_and_still_scrolls() {
    for (lang, code) in [
        ("ru", crate::i18n::Lang::Ru),
        ("en", crate::i18n::Lang::En),
        ("de", crate::i18n::Lang::De),
        ("ar", crate::i18n::Lang::Ar),
    ] {
        let (_turn, mut kit) = opened("voting-contests", lang);
        kit.set_size(egui::vec2(800.0, 440.0));
        wait_shown(&mut kit, "the contest list", |kit| {
            has_contest_row(kit, "bob")
        });
        let window = kit.ctx.content_rect();
        let shown = voting_shown_rect(&kit, code);
        let updated = voting_updated_rect(&kit);
        assert!(
            window.contains_rect(shown) && shown.bottom() <= window.bottom() - 4.0,
            "{lang}: visible count {shown:?} is cut by {window:?}"
        );
        assert!(
            window.contains_rect(updated) && updated.bottom() <= window.bottom() - 4.0,
            "{lang}: updated line {updated:?} is cut by {window:?}"
        );
        assert!(
            shown.bottom() <= updated.top(),
            "{lang}: visible count {shown:?} overlaps the updated line {updated:?}"
        );
        let before = contest_row(&kit, "satoshi").rect().top();
        let at = contest_row(&kit, "bob").rect().center();
        kit.hover_at(at);
        kit.event(egui::Event::MouseWheel {
            unit: egui::MouseWheelUnit::Point,
            delta: egui::vec2(0.0, -120.0),
            phase: egui::TouchPhase::Move,
            modifiers: Default::default(),
        });
        kit.run_steps(4);
        let after = contest_row(&kit, "satoshi").rect().top();
        assert!(
            after < before - 10.0,
            "{lang}: the list did not scroll: {before} -> {after}"
        );
        let shown = voting_shown_rect(&kit, code);
        let updated = voting_updated_rect(&kit);
        assert!(
            window.contains_rect(shown) && window.contains_rect(updated),
            "{lang}: footer left the window after scrolling: {shown:?} {updated:?}"
        );
    }
}

#[test]
fn search_without_matches_explains_how_to_restore_the_list() {
    let cases = [
        (
            "en",
            "No contests match your search. Clear the search or try another name.",
            "All · 6",
            "Where not everyone voted · 5",
            "Name",
            "Votes proved by Platform",
        ),
        (
            "ru",
            "Нет конкурсов по вашему запросу. Очистите поиск или попробуйте другое имя.",
            "Все · 6",
            "Где не все голосовали · 5",
            "Имя",
            "Голоса проверены",
        ),
    ];
    for (lang, message, all, not_all, name, footer) in cases {
        let (_turn, mut kit) = opened("voting-contests", lang);
        kit.set_size(egui::vec2(800.0, 440.0));
        wait_shown(&mut kit, "the contest list", |kit| {
            has_contest_row(kit, "bob")
        });
        retype(&mut kit, name, "bob");
        wait_for(&mut kit, "one contest found", |kit| {
            has_contest_row(kit, "bob") && !has_contest_row(kit, "alice")
        });
        retype(&mut kit, name, "bobzz");
        wait_shown(&mut kit, "no matches on all contests", |kit| {
            voting_has_label(kit, message)
        });
        assert!(has_words(&kit, all), "{lang}: the filter count stayed");
        assert!(
            has_words(&kit, not_all),
            "{lang}: the other filter count stayed"
        );
        let message_rect = words(&kit, message).rect();
        let window = kit.ctx.content_rect();
        assert!(
            window.contains_rect(message_rect),
            "{lang}: no-match message {message_rect:?} is out of {window:?}"
        );
        let search = kit.get_by_role_and_label(Role::TextInput, name).rect();
        assert!(
            message_rect.top() >= search.bottom(),
            "{lang}: no-match message {message_rect:?} overlaps the search field {search:?}"
        );
        if let Some(footer) = kit
            .query_all_by_role(Role::Label)
            .find(|n| n.value().is_some_and(|v| says(&v, footer)))
        {
            assert!(
                message_rect.bottom() <= footer.rect().top(),
                "{lang}: no-match message {message_rect:?} overlaps the footer {:?}",
                footer.rect()
            );
        }
        kit.get_by_role_and_label(Role::Button, not_all).click();
        kit.run_steps(3);
        wait_shown(&mut kit, "no matches on incomplete votes", |kit| {
            voting_has_label(kit, message)
        });
        assert!(has_words(&kit, not_all));
        retype(&mut kit, name, "");
        wait_for(&mut kit, "the list returns", |kit| {
            has_contest_row(kit, "bob") && !voting_has_label(kit, message)
        });
        retype(&mut kit, name, "bob");
        wait_for(&mut kit, "the changed query finds bob", |kit| {
            has_contest_row(kit, "bob") && !voting_has_label(kit, message)
        });
        retype(&mut kit, name, "bobzz");
        wait_shown(&mut kit, "no matches again", |kit| {
            voting_has_label(kit, message)
        });
        kit.get_by_role_and_label(Role::Button, all).click();
        kit.run_steps(3);
        wait_shown(&mut kit, "no matches on the other filter", |kit| {
            voting_has_label(kit, message)
        });
    }
    let (_turn, mut kit) = opened("voting-all-voted", "en");
    kit.set_size(egui::vec2(800.0, 440.0));
    wait_shown(&mut kit, "all voted", |kit| {
        has_words(kit, "All your nodes have voted")
    });
    retype(&mut kit, "Name", "zzzz");
    wait_shown(&mut kit, "no matches after all voted", |kit| {
        voting_has_label(
            kit,
            "No contests match your search. Clear the search or try another name.",
        )
    });
    retype(&mut kit, "Name", "");
    wait_for(&mut kit, "all voted returns", |kit| {
        has_words(kit, "All your nodes have voted") && has_words(kit, "Show all contests")
    });
}

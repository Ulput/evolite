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
    kit.query_all_by_role(Role::Button)
        .any(|n| {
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
    wait_shown(&mut kit, "the vote window", |kit| has_words(kit, "Name bob"));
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
    let names = [
        "bob",
        "dash",
        "nakamoto-dev",
        "alice",
        "carol",
        "satoshi",
    ];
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
    wait_shown(&mut kit, "the voting list", |kit| link_to(kit, "Masternodes"));
    assert!(has_words(&kit, "Voting for names"));
    assert!(!has_words(&kit, "Create masternode"));
    kit.get_by_role_and_label(Role::Link, "Back: Masternodes")
        .click();
    kit.run_steps(3);
    assert!(has_words(&kit, "Create masternode"));
}

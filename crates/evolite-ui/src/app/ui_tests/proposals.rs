use super::*;

#[test]
fn proposals_appear_when_the_running_network_moves_from_14_to_15() {
    let (_turn, mut kit) = demo_app_with_args("overview", "en", &["--network", "testnet"]);
    kit.set_size(egui::vec2(1024., 900.));
    wait_for(&mut kit, "demo wallet", |k| {
        k.state()
            .snapshot
            .as_ref()
            .is_some_and(|s| s.wallet.is_some())
    });
    for protocol in [None, Some(14), Some(15)] {
        draw_edited(&mut kit, 3, |app| {
            app.snapshot.as_mut().unwrap().platform_protocol = protocol
        });
        assert_eq!(kit.query_by_label("Polls").is_some(), protocol == Some(15));
    }
    kit.get_by_label("Polls").click();
    wait_for(&mut kit, "open poll", |k| {
        has_words(k, "Raise the evonode count")
    });
    kit.get_by_label("closed").click();
    wait_for(&mut kit, "closed poll", |k| has_words(k, "Turnout too low"));
}

#[test]
fn proposals_creation_needs_the_fund_acknowledgement_even_with_a_password() {
    let (_turn, mut kit) = demo_app_with_args("polls", "en", &["--network", "testnet"]);
    kit.set_size(egui::vec2(1050., 1200.));
    wait_for(&mut kit, "question list", |k| {
        has_words(k, "Raise the evonode count")
    });
    press(&mut kit, "Ask a question");
    kit.run_steps(3);
    draw_edited(&mut kit, 2, |app| app.proposals.fill_question());
    press(&mut kit, "Check");
    kit.run_steps(3);
    type_password(&mut kit, "demo");
    assert!(button(&kit, "Sign and send").accesskit_node().is_disabled());
    kit.get_by_role_and_label(
        Role::CheckBox,
        "I understand that the 0.5 DASH will not be refunded.",
    )
    .click();
    kit.run_steps(3);
    assert!(!button(&kit, "Sign and send").accesskit_node().is_disabled());
    press(&mut kit, "Sign and send");
    wait_for(&mut kit, "published question", |k| has_words(k, "Accepted"));
    press(&mut kit, "Done");
    wait_for(&mut kit, "new question", |k| {
        has_words(k, "Extend voting hours?")
    });
}

#[test]
fn proposals_last_vote_expires_in_flight_and_results_survive_reentry() {
    let (_turn, mut kit) = demo_app_with_args("polls", "en", &["--network", "testnet"]);
    kit.set_size(egui::vec2(1100., 1420.));
    wait_for(&mut kit, "question list", |k| {
        has_words(k, "Raise the evonode count")
    });
    press(&mut kit, "Open");
    wait_for(&mut kit, "node answers", |k| {
        k.state().proposals.received_poll_rows()
    });
    draw_edited(&mut kit, 2, |app| {
        app.snapshot
            .as_mut()
            .unwrap()
            .wallet
            .as_mut()
            .unwrap()
            .masternodes
            .truncate(1);
        app.proposals.last_vote_fixture();
    });
    press(&mut kit, "No");
    kit.run_steps(3);
    press(&mut kit, "Select all available");
    kit.run_steps(3);
    assert!(
        button(&kit, "Check your choice")
            .accesskit_node()
            .is_disabled()
    );
    press(&mut kit, "Yes");
    kit.run_steps(3);
    press(&mut kit, "Select all available");
    kit.run_steps(3);
    press(&mut kit, "Check your choice");
    kit.run_steps(3);
    type_password(&mut kit, "demo");
    assert!(button(&kit, "Sign and send").accesskit_node().is_disabled());
    kit.get_by_role_and_label(Role::CheckBox, "Use the last vote")
        .click();
    kit.run_steps(3);
    assert!(!button(&kit, "Sign and send").accesskit_node().is_disabled());
    draw_edited(&mut kit, 1, |app| app.proposals.close_during_send());
    wait_for(&mut kit, "closed poll check", |k| {
        has_words(k, "Checking status…") && buttons(k, "Check status") == 1
    });
    assert_eq!(buttons(&kit, "Yes"), 0);
    assert_eq!(buttons(&kit, "Sign and send"), 0);
    draw_edited(&mut kit, 1, |app| app.proposals.late_receipts());
    kit.run_steps(2);
    assert!(has_words(&kit, "Vote counted"));
    assert!(has_words(&kit, "Rejected"));
    assert!(has_words(&kit, "second node"));
    press(&mut kit, "Back");
    wait_for(&mut kit, "closed list", |k| buttons(k, "Result") > 0);
    press(&mut kit, "open");
    wait_for(&mut kit, "list again", |k| buttons(k, "Open") == 1);
    press(&mut kit, "Open");
    wait_for(&mut kit, "both node results", |k| {
        has_words(k, "Vote counted") && has_words(k, "second node") && has_words(k, "Rejected")
    });
    press(&mut kit, "Back");
    kit.run_steps(3);
    press(&mut kit, "closed");
    wait_for(&mut kit, "finished polls", |k| buttons(k, "Result") > 0);
    kit.query_all_by_role_and_label(Role::Button, "Result")
        .next()
        .unwrap()
        .click();
    wait_for(&mut kit, "finished poll queried", |k| {
        k.state().proposals.received_poll_rows() && buttons(k, "Check status") == 1
    });
    assert_eq!(buttons(&kit, "Yes"), 0);
    press(&mut kit, "Check status");
    wait_for(&mut kit, "status after close", |k| {
        k.state().proposals.received_poll_rows() && buttons(k, "Check status") == 1
    });
    assert_eq!(buttons(&kit, "Check your choice"), 0);
}

#[test]
fn proposals_recovery_reviews_the_saved_terms_and_requires_new_consent() {
    let (_turn, mut kit) = demo_app_with_args("polls", "en", &["--network", "testnet"]);
    kit.set_size(egui::vec2(1050., 1200.));
    wait_for(&mut kit, "question list", |k| {
        has_words(k, "Raise the evonode count")
    });
    draw_edited(&mut kit, 2, |app| {
        let owner = app
            .snapshot
            .as_ref()
            .unwrap()
            .wallet
            .as_ref()
            .unwrap()
            .identity
            .as_ref()
            .unwrap()
            .id
            .clone();
        app.proposals.saved_proposal_fixture(owner);
    });
    assert_eq!(buttons(&kit, "Ask a question"), 0);
    press(&mut kit, "Send again");
    kit.run_steps(3);
    assert!(has_words(&kit, "Original terms"));
    assert_eq!(buttons(&kit, "Sign and send"), 0);
    type_password(&mut kit, "demo");
    assert!(button(&kit, "Send again").accesskit_node().is_disabled());
    kit.get_by_role_and_label(
        Role::CheckBox,
        "I understand that the 0.5 DASH will not be refunded.",
    )
    .click();
    kit.run_steps(3);
    assert!(!button(&kit, "Send again").accesskit_node().is_disabled());
    press(&mut kit, "Back");
    wait_for(&mut kit, "review closed", |k| buttons(k, "open") == 1);
    assert_eq!(buttons(&kit, "Check"), 0);
}

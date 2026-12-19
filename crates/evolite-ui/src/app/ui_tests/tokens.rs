//! Part 4: the tokens screen on the demo core — the menu item, the rows in each state,
//! the refusals before the password, mainnet's explanation.

use super::*;

/// The rect of the menu item named `name` (the label in the menu, the leftmost of that name).
fn menu_item(kit: &Kit, name: &str) -> egui::Rect {
    kit.query_all_by(|n| n.label().as_deref() == Some(name))
        .map(|n| n.rect())
        .min_by(|a, b| a.left().total_cmp(&b.left()))
        .unwrap_or_else(|| panic!("the menu item «{name}»"))
}

/// AC-D1: «Tokens» is in the menu, last, after «Collection».
#[test]
fn tokens_is_the_last_menu_item_after_collection() {
    let (_turn, kit) = demo_app("overview", "en");
    let collection = menu_item(&kit, "Collection");
    let tokens = menu_item(&kit, "Tokens");
    assert!(tokens.top() > collection.top(), "after «Collection»");
    for other in ["Overview", "Send", "Apps"] {
        assert!(
            menu_item(&kit, other).top() < tokens.top(),
            "«{other}» before it"
        );
    }
}

/// AC-D4, AC-T5: the rows of the demo identity, each in its state.
#[test]
fn rows_say_their_state_and_unknown_is_not_zero() {
    let (_turn, mut kit) = demo_app("tokens", "en");
    kit.run_steps(3);
    for name in [
        "Evo Coffee",
        "Workshop Hours",
        "Testnet Gold",
        "Garden Points",
    ] {
        assert!(has_text(&kit, name), "the row «{name}»");
    }
    assert!(has_words(&kit, "found automatically"));
    assert!(has_words(&kit, "paused") && has_words(&kit, "frozen"));
    assert!(has_text(
        &kit,
        "The issuer paused the token — transfers are not available now."
    ));
    assert!(has_text(
        &kit,
        "This token cannot be transferred: its issuer decided so."
    ));
    assert!(has_words(&kit, "something to claim"));
    assert!(
        has_text(&kit, "—"),
        "a balance not read yet is a dash, never 0"
    );
    assert!(has_text(&kit, "125.50"), "Evo Coffee with its two decimals");
    assert!(has_text(&kit, "Keep in mind"));
    // Five rows cannot be sent (paused, frozen, not transferable, not read, zero), two can.
    let sends: Vec<bool> = kit
        .query_all_by_role_and_label(Role::Button, "Send")
        .filter(|n| n.rect().left() > 400.0)
        .map(|n| n.accesskit_node().is_disabled())
        .collect();
    assert_eq!(sends.len(), 7, "a «Send» in every row");
    assert_eq!(sends.iter().filter(|off| !**off).count(), 2, "{sends:?}");
}

/// AC-T3: the send form refuses a Dash address and more than the balance before the password.
#[test]
fn the_send_form_refuses_before_the_password() {
    let (_turn, mut kit) = demo_app("tokens-send", "en");
    kit.run_steps(3);
    assert!(has_text(&kit, "Send a token"));
    if let Some(send) = &mut kit.state_mut().tokens.sending {
        send.to = "yNk2Hc8pWq4mR7vT3sLb9XeJ6uZa5Df1Gh".into();
        send.amount = "5".into();
    }
    kit.run_steps(3);
    assert!(has_text(
        &kit,
        "A token goes to an identity — a Dash address will not do here."
    ));
    assert!(button(&kit, "Check").accesskit_node().is_disabled());
    if let Some(send) = &mut kit.state_mut().tokens.sending {
        send.to = "@alice".into();
        send.amount = "1000".into();
    }
    kit.run_steps(3);
    assert!(has_words(&kit, "More than you have"));
    assert!(button(&kit, "Check").accesskit_node().is_disabled());
    if let Some(send) = &mut kit.state_mut().tokens.sending {
        send.amount = "5".into();
    }
    kit.run_steps(3);
    assert!(!button(&kit, "Check").accesskit_node().is_disabled());
    button(&kit, "Check").click();
    // The name is asked of the network first (R-3), then the review.
    wait_for(&mut kit, "the review", |kit| {
        has_text(kit, "Check the transfer")
    });
    assert!(
        has_words(&kit, "Send to: @alice · "),
        "the name with its short id"
    );
    // The row reads «Amount: 5.00 · Evo Coffee» (kv_row, the words without the isolate marks).
    assert!(
        has_words(&kit, "Amount: 5.00 · Evo Coffee"),
        "the amount with the name outside the row"
    );
}

/// AC-D1, AC-T6,: the tokens screen on mainnet is what the network matrix says: the list
/// and the search where tokens are on (the customer let them into the first mainnet release);
/// only the explanation, with no search and no adding, where they are off.
#[test]
fn on_mainnet_the_tokens_screen_follows_the_matrix() {
    let (_turn, mut kit) = demo_app("tokens-mainnet", "en");
    kit.run_steps(3);
    if evolite_api::features::on(
        evolite_api::features::Feature::Tokens,
        evolite_api::Network::Mainnet,
    ) {
        assert!(!has_text(&kit, "Tokens work only on testnet for now"));
        assert!(has_text(&kit, "Evo Coffee"), "the rows");
        assert!(
            kit.query_all_by_role_and_label(Role::Button, "Find my tokens")
                .next()
                .is_some()
        );
        return;
    }
    assert!(has_text(&kit, "Tokens work only on testnet for now"));
    assert!(
        kit.query_all_by_role_and_label(Role::Button, "Find my tokens")
            .next()
            .is_none()
    );
    assert!(
        kit.query_all_by_role_and_label(Role::Button, "Add a token")
            .next()
            .is_none()
    );
    assert!(!has_text(&kit, "Evo Coffee"), "no rows");
}

/// «Search interrupted: no connection» at «175 of 175» while the network did answer —
/// a pass that stopped on an answer it could not read, or of a newer protocol, says that, and
/// what to do; never «no connection». Mutant: `stopped_title` always «no connection» → red.
#[test]
fn a_search_stopped_by_an_answer_not_read_does_not_say_no_connection() {
    for (preset, title, why) in [
        (
            "tokens-not-read",
            "Search stopped: the network's answer could not be read",
            "The network answered, but evolite could not read the answer. Retry later; if it keeps happening, update evolite.",
        ),
        (
            "tokens-newer",
            "Search stopped: evolite is out of date",
            "evolite is out of date: Dash Platform runs version 16, this evolite knows up to 15. Update evolite.",
        ),
    ] {
        let (_turn, mut kit) = demo_app(preset, "en");
        kit.run_steps(3);
        assert!(has_text(&kit, title), "{preset}: «{title}»");
        assert!(has_words(&kit, why), "{preset}: «{why}»");
        assert!(
            !has_text(&kit, "Search stopped: no connection to the network"),
            "{preset}: not «no connection»"
        );
        assert!(!button(&kit, "Retry now").accesskit_node().is_disabled());
    }
}

/// AC-D2, AC-D3: the first search, its pause and no network, with «Find my tokens» off while
/// it runs and «Add a token» always on.
#[test]
fn the_search_states_as_drawn() {
    for (preset, says) in [
        (
            "tokens-first-search",
            "Looking for your tokens on the network…",
        ),
        ("tokens-pause", "Looking for your tokens on the network…"),
        (
            "tokens-no-network",
            "Search stopped: no connection to the network",
        ),
        ("tokens-empty", "No tokens found for @satoshi"),
    ] {
        let (_turn, mut kit) = demo_app(preset, "en");
        kit.run_steps(3);
        assert!(has_text(&kit, says), "{preset}: «{says}»");
        assert!(
            kit.query_all_by_role_and_label(Role::Button, "Add a token")
                .all(|b| !b.accesskit_node().is_disabled()),
            "{preset}: adding does not wait for the search"
        );
        let find_off = button(&kit, "Find my tokens")
            .accesskit_node()
            .is_disabled();
        assert_eq!(
            find_off,
            matches!(preset, "tokens-first-search" | "tokens-pause"),
            "{preset}"
        );
    }
    {
        let (_turn, mut kit) = demo_app("tokens-pause", "en");
        kit.run_steps(3);
        assert!(has_words(&kit, "the node asked us to slow down"));
    }
    let (_turn, mut kit) = demo_app("tokens-refresh-failed", "en");
    kit.run_steps(3);
    assert!(has_words(&kit, "Could not find tokens"));
    assert!(has_text(&kit, "Evo Coffee"), "the list stays");
}

/// Design review 1: the review asks the wallet's password whenever every other spend
/// does, and «Sign and send» waits for it.
#[test]
fn the_review_asks_the_password_as_every_spend() {
    let (_turn, mut kit) = demo_app("tokens-review", "en");
    wait_for(&mut kit, "the review", |kit| {
        has_text(kit, "Check the transfer")
    });
    kit.run_steps(2);
    assert!(
        kit.query_all_by_role(Role::PasswordInput).next().is_some(),
        "the password field"
    );
    assert!(button(&kit, "Sign and send").accesskit_node().is_disabled());
}

/// R-3: a name the network does not know is said under «To», before the password.
#[test]
fn an_unknown_name_is_refused_under_to() {
    let (_turn, mut kit) = demo_app("tokens-send-unknown", "en");
    wait_for(&mut kit, "the refusal", |kit| {
        has_text(kit, "The recipient is not found on the network.")
    });
    assert!(!has_text(&kit, "Check the transfer"), "no review");
}

/// R-3а: a disabled «Send» says why in its row.
#[test]
fn every_disabled_send_says_why() {
    let (_turn, mut kit) = demo_app("tokens", "en");
    kit.run_steps(3);
    assert!(has_text(
        &kit,
        "The balance is 0 — there is nothing to send."
    ));
    assert!(has_text(
        &kit,
        "The balance is not checked yet — you can send after the check."
    ));
}

/// Architect, part 4: «Hide» is not a trap. A hidden found token, found again in «Add a token»,
/// offers «Return to the list», and after the click its row is back.
#[test]
fn a_hidden_token_can_be_returned_from_add() {
    let (_turn, mut kit) = demo_app("tokens", "en");
    kit.run_steps(3);
    let rows_named = |kit: &Kit| {
        kit.query_all_by(|n| n.value().as_deref() == Some("Evo Coffee"))
            .count()
    };
    assert!(rows_named(&kit) > 0, "Evo Coffee in the list");
    kit.query_all_by_role_and_label(Role::Button, "Hide")
        .next()
        .expect("Evo Coffee's «Hide»")
        .click();
    wait_for(&mut kit, "the row hidden", |kit| rows_named(kit) == 0);
    let (add, command) = crate::screens::tokens::AddState::asking("coffee").expect("a query");
    kit.state_mut().tokens.adding = Some(add);
    kit.state_mut().core.send(command);
    wait_for(&mut kit, "«Return to the list»", |kit| {
        kit.query_all_by_role_and_label(Role::Button, "Return to the list")
            .next()
            .is_some()
    });
    button(&kit, "Return to the list").click();
    kit.run_steps(2);
    button(&kit, "Cancel").click();
    wait_for(&mut kit, "the row back", |kit| rows_named(kit) > 0);
}

/// «Hide amounts» hides what a person holds of a token, as it hides DASH: the row's
/// balance, «available» in the form and «Left after» in the review. What they send stays.
#[test]
fn hidden_amounts_hide_token_balances() {
    {
        let (_turn, mut kit) = demo_app("tokens", "en");
        kit.run_steps(3);
        assert!(has_text(&kit, "125.50"), "Evo Coffee's balance at first");
        kit.state_mut().settings.flip_hide_amounts();
        kit.run_steps(3);
        assert!(!has_words(&kit, "125.50"), "the balance hidden in the row");
        assert!(has_text(&kit, "••••"), "«••••» in its place");
    }

    let (_turn, mut kit) = demo_app("tokens-review", "en");
    kit.state_mut().settings.flip_hide_amounts();
    wait_for(&mut kit, "the review", |kit| {
        has_text(kit, "Check the transfer")
    });
    kit.run_steps(2);
    for held in ["125.50", "120.50"] {
        assert!(!has_words(&kit, held), "{held} hidden in the review");
    }
    assert!(
        has_words(&kit, "Left after: •••• · Evo Coffee"),
        "«Left after» masked, the name kept"
    );
    assert!(
        has_words(&kit, "Amount: 5.00 · Evo Coffee"),
        "the amount sent stays"
    );
}

/// (R-1, AC-A6): «Backup» says that the token list stays on this computer, and what a
/// restore brings back of it.
#[test]
fn backup_says_the_token_list_is_kept_here() {
    const TOKENS: &str = "The token list is kept on this computer. After a restore from the phrase, the search finds the tokens with a balance again, hidden ones included: hide them again if needed. Tokens added by hand with a zero balance do not come back — add them again by id.";
    {
        let (_turn, kit) = demo_app("backup", "en");
        assert!(has_text(&kit, TOKENS));
    }
    let (_turn, kit) = demo_app("backup", "ru");
    assert!(has_text(
        &kit,
        "Список токенов хранится только на этом компьютере. После восстановления по фразе поиск снова найдёт токены с балансом — и скрытые тоже, их придётся скрыть заново. Добавленные вручную токены с нулевым балансом не вернутся — добавьте их снова по id."
    ));
}

/// A token added by hand has «Remove» where a found one has «Hide», and after the
/// click its row leaves the list. A found one keeps «Hide».
#[test]
fn a_token_added_by_hand_can_be_removed() {
    let (_turn, mut kit) = demo_app("tokens", "en");
    kit.run_steps(3);
    let count =
        |kit: &Kit, label: &str| kit.query_all_by_role_and_label(Role::Button, label).count();
    let rows_named = |kit: &Kit| {
        kit.query_all_by(|n| n.value().as_deref() == Some("Workshop Hours"))
            .count()
    };
    let (removes, hides) = (count(&kit, "Remove"), count(&kit, "Hide"));
    assert!(
        removes >= 3,
        "a «Remove» on each row added by hand: {removes}"
    );
    assert!(hides >= 1, "found rows keep «Hide»");
    assert!(
        rows_named(&kit) > 0,
        "Workshop Hours, added by hand, in the list"
    );
    kit.query_all_by_role_and_label(Role::Button, "Remove")
        .min_by(|a, b| a.rect().top().total_cmp(&b.rect().top()))
        .expect("the first «Remove»")
        .click();
    wait_for(&mut kit, "the row removed", |kit| rows_named(kit) == 0);
    assert_eq!(count(&kit, "Remove"), removes - 1);
    assert_eq!(count(&kit, "Hide"), hides);
}

/// Before the network's count is known, the first search says what it counts.
#[test]
fn the_first_search_says_what_it_counts() {
    let (_turn, mut kit) = demo_app("tokens-first-count", "en");
    kit.run_steps(3);
    assert!(has_text(&kit, "Looking for your tokens on the network…"));
    assert!(has_text(&kit, "1,840 network contracts read"));
}

/// F and the design review of each stage says what it does. The balances say which
/// identity; a repeated search keeps the list and is not called the first; a first search stopped
/// before the network's count is known makes up no total.
#[test]
fn every_stage_of_the_search_says_what_it_does() {
    {
        let (_turn, mut kit) = demo_app("tokens-balances", "en");
        kit.run_steps(3);
        assert!(has_text(&kit, "Checking balances: identity 3 of 8"));
    }
    {
        let (_turn, mut kit) = demo_app("tokens-again", "en");
        kit.run_steps(3);
        assert!(has_text(&kit, "Looking for your tokens on the network…"));
        assert!(!has_words(&kit, "The first search"), "not the first");
        assert!(has_text(&kit, "Evo Coffee"), "the list stays");
    }
    let (_turn, mut kit) = demo_app("tokens-no-network-first", "en");
    kit.run_steps(3);
    assert!(has_text(&kit, "1,840 network contracts read"));
    assert!(!has_words(&kit, "1,840 of 1,840"), "no total made up");
}

/// Sent, the balance after it in the snapshot: «Left after» stays as signed, not
/// reckoned as another transfer still to come (the pattern of and).
#[test]
fn a_transfer_sent_keeps_left_after_as_signed() {
    let (_turn, mut kit) = demo_app("tokens-review", "en");
    wait_for(&mut kit, "the review", |kit| {
        has_text(kit, "Check the transfer")
    });
    kit.run_steps(2);
    assert!(has_words(&kit, "120.50"), "5 of 125.50: 120.50 left");
    kit.query_all_by_role(Role::PasswordInput)
        .next()
        .expect("the password field")
        .click();
    kit.run_steps(2);
    kit.query_all_by_role(Role::PasswordInput)
        .next()
        .expect("the password field")
        .type_text("demo password");
    kit.run_steps(2);
    button(&kit, "Sign and send").click();
    // One frame: sent; the demo's refusal comes later and nobody waits for it then.
    kit.run_steps(1);
    let ask = kit
        .state()
        .tokens
        .sending
        .as_ref()
        .and_then(|s| s.flow.waiting_ask());
    kit.state_mut().tokens.on_sent(ask, &Ok(()));
    show_wallet_edited(
        &mut kit,
        3,
        "the balance after the send",
        |w| {
            if let Some(row) = w.tokens.rows.iter_mut().find(|r| r.balance == Some(12_550)) {
                row.balance = Some(12_050);
            }
        },
        |_| true,
    );
    assert!(has_words(&kit, "The token is sent."));
    assert!(has_words(&kit, "120.50"), "as signed");
    assert!(!has_words(&kit, "115.50"), "not reckoned again");
}

/// A transfer whose outcome is not known says so — not «Not sent» — and offers only
/// «Close»: no «Sign and send» to pay it twice.
#[test]
fn a_transfer_not_known_offers_no_repeat() {
    let (_turn, mut kit) = demo_app("tokens-review", "en");
    wait_for(&mut kit, "the review", |kit| {
        has_text(kit, "Check the transfer")
    });
    let send = kit
        .state_mut()
        .tokens
        .sending
        .as_mut()
        .expect("the send window");
    send.flow
        .set_stage(crate::components::spend_flow::Stage::Waiting { ask: 0, signed: () });
    send.on_sent(Some(0), &Err(evolite_api::CoreError::Unclear));
    kit.run_steps(3);
    assert!(has_words(
        &kit,
        "Could not find out whether the operation went through"
    ));
    assert!(!has_words(&kit, "Not sent"), "not said as a failure");
    assert!(
        kit.query_by_label("Sign and send").is_none(),
        "no repeat offered"
    );
    // The footer's «Close» (the window's own ✕ has the same name).
    kit.query_all_by_label("Close")
        .rfind(|n| n.accesskit_node().role() == Role::Button)
        .expect("«Close» in the footer")
        .click();
    kit.run_steps(2);
    wait_for(&mut kit, "the window closed", |kit| {
        kit.state().tokens.sending.is_none()
    });
}

/// S1 (review Could): a transfer refused because some write of the token went
/// through, not proved which, says that in its own words and offers only «Close»: no «Sign and
/// send» to pay twice. Mutant: `UnclearWhich` left to the failure arm («Not sent», «Sign»).
#[test]
fn a_transfer_after_some_write_went_through_offers_no_repeat() {
    let (_turn, mut kit) = demo_app("tokens-review", "en");
    wait_for(&mut kit, "the review", |kit| {
        has_text(kit, "Check the transfer")
    });
    let send = kit
        .state_mut()
        .tokens
        .sending
        .as_mut()
        .expect("the send window");
    send.flow
        .set_stage(crate::components::spend_flow::Stage::Waiting { ask: 0, signed: () });
    send.on_sent(Some(0), &Err(evolite_api::CoreError::UnclearWhich));
    kit.run_steps(3);
    assert!(has_words(
        &kit,
        "An operation with this token went through, but it is not clear which"
    ));
    assert!(!has_words(&kit, "Not sent"), "not said as a failure");
    assert!(
        kit.query_by_label("Sign and send").is_none(),
        "no repeat offered"
    );
    kit.query_all_by_label("Close")
        .rfind(|n| n.accesskit_node().role() == Role::Button)
        .expect("«Close» in the footer")
        .click();
    kit.run_steps(2);
    wait_for(&mut kit, "the window closed", |kit| {
        kit.state().tokens.sending.is_none()
    });
}

/// While the first search runs, the tokens known already stay in the list under it.
#[test]
fn known_tokens_stay_in_sight_while_the_first_search_runs() {
    let (_turn, mut kit) = demo_app("tokens", "en");
    kit.run_steps(3);
    // A first search running over a wallet with tokens kept from before.
    let running = |w: &mut evolite_api::Wallet| {
        w.tokens.search.state = evolite_api::tokens::SearchState::Running;
        w.tokens.search.done = None;
    };
    show_wallet_edited(&mut kit, 2, "the first search", running, |kit| {
        has_text(kit, "Looking for your tokens on the network…")
    });
    assert!(
        kit.query_all_by(|n| n.value().as_deref() == Some("Evo Coffee"))
            .next()
            .is_some(),
        "Evo Coffee in sight"
    );
}

/// A token found in «Add a token» that is in the list already opens from there.
#[test]
fn a_token_already_in_the_list_opens_from_add() {
    let (_turn, mut kit) = demo_app("tokens", "en");
    kit.run_steps(3);
    let (add, command) = crate::screens::tokens::AddState::asking("coffee").expect("a query");
    kit.state_mut().tokens.adding = Some(add);
    kit.state_mut().core.send(command);
    wait_for(&mut kit, "«Open»", |kit| {
        kit.query_all_by_role_and_label(Role::Button, "Open")
            .next()
            .is_some()
    });
    assert!(has_text(&kit, "Already in the list"));
    button(&kit, "Open").click();
    wait_for(&mut kit, "the token's page", |kit| {
        kit.state().screen == crate::screens::Screen::TokenPage
    });
    assert!(kit.state().tokens.adding.is_none(), "the dialog closed");
}

fn coffee_rows(kit: &Kit) -> usize {
    kit.query_all_by(|n| n.value().as_deref() == Some("Evo Coffee"))
        .count()
}

fn hide_coffee(kit: &mut Kit) {
    assert!(coffee_rows(kit) > 0, "Evo Coffee in the list");
    kit.query_all_by_role_and_label(Role::Button, "Hide")
        .next()
        .expect("Evo Coffee's «Hide»")
        .click();
    wait_for(kit, "the row hidden", |kit| coffee_rows(kit) == 0);
}

/// AC-A1: «Hide» says so, with «Undo»; «Undo» brings the row back and the notice goes.
#[test]
fn a_hidden_token_is_said_and_undone() {
    let (_turn, mut kit) = demo_app("tokens", "en");
    kit.run_steps(3);
    hide_coffee(&mut kit);
    assert!(has_text(&kit, "The token is hidden"));
    assert!(has_words(&kit, "under “Hidden tokens”"));
    button(&kit, "Undo").click();
    wait_for(&mut kit, "the row back", |kit| coffee_rows(kit) > 0);
    assert!(!has_text(&kit, "The token is hidden"), "the notice gone");
}

/// AC-A2, AC-A6: «Hidden tokens (1)» under the list, a button that says whether it is
/// open; open, «Return to the list» brings the token back and the card goes.
#[test]
fn hidden_tokens_open_and_return_one() {
    let (_turn, mut kit) = demo_app("tokens", "en");
    // Tall enough for the card under the list to be clicked where it is drawn.
    kit.set_size(egui::vec2(1280.0, 1400.0));
    kit.run_steps(3);
    hide_coffee(&mut kit);
    let card = |kit: &Kit| {
        kit.query_all_by_role_and_label(Role::Button, "Hidden tokens (1)")
            .next()
            .is_some()
    };
    assert!(card(&kit), "«Hidden tokens (1)»");
    assert!(
        kit.query_all_by_role_and_label(Role::Button, "Return to the list")
            .next()
            .is_none(),
        "closed by default"
    );
    button(&kit, "Hidden tokens (1)").click();
    kit.run_steps(2);
    assert_eq!(
        button(&kit, "Hidden tokens (1)")
            .accesskit_node()
            .data()
            .is_expanded(),
        Some(true)
    );
    assert!(has_words(&kit, "Their balance stays where it is"));
    button(&kit, "Return to the list").click();
    // The open card names it too: its going is the sign, then the row is in the list.
    wait_for(&mut kit, "no hidden ones: no card", |kit| !card(kit));
    assert!(coffee_rows(&kit) > 0, "the row back");
}

/// AC-A3: every token hidden — «All tokens are hidden», the route to «Hidden tokens (N)»,
/// and no ordinary empty-state advice to search again or add by id.
#[test]
fn all_hidden_shows_the_empty_list_and_the_hidden_ones() {
    let (_turn, mut kit) = demo_app("tokens-all-hidden", "en");
    kit.run_steps(3);
    assert_eq!(coffee_rows(&kit), 0);
    assert!(
        has_text(&kit, "All tokens are hidden"),
        "the all-hidden state"
    );
    assert!(
        has_words(
            &kit,
            "Open “Hidden tokens” below and return the ones you need. Hidden tokens are not shown in the list and the search does not bring them back. Their balance stays where it is."
        ),
        "the route to Hidden tokens and what hiding means"
    );
    assert!(!has_words(&kit, "No tokens found"), "not the empty state");
    assert!(!has_words(&kit, "add it by id"), "no add-by-id advice");
    assert!(
        has_words(&kit, "contracts on the network"),
        "the checked note"
    );
    assert_eq!(
        buttons(&kit, "Add a token"),
        1,
        "only the header's «Add a token»"
    );
    assert_eq!(
        buttons(&kit, "Find my tokens"),
        1,
        "the header's search stays"
    );
    let hidden = button(&kit, "Hidden tokens (7)");
    assert_eq!(
        hidden.accesskit_node().data().is_expanded(),
        Some(false),
        "«Hidden tokens (7)» starts collapsed under the card"
    );
}

/// The expanded hidden list keeps long issuer ids clear of «Return to the list» at both
/// window widths, in both themes and languages; short issuer names stay clear too.
#[test]
fn hidden_issuer_ids_stay_clear_of_return_buttons() {
    let issuer = "5TKGz2Jm9wDqYp4rHcV8sNbE1xUa7LfQ3kRt6WhXoP2d";
    for lang in ["ru", "en"] {
        for theme in ["dark", "light"] {
            for size in [egui::vec2(1024.0, 768.0), egui::vec2(1280.0, 800.0)] {
                let (_turn, mut kit) = demo_app_with_args(
                    "tokens-all-hidden",
                    lang,
                    &["--network", "testnet", "--theme", theme],
                );
                kit.set_size(size);
                kit.run_steps(3);
                let hidden = crate::i18n::t("Hidden tokens ({})").replace("{}", "7");
                kit.query_all_by_role_and_label(Role::Button, &hidden)
                    .next()
                    .unwrap_or_else(|| panic!("{lang} {theme} {size:?}: «{hidden}»"))
                    .scroll_to_me();
                kit.run_steps(2);
                button(&kit, &hidden).click();
                kit.run_steps(3);

                let return_label = crate::i18n::t("Return to the list").into_owned();
                let returns: Vec<(egui::Rect, bool)> = kit
                    .query_all_by_role_and_label(Role::Button, &return_label)
                    .map(|n| (n.rect(), !n.accesskit_node().is_disabled()))
                    .collect();
                assert_eq!(
                    returns.len(),
                    7,
                    "{lang} {theme} {size:?}: a return action per hidden token"
                );
                assert!(
                    returns.iter().all(|(_, enabled)| *enabled),
                    "{lang} {theme} {size:?}: return actions are reachable"
                );

                // Only Label nodes: isolated bidi runs become TextRun children inside them.
                let mut lines: Vec<egui::Rect> = kit
                    .query_all_by(|n| {
                        n.role() == Role::Label && n.value().is_some_and(|s| s.contains(issuer))
                    })
                    .map(|n| n.rect())
                    .collect();
                assert_eq!(
                    lines.len(),
                    2,
                    "{lang} {theme} {size:?}: both long issuer ids are shown"
                );
                let short: Vec<egui::Rect> = kit
                    .query_all_by(|n| {
                        n.role() == Role::Label && n.value().is_some_and(|s| s.contains("@evo-lab"))
                    })
                    .map(|n| n.rect())
                    .collect();
                assert_eq!(
                    short.len(),
                    2,
                    "{lang} {theme} {size:?}: short issuer names are shown"
                );
                lines.extend(short);
                for line in &lines {
                    for (button, _) in &returns {
                        assert!(
                            !line.intersects(*button) && line.right() <= button.left(),
                            "{lang} {theme} {size:?}: issuer line {line:?} runs under the return button {button:?}"
                        );
                    }
                }
            }
        }
    }
}

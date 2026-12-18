//! On the demo core: a contested name's check (N1), its review (N2) with the fund «not
//! returned» before the password (AC-T6), the request sent (N3), «DPNS names» in every state of a
//! contest (N4, AC-T8), and the contest card (N5) opened from its row (AC-T21, entry 1).

use super::*;

/// N1: a contested name is answered with the vote, its fund and span, and the similar letters;
/// «Check the request» opens the review (N2).
#[test]
fn a_contested_name_is_answered_with_its_vote_and_goes_to_the_review() {
    let (_turn, mut kit) = demo_app("add-name-contested", "en");
    wait_for(&mut kit, "the contested answer", |k| {
        has_words(
            k,
            "@sam is a contested name: masternodes award it by vote. Fund ",
        )
    });
    assert!(has_words(&kit, "Similar letters are one name"), "R-6");
    wait_for(&mut kit, "«Check the request» on", |k| {
        on(k, "Check the request") == Some(true)
    });
    let form = kit.state().identity.adding_name.as_ref().unwrap();
    assert!(form.review.is_none());
    let label = form.asked.clone();
    kit.state_mut().last_done = None;
    button(&kit, "Check the request").click();
    wait_for_frame(&mut kit, "the current name's review after Check", |k| {
        k.state()
            .identity
            .adding_name
            .as_ref()
            .is_some_and(|f| f.asked == label && f.review.is_some())
    });
    assert!(has_text(&kit, "Check the name request"));
    assert!(has_words(&kit, "Fund for the vote"));
    assert!(has_words(&kit, "The masternode vote lasts "));
    // Any name submission queued by the review click precedes this demo FIFO checkpoint.
    super::dialog_scroll::finish_commands(&mut kit);
    let form = kit.state().identity.adding_name.as_ref().unwrap();
    assert!(
        !form.flow.waiting() && form.result.is_none(),
        "review must not submit the name"
    );
    assert!(
        !kit.state()
            .last_done
            .as_ref()
            .is_some_and(|(what, _)| what.starts_with("Name "))
    );
}

/// AC-T6 and AC-D2: the review says the fund is not returned, in its summary, in a wide window
/// in the smallest (800 × 440, the footer kept in the window); «Sign and send» waits
/// for the password. Where the summary is pinned the warning stands above the password; in the
/// one scroll (: the footer pinned under it) it scrolls with the summary, which is not
/// seen yet, so the button is held until a press brings it in.
#[test]
fn the_review_says_the_fund_is_not_returned_above_the_password() {
    for size in [egui::vec2(1024.0, 768.0), egui::vec2(800.0, 440.0)] {
        let (_turn, mut kit) = demo_app("add-name-review", "en");
        kit.set_size(size);
        kit.run_steps(4);
        wait_for(&mut kit, "the review", |k| {
            has_text(k, "Check the name request")
        });
        let warning = kit
            .query_all_by(|n| n.value().is_some_and(|v| v.contains("is not returned")))
            .next()
            .unwrap_or_else(|| panic!("{size:?}: the fund «not returned»"))
            .rect();
        let password = kit
            .query_all_by_role(Role::PasswordInput)
            .next()
            .unwrap_or_else(|| panic!("{size:?}: the password"))
            .rect();
        // The warning is in the review's summary. Where the window leaves the pinned
        // part room it stays in the window; in a window too low for it (the one scroll) it
        // scrolls with the summary, and the button acts only once that summary was in sight.
        let dialog = crate::components::dialog_seen(&kit.ctx).expect("the review");
        let (summary, _) = dialog.summary.expect("a summary");
        assert!(
            summary.expand(0.5).contains_rect(warning),
            "{size:?}: in the summary: {warning:?} / {summary:?}"
        );
        if dialog.one_scroll {
            // The summary scrolls, its warning in it; while it has not been in sight the primary
            // is held and its first press brings it in (`summary.rs`, which opens its dialog in
            // the low window — this one was opened in a larger one first, and seen there).
            let view = dialog.scrolled.expect("the one scroll");
            assert!(
                warning.top() >= view.top(),
                "{size:?}: in the scroll: {warning:?} / {view:?}"
            );
        } else {
            assert!(
                warning.bottom() <= password.top(),
                "{size:?}: above the password: {warning:?} / {password:?}"
            );
            assert!(
                warning.bottom() <= size.y && warning.top() >= 0.0,
                "{size:?}: in the window: {warning:?}"
            );
        }
        assert_eq!(
            on(&kit, "Sign and send the request"),
            Some(false),
            "{size:?}: not before the password"
        );
    }
}

/// R-2: a fund risen since the review is shown, was and now, before it is signed again.
#[test]
fn a_fund_risen_since_the_review_is_shown_before_signing_again() {
    let (_turn, mut kit) = demo_app("add-name-fund-rose", "en");
    wait_for(&mut kit, "the risen fund", |k| {
        has_words(k, "The fund rose: it was ")
    });
}

/// N3: the request is in, it is not the identity's name yet, and the card is a click away.
#[test]
fn a_sent_request_says_it_is_in_the_vote() {
    let (_turn, mut kit) = demo_app("add-name-sent", "en");
    wait_for(&mut kit, "the request sent", |k| {
        has_text(k, "The request for @sam is in the vote")
    });
    assert!(has_words(
        &kit,
        "While the vote lasts the name is not yours yet"
    ));
    assert_eq!(on(&kit, "Open the request"), Some(true));
}

/// AC-T8 and AC-D5: «DPNS names» shows every state of a contest — in the vote with its claims and
/// votes, waiting for the result, won, lost and blocked with the fund not returned and when they
/// leave the list — with «Claim another ›» and «Hide» on the lost and the blocked one.
#[test]
fn dpns_names_show_every_state_of_a_contest() {
    let (_turn, mut kit) = demo_app("names-contested", "en");
    wait_for(&mut kit, "the names", |k| has_text(k, "@nakamoto-dev"));
    for line in [
        "masternode vote · ",
        "the vote is over · waiting for the result",
        "went to another identity · the fund ",
        "blocked by the masternodes · the fund ",
        "leaves the list in ",
    ] {
        assert!(has_words(&kit, line), "«{line}»");
    }
    assert_eq!(
        kit.query_all_by_role(Role::Button)
            .filter(|b| b.accesskit_node().label().as_deref() == Some("Hide"))
            .count(),
        2,
        "«Hide» on the lost and the blocked name"
    );
    // A hidden one leaves the list at once (R-12): what the core says is no longer listed.
    show_wallet_edited(
        &mut kit,
        1,
        "the hidden name gone",
        |w| {
            if let Some(id) = w.identity.as_mut() {
                for n in &mut id.names {
                    if n.label == "bob"
                        && let Some(c) = n.contest.as_mut()
                    {
                        c.listed = false;
                    }
                }
            }
        },
        |k| !has_text(k, "@bob") && has_text(k, "@zed"),
    );
}

/// AC-T21, entry 1: a claimed name's row opens its contest card — the claims with their votes,
/// this identity's marked, the votes to block, and the rule of the result.
#[test]
fn a_claimed_names_row_opens_its_contest_card() {
    let (_turn, mut kit) = demo_app("names-contested", "en");
    wait_for(&mut kit, "the names", |k| has_text(k, "@nakamoto-dev"));
    click_words_of(&mut kit, "@nakamoto-dev");
    wait_for(&mut kit, "the card", |k| {
        has_text(k, "@nakamoto-dev — vote")
    });
    assert!(
        has_words(&kit, "· your identity"),
        "this identity's claim marked"
    );
    assert!(has_words(&kit, "Against all (block)"));
    assert!(has_words(&kit, "The most votes win."));
    assert!(has_words(&kit, "Votes proved by Platform · updated "));
}

/// N5b: the lost name's card has its result and «Hide from the list», which closes it.
#[test]
fn a_lost_names_card_offers_to_hide_it() {
    let (_turn, mut kit) = demo_app("contest-lost", "en");
    wait_for(&mut kit, "the card", |k| {
        has_text(k, "@bob — result of the vote")
    });
    assert!(has_words(&kit, "· got the name"), "the winner marked");
    assert!(has_words(&kit, "leaves the list in "));
    button(&kit, "Hide from the list").click();
    wait_for(&mut kit, "the card closed", |k| {
        !has_text(k, "@bob — result of the vote")
    });
}

/// AC-T22, entry 4: a click on a vote's result note opens Identity with the claim's contest card.
#[cfg(windows)]
#[test]
fn a_click_on_the_results_note_opens_the_contest_card() {
    let (_turn, mut kit) = demo_app("names-contested", "en");
    wait_for(&mut kit, "the names", |k| has_text(k, "@nakamoto-dev"));
    let id = kit
        .state()
        .snapshot
        .as_ref()
        .and_then(|s| s.wallet.as_ref())
        .and_then(|w| w.identity.as_ref())
        .map(|i| i.id.clone())
        .expect("the identity");
    kit.state_mut().screen = crate::screens::Screen::Overview;
    kit.state_mut().notifier.clicked(&id, "bob");
    wait_for(&mut kit, "the card", |k| {
        has_text(k, "@bob — result of the vote")
    });
    assert_eq!(kit.state().screen, crate::screens::Screen::Identity);
}

/// AC-T19 and AC-T21, entry 3: a hidden lost name leaves «DPNS names», History keeps the claim's
/// line (the fund paid) and the result's; the result's card opens the contest card with its
/// result, without «Hide from the list».
#[test]
fn history_keeps_a_hidden_names_lines_and_opens_its_card() {
    let (_turn, mut kit) = demo_app("contest-lost-hidden", "en");
    wait_for(&mut kit, "the names", |k| has_text(k, "@nakamoto-dev"));
    assert!(!has_text(&kit, "@bob"), "hidden: not listed");
    kit.state_mut().screen = crate::screens::Screen::Activity;
    wait_for(&mut kit, "History's lines", |k| {
        has_words(k, "The name @bob went to another identity")
            && has_words(k, "Request for the name @bob")
    });
    crate::screens::open_card(&kit.ctx, 9_021_000);
    wait_for(&mut kit, "the result's card", |k| {
        has_text(k, "Open the vote ›")
    });
    button(&kit, "Open the vote ›").click();
    wait_for(&mut kit, "the contest card", |k| {
        has_text(k, "@bob — result of the vote")
    });
    assert_eq!(kit.state().screen, crate::screens::Screen::Identity);
    assert!(!has_text(&kit, "Hide from the list"), "already hidden");
}

/// A claim's card names the fund and the writes apart — «Fund for the vote · not
/// refunded» and «Writes to Platform» — and calls nothing a fee.
#[test]
fn a_claims_card_names_the_fund_and_the_writes() {
    let (_turn, mut kit) = demo_app("contest-lost-hidden", "en");
    kit.state_mut().screen = crate::screens::Screen::Activity;
    wait_for(&mut kit, "the claim's line", |k| {
        has_words(k, "Request for the name @bob")
    });
    crate::screens::open_card(&kit.ctx, 9_021_002);
    wait_for(&mut kit, "the claim's card", |k| {
        has_words(k, "Fund for the vote · not refunded: ")
    });
    assert!(has_words(&kit, "Writes to Platform: "));
    assert!(!has_words(&kit, "Fee: "), "the fund is no fee");
}

/// AC-A7: «Hide amounts» masks the unreturned contest fund in «DPNS names», the contest card
/// and the name check and review, keeping the states and dates; «Show amounts» brings it back.
#[test]
fn hidden_amounts_hide_the_unreturned_fund() {
    let (turn, mut kit) = demo_app("names-contested", "en");
    wait_for(&mut kit, "the names", |k| has_text(k, "@nakamoto-dev"));
    let fund = kit
        .state()
        .snapshot
        .as_ref()
        .and_then(|s| s.wallet.as_ref())
        .map(|w| w.fees.name_contest_fund)
        .expect("the wallet");
    let fund = crate::format::amount(fund);
    kit.state_mut().settings.flip_hide_amounts();
    kit.run_steps(3);
    for line in [
        "went to another identity · the fund •••• DASH was not returned",
        "blocked by the masternodes · the fund •••• DASH was not returned",
        "leaves the list in ",
    ] {
        assert!(has_words(&kit, line), "«{line}»");
    }
    assert!(
        !has_words(&kit, &format!("the fund {fund} was not returned")),
        "the fund hidden"
    );
    kit.state_mut().settings.flip_hide_amounts();
    wait_for(&mut kit, "the fund back", |k| {
        has_words(k, &format!("the fund {fund} was not returned"))
    });
    drop(kit);
    drop(turn);

    let (turn, mut kit) = demo_app("contest-lost", "en");
    wait_for(&mut kit, "the card", |k| {
        has_text(k, "@bob — result of the vote")
    });
    kit.state_mut().settings.flip_hide_amounts();
    kit.run_steps(3);
    assert!(
        has_words(&kit, "Fund: •••• DASH · paid, not returned"),
        "{:?}",
        painted_texts(&kit)
    );
    assert!(
        !has_words(&kit, &format!("Fund: {fund}")),
        "the card's fund hidden"
    );
    assert!(has_words(&kit, "Result: "), "the result's date stays");
    drop(kit);
    drop(turn);

    let (turn, mut kit) = demo_app("add-name-contested", "en");
    wait_for(&mut kit, "the contested answer", |k| {
        has_words(k, "@sam is a contested name:")
    });
    kit.state_mut().settings.flip_hide_amounts();
    kit.run_steps(3);
    assert!(
        has_words(&kit, "Fund •••• DASH, result in about"),
        "{:?}",
        painted_texts(&kit)
    );
    assert!(has_words(&kit, "Name registration: •••• DASH"));
    assert!(has_words(&kit, "Fund for the vote: •••• DASH"));
    assert!(!has_words(&kit, &fund), "the name's sums hidden");
    kit.state_mut().settings.flip_hide_amounts();
    wait_for(&mut kit, "the check's fund back", |k| {
        has_words(k, &format!("Fund {fund}, result in about"))
    });
    drop(kit);
    drop(turn);

    let (turn, mut kit) = demo_app("add-name-review", "en");
    wait_for(&mut kit, "the review", |k| {
        has_text(k, "Check the name request")
    });
    kit.state_mut().settings.flip_hide_amounts();
    kit.run_steps(3);
    for line in [
        "Fund for the vote: •••• DASH",
        "The fund •••• DASH is not returned",
    ] {
        assert!(has_words(&kit, line), "«{line}»");
    }
    assert!(
        !has_words(&kit, &format!("Fund for the vote: {fund}")),
        "the review's fund hidden"
    );
    assert!(
        !has_words(&kit, &format!("The fund {fund} is not returned")),
        "the review's warning hidden"
    );
    drop(kit);
    drop(turn);

    let (turn, mut kit) = demo_app("create-identity-nameless", "en");
    kit.set_size(egui::vec2(1024.0, 1000.0));
    kit.state_mut().create_identity.name = "sam".into();
    wait_for(&mut kit, "the contested answer", |k| {
        has_words(k, "@sam is a contested name: masternodes award it by vote.")
    });
    kit.state_mut().settings.flip_hide_amounts();
    kit.run_steps(3);
    assert!(
        has_words(&kit, "You claim @sam right after (fund •••• DASH)"),
        "{:?}",
        painted_texts(&kit)
    );
    assert!(
        has_words(
            &kit,
            "The identity is made now without it; you claim it (fund •••• DASH)"
        ),
        "{:?}",
        painted_texts(&kit)
    );
    assert!(
        !has_words(&kit, &format!("(fund {fund})")),
        "the creation's fund hidden"
    );
    drop(kit);
    drop(turn);
}

/// AC-T21, entry 2: Overview has the notice of a name in its vote, and «Open the vote» opens its
/// card on Identity; «×» takes the notice away.
#[test]
fn overview_shows_a_name_in_its_vote_and_opens_its_card() {
    let (_turn, mut kit) = demo_app("overview", "en");
    wait_for(&mut kit, "the notice", |k| {
        has_words(k, "The name @nakamoto-dev is in the masternode vote · ")
    });
    button(&kit, "Open the vote").click();
    wait_for(&mut kit, "the card", |k| {
        has_text(k, "@nakamoto-dev — vote")
    });
    assert_eq!(kit.state().screen, crate::screens::Screen::Identity);
}

/// AC-T21, entry 5: «Add a name» on a name this identity already asked for says so and opens its
/// card; after a request is sent, «Open the request» asks for that request's card.
#[test]
fn add_a_name_leads_to_the_request_it_already_has() {
    let (_turn, mut kit) = demo_app("add-name", "en");
    kit.state_mut()
        .identity
        .adding_name
        .as_mut()
        .expect("the form")
        .name = "nakamoto-dev".into();
    wait_for(&mut kit, "the answer", |k| {
        has_words(
            k,
            "You are already in the vote for @nakamoto-dev from this identity",
        )
    });
    button(&kit, "Open the request ›").click();
    wait_for(&mut kit, "the card", |k| {
        has_text(k, "@nakamoto-dev — vote")
    });

    drop((_turn, kit));
    let (_turn, mut kit) = demo_app("add-name-sent", "en");
    wait_for(&mut kit, "the request sent", |k| {
        has_text(k, "Open the request")
    });
    button(&kit, "Open the request").click();
    kit.run_steps(2);
    assert!(
        kit.state().identity.adding_name.is_none(),
        "the dialog gives way"
    );
}

/// «×» On Overview's notice of the vote takes it away and the core keeps it
/// closed (the demo as the file does); the vote's other entries stay.
#[test]
fn overviews_notice_closed_stays_closed() {
    let (_turn, mut kit) = demo_app("overview", "en");
    wait_for(&mut kit, "the notice", |k| {
        has_words(k, "The name @nakamoto-dev is in the masternode vote · ")
    });
    let cross = kit
        .query_all_by_role(Role::Button)
        .find(|b| {
            b.accesskit_node()
                .label()
                .is_some_and(|l| l.contains("Close"))
        })
        .expect("the notice's «×»");
    cross.click();
    wait_for(&mut kit, "the notice gone", |k| {
        !has_words(k, "The name @nakamoto-dev is in the masternode vote · ")
    });
    // CloseNameNotice applies the edit and publishes its snapshot on the demo worker
    // before servicing this checkpoint. The assertion below still checks the UI.
    super::dialog_scroll::finish_commands(&mut kit);
    kit.step();
    assert!(
        !has_words(&kit, "The name @nakamoto-dev is in the masternode vote · "),
        "the next snapshot keeps it closed"
    );
}

/// AC-T23 (UC-5): «Create an identity» with a contested name makes the identity without it, says
/// the claim and its fund before the password, and Identity then offers the claim, whose review
/// (N2) opens at once — two spends, two passwords.
#[test]
fn a_contested_name_at_the_creation_is_claimed_right_after() {
    let (_turn, mut kit) = demo_app("create-identity-nameless", "en");
    kit.set_size(egui::vec2(1024.0, 1000.0));
    kit.state_mut().create_identity.name = "sam".into();
    wait_for(&mut kit, "the contested answer", |k| {
        has_words(
            k,
            "@sam is a contested name: masternodes award it by vote. The identity is made now without it",
        )
    });
    wait_for(&mut kit, "«Create for …» on", |k| {
        k.query_all_by_role(Role::Button).any(|b| {
            b.accesskit_node()
                .label()
                .is_some_and(|l| l.starts_with("Create for "))
                && !b.accesskit_node().is_disabled()
        })
    });
    let create_for = |kit: &Kit| {
        kit.query_all_by_role(Role::Button)
            .find(|b| {
                b.accesskit_node()
                    .label()
                    .is_some_and(|l| l.starts_with("Create for "))
            })
            .expect("«Create for …»")
            .scroll_to_me()
    };
    // In sight first: the Core form starts with its warning.
    create_for(&kit);
    // egui scrolls there over a few frames: the click comes once it stands.
    kit.run_steps(10);
    kit.query_all_by_role(Role::Button)
        .find(|b| {
            b.accesskit_node()
                .label()
                .is_some_and(|l| l.starts_with("Create for "))
        })
        .expect("«Create for …»")
        .click();
    kit.run_steps(3);
    assert!(has_text(&kit, "Check the new identity"));
    assert!(
        has_words(
            &kit,
            "@sam is not part of this: masternodes award it by vote."
        ),
        "the claim and its fund, before the password"
    );
    button(&kit, "Sign and create").click();
    wait_for(&mut kit, "Identity offering the claim", |k| {
        k.state().screen == crate::screens::Screen::Identity && has_text(k, "Claim @sam ›")
    });
    let named = kit
        .state()
        .snapshot
        .as_ref()
        .and_then(|s| s.wallet.as_ref())
        .and_then(|w| w.identity.as_ref())
        .is_some_and(|i| i.names.iter().any(|n| n.label == "sam"));
    assert!(!named, "made without the contested name");
    button(&kit, "Check the request").click();
    wait_for(&mut kit, "the review", |k| {
        has_text(k, "Check the name request")
    });
}

/// АРХ-6, AC-T11 and AC-T14: the review takes a link «where my identity is confirmed» only
/// https within 128 characters, said under the field; a good one has a line of its own, «≈».
#[test]
fn the_reviews_link_is_checked_and_has_a_line_of_its_own() {
    let (_turn, mut kit) = demo_app("add-name-review", "en");
    kit.set_size(egui::vec2(1024.0, 1000.0));
    wait_for(&mut kit, "the review", |k| {
        has_text(k, "Check the name request")
    });
    assert!(has_words(
        &kit,
        "A site or social page where masternodes can see who you are · optional"
    ));
    let set = |kit: &mut Kit, link: &str| {
        kit.state_mut()
            .identity
            .adding_name
            .as_mut()
            .expect("the form")
            .link = link.into();
        kit.run_steps(3);
    };
    set(&mut kit, "http://example.com/me");
    assert!(has_words(
        &kit,
        "A link https:// of at most 128 characters is needed"
    ));
    assert!(!has_words(&kit, "Link for voters"));
    set(&mut kit, "https://example.com/me");
    assert!(has_words(
        &kit,
        "Everyone sees the link; voters in DashPay see it on the request's card."
    ));
    assert!(has_words(&kit, "Link for voters: ≈ "), "its own line");
}

/// АРХ-6, AC-T12: a link the claim kept but Platform did not take is said on the contest card, and
/// written again alone, with a password: never the fund again.
#[test]
fn a_link_not_written_is_offered_again_alone() {
    let (_turn, mut kit) = demo_app("contest-card", "en");
    wait_for(&mut kit, "the card", |k| {
        has_text(k, "@nakamoto-dev — vote")
    });
    assert!(has_words(&kit, "Link for voters: https://example.com/sam"));
    assert!(has_words(
        &kit,
        "The request is in; the link was not written."
    ));
    assert!(
        kit.query_all_by_role(Role::Button)
            .any(|b| b.accesskit_node().label().as_deref() == Some("Write the link again")),
        "the retry"
    );
}

/// N3's «Credits @…» with a long name and both sums: the sums go under the label, the
/// row two lines high, as 's in «Buy».
#[test]
fn the_reviews_credits_row_does_not_overlap_its_label() {
    let (_turn, mut kit) = demo_app("add-name-review", "en");
    kit.set_size(egui::vec2(1040.0, 1000.0));
    wait_for(&mut kit, "the review", |k| {
        has_text(k, "Check the name request")
    });
    let long = |w: &mut evolite_api::Wallet| {
        if let Some(i) = w.identity.as_mut() {
            i.names = vec![evolite_api::DpnsName {
                label: "qa-kestrel-1108c-a-long-name".into(),
                primary: true,
                state: evolite_api::NameState::Registered,
                contest: None,
            }];
        }
    };
    let row = |kit: &Kit| {
        kit.query_all_by(|n| {
            n.label().or_else(|| n.value()).is_some_and(|w| {
                w.contains(" credits: ") && w.contains("a-long-name") && w.contains(" › ")
            })
        })
        .next()
        .map(|n| n.rect())
    };
    show_wallet_edited(&mut kit, 1, "the long name", long, |k| row(k).is_some());
    let rect = row(&kit).expect("the credits row");
    assert!(rect.height() > 30.0, "{rect:?}");
}

/// «New identity» with a contested name puts in the least its claim right after takes
/// (the write and the fund), not 0.3 DASH, and says so; the steps name the label typed and its
/// fund, with no «preorder + domain»; the vote's span is the network's (the demo's 90 minutes).
/// A regular name then gets the 0.3 DASH back while the person has not changed the amount.
#[test]
fn a_contested_name_at_the_creation_suggests_its_claims_least() {
    let (_turn, mut kit) = demo_app("create-identity-nameless", "en");
    kit.set_size(egui::vec2(1024.0, 1000.0));
    kit.state_mut().create_identity.name = "sam".into();
    wait_for(&mut kit, "the contested answer", |k| {
        has_words(k, "@sam is a contested name: masternodes award it by vote.")
    });
    kit.run_steps(2);
    let fees = kit
        .state()
        .snapshot
        .as_ref()
        .and_then(|s| s.wallet.as_ref())
        .map(|w| w.fees.clone())
        .expect("the wallet");
    let least = (fees.name_credits_needed() + fees.name_contest_fund)
        .max(fees.identity_amount_least(false));
    assert_ne!(least, 30_000_000);
    assert_eq!(kit.state().create_identity.suggested, Some(least));
    assert_eq!(
        kit.state().create_identity.amount,
        crate::format::input_text(least)
    );
    assert!(has_words(
        &kit,
        "The least for the name's claim right after: its write and the fund."
    ));
    assert!(has_words(
        &kit,
        &format!(
            "You claim @sam right after (fund {})",
            crate::format::amount(fees.name_contest_fund)
        )
    ));
    assert!(!has_text(&kit, "preorder"), "no inner words");
    assert!(has_words(
        &kit,
        "masternodes award them by a vote of 90 minutes"
    ));
    assert!(!has_text(&kit, "up to 14 days"));

    kit.state_mut().create_identity.name = "sam5".into();
    wait_for(&mut kit, "the regular answer", |k| {
        k.state().create_identity.suggested == Some(30_000_000)
    });
    assert_eq!(
        kit.state().create_identity.amount,
        crate::format::input_text(30_000_000)
    );
}

/// N3 says what the claim took — its History line's debit (the credits before and
/// after) — and, before that line is in, the claim's own estimate with «≈»: never the regular
/// name's price plus the fund (QA: 0.10072473 for a claim that took 0.10107336).
#[test]
fn the_sent_claim_says_what_it_took() {
    let (_turn, mut kit) = demo_app("add-name-sent", "en");
    kit.set_size(egui::vec2(1024.0, 1000.0));
    wait_for(&mut kit, "N3", |k| {
        has_words(k, "The fund and the write were paid from the credits of")
    });
    let fees = kit
        .state()
        .snapshot
        .as_ref()
        .and_then(|s| s.wallet.as_ref())
        .map(|w| w.fees.clone())
        .expect("the wallet");
    let fund = 10_000_000;
    let regular = crate::format::amount(fees.name_price(false) + fund);
    // N2t's total (its write row, the fund, no link), not the credits' bound.
    assert_eq!(
        fees.name_claim_total(fund, 0),
        fees.name_claim_writes() + fund,
        "N3's estimate is N2t's sum"
    );
    let estimate = format!(
        "≈ {}",
        crate::format::amount(fees.name_claim_total(fund, 0))
    );
    assert!(has_words(&kit, &estimate), "the claim's estimate");
    if fees.name_price(false) != fees.name_credits_needed() {
        assert!(
            !has_words(&kit, &format!(": {regular}.")),
            "not a regular name's price"
        );
    }
    let took = 10_107_336;
    show_wallet_edited(
        &mut kit,
        1,
        "the claim's line",
        |w| {
            if w.activity.iter().any(|a| a.id == 0xB220) {
                return;
            }
            let mut line = w.activity.first().cloned().expect("a line");
            line.id = 0xB220;
            line.kind = evolite_api::ActivityKind::NameClaimed {
                label: "sam".into(),
            };
            line.amount = -took;
            line.at = chrono::Local::now().timestamp();
            w.activity.insert(0, line);
        },
        |k| has_words(k, &format!(": {}.", crate::format::amount(took))),
    );
    assert!(!has_words(&kit, &estimate), "the fact, not the estimate");
}

/// (The review's scenario 9): «Write the link again» writes once per click, and never
/// again while it waits or once answered; a wrong password is said under its field and the field
/// is empty; the lock wipes a typed password; the answer is the card's, not «Add a name»'s.
#[test]
fn the_link_written_again_is_one_write_per_click() {
    const AGAIN: &str = "Write the link again";
    let (_turn, mut kit) = demo_app("contest-card", "en");
    wait_for(&mut kit, "the card", |k| on(k, AGAIN).is_some());
    // Clicked first: the focus left on the button would take the keys otherwise.
    let type_password = |kit: &mut Kit| {
        kit.query_all_by_role(Role::PasswordInput)
            .next()
            .expect("the password field")
            .click();
        kit.run_steps(2);
        kit.query_all_by_role(Role::PasswordInput)
            .next()
            .expect("the password field")
            .type_text("pw");
        kit.run_steps(2);
    };
    let waiting = |kit: &Kit| kit.state().identity.link_flow.waiting_ask();
    // The card's own «Close», then the card opened again (from its row, as the person would).
    let close_and_reopen = |kit: &mut Kit| {
        let card = kit.state().identity.contest.clone();
        kit.query_all_by_role_and_label(Role::Button, "Close")
            .last()
            .expect("the card's Close")
            .click();
        kit.run_steps(2);
        let identity = &kit.state().identity;
        assert!(identity.contest.is_none(), "closed");
        assert!(
            identity.link_flow.can_act() && !identity.link_flow.password.ready(true),
            "closing forgets the write and its password"
        );
        kit.state_mut().identity.contest = card;
        kit.run_steps(2);
        assert!(on(kit, AGAIN).is_some(), "open again");
    };
    assert_eq!(on(&kit, AGAIN), Some(false), "no password yet");
    type_password(&mut kit);
    assert_eq!(on(&kit, AGAIN), Some(true));

    // One click, one write; another click, waiting or answered (the demo answers at once),
    // writes nothing: no new number, the button off.
    button(&kit, AGAIN).click();
    kit.run_steps(1);
    let ask = waiting(&kit);
    assert!(ask.is_some(), "written");
    button(&kit, AGAIN).click();
    kit.run_steps(2);
    let flow = &kit.state().identity.link_flow;
    assert!(!flow.can_act(), "no write again");
    assert!(
        flow.waiting_ask().is_none_or(|a| Some(a) == ask),
        "no second write"
    );
    assert_eq!(on(&kit, AGAIN), Some(false), "the button off");
    close_and_reopen(&mut kit);

    // A wrong password: said under the field, the field empty, the card's own answer.
    type_password(&mut kit);
    button(&kit, AGAIN).click();
    kit.run_steps(1);
    let ask = waiting(&kit);
    assert!(ask.is_some());
    // «Add a name» open too, waiting for its own answer (its own number).
    kit.state_mut().identity.adding_name = Some(Default::default());
    let form = kit
        .state_mut()
        .identity
        .adding_name
        .as_mut()
        .expect("the form");
    let own = match form.flow.command(
        evolite_api::Spend::AddName {
            name: "another".into(),
            contest_fund: None,
            link: None,
        },
        false,
        (),
    ) {
        Some(evolite_api::Command::Spend { ask, .. }) => Some(ask),
        _ => None,
    };
    assert!(own.is_some() && own != ask);
    kit.state_mut()
        .identity
        .on_name_done(ask, &Err(evolite_api::CoreError::WrongPassword));
    let flow = &kit.state().identity.link_flow;
    assert!(flow.can_act() && flow.password.is_wrong(), "said");
    assert!(!flow.password.ready(true), "the field empty");
    let form = kit.state().identity.adding_name.as_ref().expect("the form");
    assert_eq!(
        form.flow.waiting_ask(),
        own,
        "«Add a name» still waits for its own answer"
    );
    assert!(form.result.is_none(), "not «Add a name»'s");
    kit.state_mut().identity.adding_name = None;
    kit.run_steps(2);

    // Typed again and answered: no second write until the card is closed.
    type_password(&mut kit);
    button(&kit, AGAIN).click();
    kit.run_steps(1);
    let ask = waiting(&kit);
    assert!(ask.is_some());
    kit.state_mut().identity.on_name_done(ask, &Ok(()));
    kit.run_steps(2);
    assert_ne!(on(&kit, AGAIN), Some(true), "answered: none again");

    // The lock wipes what was typed for the next write.
    close_and_reopen(&mut kit);
    type_password(&mut kit);
    assert!(kit.state().identity.link_flow.password.ready(true));
    draw_edited(&mut kit, 1, |app| {
        if let Some(s) = app.snapshot.as_mut() {
            s.vault = evolite_api::VaultState::Locked;
        }
    });
    assert!(
        !kit.state().identity.link_flow.password.ready(true),
        "wiped"
    );
}

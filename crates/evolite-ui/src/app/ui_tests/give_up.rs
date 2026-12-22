//! Giving up a name on the demo core (`--screen identity`: @satoshi, the main name, registered
//! and contested), as the designer drew it: a name's «⋯» only on a network proved at protocol 15,
//! a contested name's «Free the name» dimmed with why, and closing for good
//! through «Next» and a step of its own with the password.

use super::*;
use crate::components::spend_flow::Stage;
use crate::screens::identity::give_up::{GiveUpWindow, Step};

const MENU: &str = "@satoshi — actions";

/// The network's Platform protocol, as a proved answer would show it.
fn on_protocol(kit: &mut Kit, protocol: u32, seen: impl Fn(&Kit) -> bool) {
    show_edited(
        kit,
        2,
        "the protocol",
        move |app| {
            if let Some(s) = app.snapshot.as_mut() {
                s.platform_protocol = Some(protocol);
            }
        },
        seen,
    );
}

/// Clicks the choice card whose words start with `title`.
fn card(kit: &mut Kit, title: &str) {
    kit.get_by(|n| n.label().is_some_and(|l| l.starts_with(title)))
        .click();
    kit.run_steps(3);
}

/// The window open on @satoshi through its «⋯», its choices read.
fn open_give_up(kit: &mut Kit) {
    on_protocol(kit, 15, |k| on(k, MENU).is_some());
    button(kit, MENU).click();
    wait_for(kit, "the menu", |k| on(k, "Give up the name…").is_some());
    // The menu takes clicks once it is laid out, a frame or two after it shows.
    kit.run_steps(3);
    button(kit, "Give up the name…").click();
    wait_for(kit, "the choices", |k| {
        has_words(k, "Close the name for good")
    });
}

/// On protocol 14 the name has no «⋯»; once the network is shown at 15, in the same
/// window, it has, with «Copy name» and «Give up the name…». Mutant: the «⋯» without the
/// protocol's gate → red.
#[test]
fn a_names_menu_shows_only_on_protocol_15() {
    let (_turn, mut kit) = demo_app("identity", "en");
    on_protocol(&mut kit, 14, |k| {
        has_text(k, "@satoshi") && on(k, MENU).is_none()
    });
    on_protocol(&mut kit, 15, |k| on(k, MENU) == Some(true));
    button(&kit, MENU).click();
    wait_for(&mut kit, "the menu", |k| {
        on(k, "Copy name").is_some() && on(k, "Give up the name…").is_some()
    });
}

/// AC-D1, N1: «⋯» is reachable by Tab and Enter opens its menu; both menu entries are Tab
/// stops and Enter on «Give up the name…» opens the choices; the menu opens below the row and
/// never covers the row's icons. Mutant: dots not a Tab stop, or the menu over the row → red.
#[test]
fn the_names_menu_is_reached_and_operated_by_keyboard_below_the_row() {
    let (_turn, mut kit) = demo_app("identity", "en");
    on_protocol(&mut kit, 15, |k| on(k, MENU) == Some(true));
    tab_to(&mut kit, MENU);
    assert_eq!(focused(&kit).as_deref(), Some(MENU));
    enter(&mut kit);
    wait_for(&mut kit, "the menu", |k| {
        on(k, "Copy name").is_some() && on(k, "Give up the name…").is_some()
    });
    let dots = button(&kit, MENU).rect();
    let copy = button(&kit, "Copy name").rect();
    let give_up = button(&kit, "Give up the name…").rect();
    let screen = kit.ctx.content_rect();
    assert!(
        copy.top() >= dots.bottom() && give_up.top() >= copy.bottom(),
        "the menu opens below the row: dots {dots:?}, copy {copy:?}, give up {give_up:?}"
    );
    assert!(
        !copy.intersects(dots) && !give_up.intersects(dots),
        "the menu never covers a row icon"
    );
    assert!(
        screen.contains_rect(copy) && screen.contains_rect(give_up),
        "the menu is on screen: {screen:?}, copy {copy:?}, give up {give_up:?}"
    );
    assert!(
        copy.left() >= dots.right(),
        "the menu opens into the free room on the right of the dots: dots {dots:?}, copy {copy:?}"
    );
    // The menu entries are Tab stops too; Enter on the second opens the choices.
    tab_to(&mut kit, "Copy name");
    assert_eq!(focused(&kit).as_deref(), Some("Copy name"));
    tab(&mut kit, false);
    assert_eq!(focused(&kit).as_deref(), Some("Give up the name…"));
    enter(&mut kit);
    wait_for(&mut kit, "the choices", |k| {
        has_words(k, "Close the name for good")
    });
}

/// Nothing is chosen beforehand («Continue» off); @satoshi is contested — «Free the
/// name» says why it is not available, with the line on short names, and does nothing.
#[test]
fn a_contested_name_can_only_be_closed() {
    let (_turn, mut kit) = demo_app("identity", "en");
    open_give_up(&mut kit);
    assert_eq!(on(&kit, "Continue"), Some(false), "nothing chosen");
    // Painted, wherever its line breaks: one quiet row under the usable choice.
    let painted = painted_texts(&kit).join(" ").replace('\n', " ");
    assert!(
        painted.contains("Free the name — unavailable for contested names"),
        "{painted}"
    );
    assert!(
        !painted.contains("Not available: this is a contested name"),
        "the full disabled card's sentence is gone: {painted}"
    );
    assert!(has_words(&kit, "short names without digits 2–9"));
    let cards: Vec<String> = kit
        .query_all_by_role(Role::RadioButton)
        .filter(|n| !n.accesskit_node().is_disabled())
        .filter_map(|n| n.accesskit_node().label())
        .collect();
    assert_eq!(
        cards,
        ["Close the name for good"],
        "only the usable choice is a card; Free is a quiet row"
    );
    assert_eq!(on(&kit, "Continue"), Some(false), "still nothing chosen");
}

/// The customer's second confirmation: closing has no tick and no
/// password in the first step, «Next»; its own step says the name and takes the password once;
/// signed, «Done» and History's line.
#[test]
fn closing_for_good_goes_through_its_own_step() {
    let (_turn, mut kit) = demo_app("identity", "en");
    open_give_up(&mut kit);
    card(&mut kit, "Close the name for good");
    wait_for(&mut kit, "closing chosen", |k| on(k, "Next") == Some(true));
    assert!(has_words(
        &kit,
        "Payments to @satoshi will no longer reach you"
    ));
    assert!(
        !has_text(&kit, "I understand this cannot be undone"),
        "no tick for closing"
    );
    assert!(
        kit.query_all_by_role(Role::PasswordInput).next().is_none(),
        "no password yet"
    );
    button(&kit, "Next").click();
    wait_for(&mut kit, "the second step", |k| {
        has_words(k, "Nobody will be able to take @satoshi again")
    });
    assert!(has_text(&kit, "Close the name for good?"));
    assert_eq!(
        on(&kit, "Close the name for good"),
        Some(false),
        "not before the password"
    );
    let back = button(&kit, "Back");
    assert!(back.accesskit_node().is_focused(), "the focus is on «Back»");
    assert!(
        ring_around(&kit, back.rect()),
        "N5: the ring is seen on «Back» at once"
    );
    kit.get_by_role(Role::PasswordInput).click();
    kit.run_steps(2);
    kit.get_by_role(Role::PasswordInput).type_text("demo");
    kit.run_steps(3);
    // Enter from the field does not confirm: only the button does.
    enter(&mut kit);
    kit.run_steps(3);
    assert!(
        has_text(&kit, "Close the name for good?"),
        "Enter confirmed"
    );
    assert_eq!(on(&kit, "Close the name for good"), Some(true));
    button(&kit, "Close the name for good").click();
    wait_for(&mut kit, "done", |k| {
        has_words(k, "Name @satoshi was closed for good") && on(k, "Done") == Some(true)
    });
    let line = kit
        .state()
        .snapshot
        .as_ref()
        .and_then(|s| s.wallet.as_ref())
        .is_some_and(|w| {
            w.activity.iter().any(|a| {
                matches!(&a.kind, evolite_api::ActivityKind::NameGivenUp { label, closed: true } if label == "satoshi")
            })
        });
    assert!(line, "History's line");
}

/// The window of a preset, changed by `edit`, until `seen`.
fn edit_give_up(kit: &mut Kit, edit: impl Fn(&mut GiveUpWindow), seen: impl Fn(&Kit) -> bool) {
    show_edited(
        kit,
        2,
        "the window",
        move |app| {
            if let Some(win) = app.identity.give_up.as_mut() {
                edit(win);
            }
        },
        seen,
    );
}

/// Freeing a name that may be freed (`--screen give-up-free`, the ordinary
/// @satoshi-workshop-notes, not the main one) shows the payments' warning, who pays and the fee
/// with «≈»; «Free the name» stays off without the tick, and with the tick but no password.
/// The lines on the main name and the last name are the ones the network's choices give.
/// Mutant: the button on without the tick → red.
#[test]
fn freeing_needs_the_tick_and_the_password() {
    let (_turn, mut kit) = demo_app("give-up-free", "en");
    wait_for(&mut kit, "freeing chosen", |k| {
        has_words(
            k,
            "Payments to @satoshi-workshop-notes will no longer reach you",
        )
    });
    assert!(has_words(&kit, "Payer: @satoshi") && has_words(&kit, "Fee: ≈"));
    assert!(
        !has_words(&kit, "The identity will have no name left")
            && !has_words(&kit, "The main name will be"),
        "N3: an ordinary non-main name has no line about the main name"
    );
    assert_eq!(
        on(&kit, "Free the name"),
        Some(false),
        "no tick, no password"
    );
    kit.get_by_role(Role::PasswordInput).click();
    kit.run_steps(2);
    kit.get_by_role(Role::PasswordInput).type_text("demo");
    kit.run_steps(3);
    assert_eq!(on(&kit, "Free the name"), Some(false), "no tick");
    kit.get_by_role_and_label(Role::CheckBox, "I understand this cannot be undone")
        .click();
    wait_for(&mut kit, "ticked", |k| on(k, "Free the name") == Some(true));
    edit_give_up(
        &mut kit,
        |win| {
            if let Step::Choose { choices, .. } = &mut win.step {
                choices.next_primary = Some("alice".into());
                choices.last_name = false;
            }
        },
        |k| has_words(k, "The main name will be"),
    );
    assert!(has_words(&kit, "@alice"));
    edit_give_up(
        &mut kit,
        |win| {
            if let Step::Choose { choices, .. } = &mut win.step {
                choices.next_primary = None;
                choices.last_name = true;
            }
        },
        |k| has_words(k, "The identity will have no name left"),
    );
    assert!(!has_words(&kit, "The main name will be"));
}

/// AC-D10, N13: at 800 × 440 the warning, the payer, the fee, the tick, the password and the
/// buttons stay in the window without scrolling; the middle (the cards) scrolls between them.
#[test]
fn freeing_keeps_its_warning_fee_tick_and_password_in_the_smallest_window() {
    let (_turn, mut kit) = demo_app("give-up-free", "en");
    kit.set_size(egui::vec2(800.0, 440.0));
    kit.run_steps(6);
    wait_for(&mut kit, "freeing chosen at 800 × 440", |k| {
        has_words(
            k,
            "Payments to @satoshi-workshop-notes will no longer reach you",
        )
    });
    let seen = crate::components::dialog_seen(&kit.ctx).expect("the give-up dialog");
    assert!(!seen.one_scroll, "the summary stays pinned: {seen:?}");
    let window = kit.ctx.content_rect();
    let (summary, in_sight) = seen.summary.expect("the summary");
    assert!(in_sight && window.contains_rect(summary), "{summary:?}");
    let footer = seen.footer.expect("the footer");
    assert!(window.contains_rect(footer), "{footer:?}");
    for text in [
        "Payments to @satoshi-workshop-notes will no longer reach you",
        "I understand this cannot be undone",
    ] {
        let shown = kit
            .query_all_by(|n| {
                n.value().is_some_and(|v| v.contains(text))
                    || n.label().is_some_and(|l| l.contains(text))
            })
            .any(|n| window.contains_rect(n.rect()));
        assert!(shown, "«{text}» is not in the window {window:?}");
    }
    let payer_fee = kit
        .query_all_by(|n| {
            let has = |s: &str| s.contains("Payer @satoshi · credits") && s.contains("≈");
            n.label().is_some_and(|l| has(&l)) || n.value().is_some_and(|v| has(&v))
        })
        .next()
        .expect("the payer and fee share one row with the amount");
    assert!(
        window.contains_rect(payer_fee.rect()),
        "the payer and fee row at {:?} is out of {window:?}",
        payer_fee.rect()
    );
    assert!(window.contains_rect(kit.get_by_role(Role::PasswordInput).rect()));
    assert!(has_words(&kit, "Close the name for good"));
    assert!(
        seen.scrolled.is_none(),
        "both choices fit whole under the pinned summary: {seen:?}"
    );
}

/// A pinned summary is useful only if both cards remain actionable. Scroll
/// each choice into view, then actually change it at the smallest window size.
#[test]
fn the_smallest_give_up_dialog_keeps_both_choices_reachable_including_rtl() {
    for lang in ["en", "ru", "de", "fr", "ar"] {
        let (_turn, mut kit) = demo_app("give-up-free", lang);
        kit.set_size(egui::vec2(800.0, 440.0));
        kit.run_steps(6);
        for (choice, action, enabled) in [
            ("Close the name for good", "Next", true),
            ("Free the name", "Free the name", false),
        ] {
            let choice = crate::i18n::spoken(choice);
            let action = crate::i18n::spoken(action);
            let radio = |k: &Kit| k.get_by_role_and_label(Role::RadioButton, &choice).rect();
            wait_for(&mut kit, "a choice of the name", |k| {
                k.query_all_by_role_and_label(Role::RadioButton, &choice)
                    .next()
                    .is_some()
            });
            kit.get_by_role_and_label(Role::RadioButton, &choice)
                .scroll_to_me();
            kit.run_steps(8);
            let dialog = crate::components::dialog_seen(&kit.ctx).expect("the give-up dialog");
            let window = kit.ctx.content_rect();
            let rect = radio(&kit);
            let view = dialog.scrolled.unwrap_or(dialog.rect);
            assert!(
                window.contains(rect.center()) && view.contains(rect.center()),
                "{lang} {choice}: {rect:?} in {view:?}"
            );
            let wrong = super::dialog_scroll::kept(&kit);
            assert!(wrong.is_empty(), "{lang} {choice}: {wrong:?}");
            kit.get_by_role_and_label(Role::RadioButton, &choice)
                .click();
            wait_for(&mut kit, "the selected action", |k| {
                on(k, &action) == Some(enabled)
            });
            kit.run_steps(4);
            assert!(
                window.contains_rect(button(&kit, &action).rect()),
                "{lang} {action}"
            );
            assert_eq!(
                kit.query_all_by_role(Role::PasswordInput).count(),
                usize::from(!enabled),
                "{lang} {choice}"
            );
        }
    }
}

/// The window's states. The choices being read; a failed read with «Retry» and nothing
/// to sign; credits short of the fee — «Top up ›», «Next» off; an unclear answer — no call to
/// repeat, «Close» only.
#[test]
fn the_windows_states_offer_only_what_can_be_done() {
    let (_turn, mut kit) = demo_app("give-up-close", "en");
    wait_for(&mut kit, "closing chosen", |k| on(k, "Next") == Some(true));
    // Credits short of the fee.
    show_edited(
        &mut kit,
        2,
        "no credits",
        |app| {
            if let Some(w) = app.snapshot.as_mut().and_then(|s| s.wallet.as_mut()) {
                w.balances.credits = 0;
                w.balances.credits_checked = true;
            }
        },
        |k| has_words(k, "Not enough credits for the fee."),
    );
    assert_eq!(on(&kit, "Top up ›"), Some(true));
    assert_eq!(on(&kit, "Next"), Some(false), "nothing to pay with");
    // The choices being read (N9): only «Cancel», no inactive primary.
    edit_give_up(
        &mut kit,
        |win| win.step = Step::Reading,
        |k| has_words(k, "Asking the network what can be done with the name…"),
    );
    assert!(on(&kit, "Next").is_none());
    assert!(
        on(&kit, "Continue").is_none() && on(&kit, "Free the name").is_none(),
        "no inactive primary while reading"
    );
    assert_eq!(on(&kit, "Cancel"), Some(true));
    // A failed read.
    edit_give_up(
        &mut kit,
        |win| win.step = Step::ReadFailed(evolite_api::CoreError::NotAvailable("down".into())),
        |k| has_words(k, "Nothing was sent or spent."),
    );
    assert_eq!(on(&kit, "Retry"), Some(true));
    assert!(kit.query_all_by_role(Role::PasswordInput).next().is_none());
    // An unclear answer.
    edit_give_up(
        &mut kit,
        |win| {
            win.flow.set_stage(Stage::Answered {
                signed: (),
                result: Err(evolite_api::CoreError::Unclear),
            });
        },
        |k| has_words(k, "Checking whether the write went through…"),
    );
    assert_eq!(on(&kit, "Close"), Some(true));
    assert!(on(&kit, "Retry").is_none() && on(&kit, "Next").is_none());
}

/// P1-A, N10: a failed read has its own heading, the quiet line «Nothing was sent or spent.»
/// and, when the failure carries details, the «Details ›» action; `NotSynced` has none.
#[test]
fn a_failed_read_has_its_heading_line_and_details_only_when_given() {
    let (turn, mut kit) = demo_app("give-up-read-failed", "en");
    wait_for(&mut kit, "read failed", |k| {
        has_words(k, "The name could not be read from the network")
    });
    assert!(has_words(&kit, "Nothing was sent or spent."));
    assert!(
        !has_words(&kit, "The name could not be read from the network the"),
        "the heading and the cause are not glued together"
    );
    assert_eq!(on(&kit, "Details ›"), Some(true));
    edit_give_up(
        &mut kit,
        |win| win.step = Step::ReadFailed(evolite_api::CoreError::NotSynced),
        |k| has_words(k, "The name could not be read from the network"),
    );
    assert!(has_words(&kit, "Nothing was sent or spent."));
    assert!(
        on(&kit, "Details ›").is_none(),
        "NotSynced carries no details"
    );
    drop(kit);
    drop(turn);
    let (_turn, mut kit) = demo_app("give-up-read-failed", "ru");
    wait_for(&mut kit, "read failed in Russian", |k| {
        has_words(k, "Не удалось прочитать имя из сети")
    });
    assert!(has_words(&kit, "Ничего не отправлено и не списано."));
    assert_eq!(
        on(&kit, "Подробнее ›"),
        Some(true),
        "the action uses the catalog word"
    );
}

/// Nit 8: every state of the window has a preset that shows it, on @satoshi-workshop-notes
/// (N9 reading, N10 read failed, N11 not enough credits, N7 done, N8 unclear) and History's
/// lines of a name given up (N12).
#[test]
fn every_state_of_the_window_has_its_preset() {
    let (turn, mut kit) = demo_app("give-up-reading", "en");
    wait_for(&mut kit, "reading", |k| {
        has_words(k, "Asking the network what can be done with the name…")
    });
    assert!(on(&kit, "Continue").is_none() && on(&kit, "Cancel") == Some(true));
    drop(kit);
    drop(turn);
    let (turn, mut kit) = demo_app("give-up-read-failed", "en");
    wait_for(&mut kit, "read failed", |k| {
        has_words(k, "Nothing was sent or spent.") && on(k, "Details ›") == Some(true)
    });
    assert_eq!(on(&kit, "Retry"), Some(true));
    drop(kit);
    drop(turn);
    let (turn, mut kit) = demo_app("give-up-top-up", "en");
    wait_for(&mut kit, "top up", |k| {
        has_words(k, "Not enough credits for the fee.")
    });
    assert_eq!(on(&kit, "Top up ›"), Some(true));
    assert_eq!(on(&kit, "Free the name"), Some(false));
    drop(kit);
    drop(turn);
    let (turn, mut kit) = demo_app("give-up-done", "en");
    wait_for(&mut kit, "done", |k| {
        has_words(k, "Name @satoshi-workshop-notes was freed") && on(k, "Done") == Some(true)
    });
    assert!(on(&kit, "Free the name").is_none());
    drop(kit);
    drop(turn);
    let (turn, mut kit) = demo_app("give-up-unclear", "en");
    wait_for(&mut kit, "unclear", |k| {
        has_words(k, "Checking whether the write went through…")
    });
    assert_eq!(on(&kit, "Close"), Some(true));
    assert!(on(&kit, "Retry").is_none() && on(&kit, "Done").is_none());
    drop(kit);
    drop(turn);
    let (_turn, mut kit) = demo_app("give-up-history", "en");
    wait_for(&mut kit, "history lines", |k| {
        has_words(k, "Name @satoshi-workshop-notes was freed")
            && has_words(k, "Name @old-name was closed for good")
    });
}

/// Should 3: the closing preset on @satoshi says which name becomes the main one; the demo
/// core answers the same choices for the preset's names.
#[test]
fn closing_the_main_name_names_the_next_one() {
    let (_turn, mut kit) = demo_app("give-up-close", "en");
    wait_for(&mut kit, "closing chosen", |k| {
        has_words(k, "The main name will be") && has_words(k, "@satoshi-workshop-notes")
    });
}

/// Should 4: in Arabic, where the «⋯» sits on the other side of the row, the menu stays
/// wholly in the window below its dots at 800 × 440, never at a negative coordinate.
#[test]
fn the_names_menu_stays_in_the_window_in_arabic_at_the_smallest_size() {
    let (_turn, mut kit) = demo_app("identity", "ar");
    kit.set_size(egui::vec2(800.0, 440.0));
    show_edited(
        &mut kit,
        2,
        "the protocol",
        |app| {
            if let Some(s) = app.snapshot.as_mut() {
                s.platform_protocol = Some(15);
            }
        },
        |k| {
            k.query_all_by_role(Role::Button).any(|b| {
                b.accesskit_node()
                    .label()
                    .is_some_and(|l| l.starts_with("@satoshi —"))
            })
        },
    );
    // The «⋯» at the left edge: bring it into the 800 × 440 window first.
    kit.get_by(|n| {
        n.role() == Role::Button && n.label().is_some_and(|l| l.starts_with("@satoshi —"))
    })
    .scroll_to_me();
    kit.run_steps(4);
    let dots_rect = kit
        .get_by(|n| {
            n.role() == Role::Button && n.label().is_some_and(|l| l.starts_with("@satoshi —"))
        })
        .rect();
    assert!(
        kit.ctx.content_rect().contains_rect(dots_rect),
        "the dots in sight: {dots_rect:?}"
    );
    kit.get_by(|n| {
        n.role() == Role::Button && n.label().is_some_and(|l| l.starts_with("@satoshi —"))
    })
    .click();
    wait_for(&mut kit, "the menu in Arabic", |k| {
        ["Copy name", "Give up the name…"]
            .iter()
            .all(|entry| on(k, &crate::i18n::spoken(entry)).is_some())
    });
    let screen = kit.ctx.content_rect();
    for entry in ["Copy name", "Give up the name…"] {
        let label = crate::i18n::spoken(entry);
        let rect = button(&kit, &label).rect();
        assert!(
            screen.contains_rect(rect),
            "«{label}» at {rect:?} is out of {screen:?}"
        );
        assert!(
            rect.top() >= dots_rect.bottom() || rect.bottom() <= dots_rect.top(),
            "«{label}» beside the dots, not over them: {rect:?} / {dots_rect:?}"
        );
    }
}

/// A name in a vote (`--screen names-contested`) has no «⋯», on protocol 15 too.
#[test]
fn a_name_in_a_vote_has_no_menu() {
    let (_turn, mut kit) = demo_app("names-contested", "en");
    on_protocol(&mut kit, 15, |k| has_text(k, "DPNS names"));
    let menus: Vec<String> = kit
        .query_all_by_role(Role::Button)
        .filter_map(|b| b.accesskit_node().label())
        .filter(|l| l.ends_with("— actions"))
        .collect();
    let contested = kit
        .state()
        .snapshot
        .as_ref()
        .and_then(|s| s.wallet.as_ref())
        .and_then(|w| w.identity.as_ref())
        .map(|i| {
            i.names
                .iter()
                .filter(|n| !n.state.owned())
                .map(|n| format!("@{} — actions", n.label))
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    assert!(!contested.is_empty(), "the preset has a name in a vote");
    assert!(
        contested.iter().all(|c| !menus.contains(c)),
        "{menus:?} has one of {contested:?}"
    );
}

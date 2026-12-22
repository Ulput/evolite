//! One more identity — «+ New identity» last in «Work as», why it is off, the form
//! with no name, «Check the new identity», the banner after it, and the DashPay-on-Android line
//! (AC-T9, AC-T10, AC-D1–D11).

use super::*;
use crate::screens::Screen;
use evolite_api::CoreError;

const NEW: &str = "Create a new identity";

/// The button whose name starts with `start`, if on.
fn on_starting(kit: &Kit, start: &str) -> Option<bool> {
    kit.query_all_by_role(Role::Button)
        .find(|b| {
            b.accesskit_node()
                .label()
                .is_some_and(|l| l.starts_with(start))
        })
        .map(|b| !b.accesskit_node().is_disabled())
}

/// AC-T10, AC-D1: «+ New identity» stands with one identity too, named «Create a new identity»
/// for a screen reader, and opens the form called «New identity».
#[test]
fn the_new_identity_pill_stands_with_one_identity_and_opens_the_form() {
    let (_turn, mut kit) = demo_app("identity", "en");
    kit.state_mut().settings.set("advanced", true); // Advanced only
    with_wallet(&mut kit, |w| w.identities.truncate(1));
    assert!(has_text(&kit, "Work as"), "«Work as» with one identity");
    assert_eq!(on_starting(&kit, NEW), Some(true), "«{NEW}» on");
    button(&kit, NEW).click();
    kit.run_steps(3);
    assert_eq!(kit.state().screen, Screen::CreateIdentity);
    assert!(has_text(&kit, "New identity"));
    assert!(has_text(&kit, "1 · Name (optional)"));
}

/// AC-T10, AC-D2 (R-4): with a creation cut short the pill is off and the reason is in words
/// under the row, without hovering.
#[test]
fn the_pill_is_off_with_its_reason_while_a_creation_is_unfinished() {
    let (_turn, mut kit) = demo_app("identity-unfinished", "en");
    kit.state_mut().settings.set("advanced", true); // Advanced only
    kit.run_steps(3);
    assert_eq!(on_starting(&kit, NEW), Some(false), "«{NEW}» off");
    assert!(has_text(
        &kit,
        "Finish creating the identity first: “Continue” is on its card"
    ));
    button(&kit, NEW).click();
    kit.run_steps(3);
    assert_eq!(
        kit.state().screen,
        Screen::Identity,
        "an off pill goes nowhere"
    );
}

/// R-4: while «Create» waits for the core the pill is off too, and says the creation is under
/// way — the snapshot does not show it yet.
#[test]
fn the_pill_is_off_while_a_creation_is_under_way() {
    let (_turn, mut kit) = demo_app("identity", "en");
    kit.state_mut().settings.set("advanced", true); // Advanced only
    kit.run_steps(3);
    assert_eq!(on_starting(&kit, NEW), Some(true), "«{NEW}» on before");
    kit.state_mut().create_identity.set_waiting(true);
    kit.run_steps(2);
    assert_eq!(
        on_starting(&kit, NEW),
        Some(false),
        "«{NEW}» off while creating"
    );
    assert!(has_text(
        &kit,
        "Creating: asset lock, confirmation, identity and name — about a minute. Do not close evolite."
    ));
    kit.state_mut().create_identity.set_waiting(false);
    kit.run_steps(2);
    assert_eq!(
        on_starting(&kit, NEW),
        Some(true),
        "«{NEW}» on once answered"
    );
}

/// R-4 (review): a stopped top-up does not hold a new identity back, and the pill
/// sends nobody to continue it — werner555's stopped 0.5 DASH top-up must not be continued.
#[test]
fn a_stopped_top_up_leaves_the_pill_on() {
    let (_turn, mut kit) = demo_app("identity", "en");
    kit.state_mut().settings.set("advanced", true); // Advanced only
    with_wallet(&mut kit, |w| {
        w.unfinished_top_up = Some(evolite_api::UnfinishedTopUp {
            locked: 50_000_000,
            awaiting_chain_lock: false,
        });
    });
    assert_eq!(on_starting(&kit, NEW), Some(true), "«{NEW}» on");
    assert!(
        !has_text(&kit, "First finish the stopped top-up"),
        "no word of the top-up under the pills"
    );
    button(&kit, NEW).click();
    kit.run_steps(3);
    assert_eq!(kit.state().screen, Screen::CreateIdentity);
}

/// AC-T10: Tab comes to the pills and the arrows go along them to «+ New identity».
#[test]
fn arrows_go_along_work_as_to_the_new_identity() {
    let (_turn, mut kit) = demo_app("identity", "en");
    kit.state_mut().settings.set("advanced", true); // Advanced only
    let first = kit
        .state()
        .snapshot
        .as_ref()
        .and_then(|s| s.wallet.as_ref())
        .map(|w| {
            w.identities
                .iter()
                .map(|i| format!("@{}", i.name.clone().unwrap_or_default()))
                .collect::<Vec<_>>()
        })
        .expect("the demo's identities");
    tab_to(&mut kit, &first[0]);
    for _ in 1..first.len() {
        kit.key_press(Key::ArrowRight);
        kit.run_steps(2);
    }
    assert_eq!(
        focused(&kit).as_deref(),
        Some(first[first.len() - 1].as_str())
    );
    kit.key_press(Key::ArrowRight);
    kit.run_steps(2);
    assert_eq!(focused(&kit).as_deref(), Some(NEW));
}

/// AC-T10, AC-D3, frame 4: an empty name is no mistake — the line says what it means, the name
/// costs nothing, the fourth step is optional, and «Create» is on.
#[test]
fn the_form_without_a_name_says_what_it_means_and_creates() {
    let (_turn, mut kit) = demo_app("create-identity-nameless", "en");
    wait_for(&mut kit, "«Create for …» on", |kit| {
        on_starting(kit, "Create for ") == Some(true)
    });
    assert!(has_text(
        &kit,
        "Without a name nobody finds it by @name or adds it to DashPay contacts. You can add a name later on the Identity screen."
    ));
    assert!(has_text(&kit, "Name registration: no name · 0"));
    assert!(has_text(&kit, "Name, if given"));
    assert!(has_text(&kit, "2 · Top-up"));
    assert!(has_text(&kit, "Pay from"));
    assert!(
        kit.query_all_by_role(Role::RadioButton)
            .any(|r| r.accesskit_node().label().as_deref() == Some("From Core")),
        "«From Core», chosen"
    );
}

/// KICKOFF, review (mutation B9): the first identity needs a name — only the UI
/// holds this rule, the core takes an empty one. With no identity yet an empty name is not
/// «no name»: no line saying what that means, nothing at 0 for the name, «Create» off.
#[test]
fn the_first_identity_needs_a_name() {
    let (_turn, mut kit) = demo_app("create-identity-nameless", "en");
    wait_for(&mut kit, "«Create for …» on", |kit| {
        on_starting(kit, "Create for ") == Some(true)
    });
    with_wallet(&mut kit, |w| {
        w.identity = None;
        w.identities.clear();
    });
    assert!(
        has_text(&kit, "Create an identity on the network"),
        "the first one's title"
    );
    assert!(!has_text(
        &kit,
        "Without a name nobody finds it by @name or adds it to DashPay contacts. You can add a name later on the Identity screen."
    ));
    assert!(!has_text(&kit, "Name registration: no name · 0"));
    assert_eq!(
        on_starting(&kit, "Create for "),
        Some(false),
        "«Create» off"
    );
}

/// The last step of «What happens» names only the username in the field. Clearing it
/// restores the required step for the first identity and the optional one for another.
#[test]
fn the_name_step_follows_typing_and_clearing_on_both_forms() {
    const USERNAME: &str = "orbit-2048";
    let mut failures = Vec::new();
    for (lang, name, optional, written, skipped) in [
        (
            "en",
            "Name",
            "Name, if given",
            "written to DPNS",
            "without a name this step is skipped",
        ),
        (
            "ru",
            "Имя",
            "Имя — если указано",
            "запишется в DPNS",
            "без имени этот шаг пропускается",
        ),
    ] {
        let named = format!("{name} @{USERNAME}");
        for (preset, path) in [
            ("create-identity-pool", "2 · From the pool"),
            ("create-identity-nameless", "2 · Top-up"),
        ] {
            let (_turn, mut kit) = demo_app(preset, lang);
            for first in [false, true] {
                let mut check = |kit: &mut Kit, state: &str, expected: (&str, &str)| {
                    with_wallet(kit, |w| {
                        if first {
                            w.identity = None;
                            w.identities.clear();
                        }
                    });
                    assert!(has_text(kit, &crate::i18n::t(path)), "{preset} in {lang}");
                    // The title and detail are consecutive labels in the same numbered step.
                    let labels: Vec<_> = kit
                        .query_all_by_role(Role::Label)
                        .filter_map(|n| n.accesskit_node().value())
                        .collect();
                    let steps: Vec<_> = labels
                        .windows(2)
                        .filter(|pair| pair[1] == written || pair[1] == skipped)
                        .map(|pair| (pair[0].as_str(), pair[1].as_str()))
                        .collect();
                    if steps != [expected] {
                        failures.push(format!("{lang} {preset} first={first} {state}: {steps:?}, expected {expected:?}"));
                    }
                };
                let empty = if first {
                    (name, written)
                } else {
                    (optional, skipped)
                };
                check(&mut kit, "empty", empty);
                kit.query_all_by_role(Role::TextInput)
                    .min_by(|a, b| a.rect().top().total_cmp(&b.rect().top()))
                    .expect("the username field")
                    .click();
                kit.run_steps(2);
                kit.query_by(|n| n.is_focused())
                    .expect("the focused field")
                    .type_text(USERNAME);
                check(&mut kit, "typed", (&named, written));
                for _ in USERNAME.chars() {
                    kit.key_press(Key::Backspace);
                }
                check(&mut kit, "cleared", empty);
            }
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// Without a name the form asks for what the core will take. At testnet's
/// prices 0.0015 DASH is enough with a name (at least 135 000 duffs) and too little without one
/// (200 000): the hint says the nameless least and «Create» is off.
#[test]
fn a_nameless_identity_asks_for_its_own_least_top_up() {
    let (_turn, mut kit) = demo_app("create-identity-nameless", "en");
    wait_for(&mut kit, "«Create for …» on", |kit| {
        on_starting(kit, "Create for ") == Some(true)
    });
    show_edited(
        &mut kit,
        1,
        "the fees kept",
        |app| {
            app.create_identity.amount = "0.0006".to_owned();
            if let Some(w) = app.snapshot.as_mut().and_then(|s| s.wallet.as_mut()) {
                w.fees.name_regular = 65_000;
                w.fees.identity_create = 175_000;
                w.fees.identity_lock_min = 241_000;
            }
        },
        |_| true,
    );
    assert!(has_text(
        &kit,
        &format!(
            "At least {} — Dash Platform takes no smaller asset lock",
            crate::format::amount(66_000)
        )
    ));
    assert_eq!(
        on_starting(&kit, "Create for "),
        Some(false),
        "«Create» off"
    );
}

/// The form says the amount becomes credits whole and the fees go on top; every fee
/// (the name, the creation, the Core fee) is on a row of its own, as an estimate.
#[test]
fn the_form_says_fees_are_on_top_of_the_amount() {
    let (_turn, mut kit) = demo_app("create-identity", "en");
    wait_for(&mut kit, "«Create for …» on", |kit| {
        on_starting(kit, "Create for ") == Some(true)
    });
    let fees = kit
        .state()
        .snapshot
        .as_ref()
        .and_then(|s| s.wallet.as_ref())
        .map(|w| w.fees.clone())
        .expect("fees");
    let lock = fees.identity_lock_for(30_000_000, true);
    let core_fee = fees.core_payment_for(lock);
    for fee in [fees.name_on_top(), fees.identity_create, core_fee] {
        assert!(shows(&kit, &format!("≈ {}", crate::format::amount(fee))));
    }
    assert!(shows(&kit, "This amount becomes credits in full"));
    // A cheap last name: the row and the lock keep the name's margin. The demo core's own
    // snapshot may come first, so the fees are set again until they show.
    let margin = format!("≈ {}", crate::format::amount(90_000));
    let shown = (0..50).any(|_| {
        with_wallet(&mut kit, |w| w.fees.name_regular = 65_000);
        shows(&kit, &margin)
    });
    assert!(shown, "the name's row keeps its margin");
    with_wallet(&mut kit, |w| w.fees.name_regular = fees.name_regular);
    let total = lock + core_fee;
    assert_eq!(
        on_starting(
            &kit,
            &format!("Create for ≈ {}", crate::format::amount(total))
        ),
        Some(true),
        "the button says all that leaves Core"
    );
}

/// A top-up from Core: the amount reaches the identity whole, so Platform's fee is on
/// its own row and in the total from Core; «Max» leaves it, and an amount that does not leave
/// it is more than there is.
#[test]
fn a_top_up_shows_platforms_fee_on_top() {
    let (_turn, mut kit) = demo_app("top-up", "en");
    wait_for(&mut kit, "the top-up form", |kit| {
        kit.state().identity.top_up.is_some() && shows(kit, "Platform fee")
    });
    let wallet = kit
        .state()
        .snapshot
        .as_ref()
        .and_then(|s| s.wallet.clone())
        .expect("wallet");
    let fees = wallet.fees.clone();
    let on_top = fees.top_up_on_top();
    let core_fee = fees.core_payment;
    let amount = crate::format::parse_amount(&kit.state().identity.top_up.as_ref().unwrap().amount)
        .expect("the suggested amount");
    assert!(shows(
        &kit,
        &format!("Platform fee: ≈ {}", crate::format::amount(on_top))
    ));
    assert!(shows(
        &kit,
        &format!(
            "Total from Core: ≈ {}",
            crate::format::amount(amount + on_top + core_fee)
        )
    ));
    kit.query_by_label("Max").expect("«Max»").click();
    kit.run_steps(3);
    let max = crate::format::parse_amount(&kit.state().identity.top_up.as_ref().unwrap().amount)
        .expect("«Max» puts an amount in");
    assert_eq!(
        max,
        wallet.balances.core - core_fee - on_top,
        "«Max» leaves the fee"
    );
    assert!(!has_text(&kit, "More than there is on Core"));
    // At Platform's least lock the button is on; one duff less, the
    // minimum is said and the button off.
    let hint = format!(
        "At least {} — Dash Platform takes no smaller asset lock",
        crate::format::amount(fees.top_up_amount_least())
    );
    let topped = |kit: &Kit| on_starting(kit, "Top up by ");
    kit.state_mut().identity.top_up.as_mut().unwrap().amount =
        crate::format::input_text(fees.top_up_amount_least());
    kit.run_steps(3);
    assert!(!has_text(&kit, &hint), "the least amount: no hint");
    assert_eq!(topped(&kit), Some(true), "the least amount: on");
    kit.state_mut().identity.top_up.as_mut().unwrap().amount =
        crate::format::input_text(fees.top_up_amount_least() - 1);
    kit.run_steps(3);
    assert!(has_text(&kit, &hint), "one duff less: the hint");
    assert_eq!(topped(&kit), Some(false), "one duff less: off");
    let over = crate::format::input_text(wallet.balances.core - core_fee);
    kit.state_mut().identity.top_up.as_mut().unwrap().amount = over;
    kit.run_steps(3);
    assert!(
        has_text(&kit, "More than there is on Core"),
        "less the fee on top"
    );
}

/// AC-D7 (frame 7),: «Check the new identity» lists the amount into credits, exactly,
/// every fee on its own row as an estimate, and the total from Core: the amount and the fees.
#[test]
fn the_review_lists_what_is_locked_and_its_total() {
    let (_turn, mut kit) = demo_app("create-identity-confirm", "en");
    wait_for(&mut kit, "«Sign and create» on", |kit| {
        on_starting(kit, "Sign and create") == Some(true)
    });
    let fees = kit
        .state()
        .snapshot
        .as_ref()
        .and_then(|s| s.wallet.as_ref())
        .map(|w| w.fees.clone())
        .expect("fees");
    let lock = fees.identity_lock_for(30_000_000, true);
    let core_fee = fees.core_payment_for(lock);
    let total = lock + core_fee;
    assert!(has_text(&kit, "Check the new identity"));
    assert!(shows(
        &kit,
        &format!("Into credits: {}", crate::format::amount(30_000_000))
    ));
    // The name's and the creation's rows, the review's: the form's say the same, so counted.
    for fee in [fees.name_on_top(), fees.identity_create, core_fee] {
        let text = format!("≈ {}", crate::format::amount(fee));
        let rows = kit
            .query_all_by(|n| {
                n.label().is_some_and(|l| l.contains(&text))
                    || n.value().is_some_and(|v| v.contains(&text))
            })
            .count();
        assert!(rows >= 2, "{text}: the form and the review, {rows} found");
    }
    assert!(shows(
        &kit,
        &format!("Total from Core: ≈ {}", crate::format::amount(total))
    ));
    assert!(shows(&kit, &crate::format::amount(total)), "the total");
    assert!(shows(&kit, "@evolite-2026"));
}

/// The name refused for lack of credits, the identity made, says what to do: the
/// credits are short, and it can be finished after a top-up; a lock still waiting does not.
#[test]
fn a_name_short_of_credits_says_to_top_up_and_continue() {
    let (_turn, mut kit) = demo_app("create-identity", "en");
    let text = "Not enough credits for the name. Top up this identity on the Identity screen, then press Continue.";
    let set = |kit: &mut Kit, locked| {
        show_edited(
            kit,
            3,
            "the name refused",
            |app| {
                app.create_identity.result = Some(Err(CoreError::NotEnough));
                if let Some(w) = app.snapshot.as_mut().and_then(|s| s.wallet.as_mut()) {
                    w.unfinished_identity = Some(evolite_api::UnfinishedIdentity {
                        locked,
                        name: Some("satoshi-2026".into()),
                        identity: None,
                    });
                }
            },
            |_| true,
        );
    };
    set(&mut kit, None);
    assert!(has_text(&kit, text), "no lock waiting: the credits ran out");
    set(&mut kit, Some(241_000));
    assert!(!has_text(&kit, text), "a lock waiting: not this");
}

/// After a failed name the chosen identity is still the old one, and a
/// top-up goes to the chosen one: «Top up» on the card chooses the new one and opens the form.
#[test]
fn a_name_short_of_credits_tops_up_the_new_identity() {
    let (_turn, mut kit) = demo_app("create-identity", "en");
    let new_id = kit
        .state()
        .snapshot
        .as_ref()
        .and_then(|s| s.wallet.as_ref())
        .and_then(|w| {
            let current = w.identity.as_ref()?.id.clone();
            w.identities
                .iter()
                .find(|i| i.id != current)
                .map(|i| i.id.clone())
        })
        .expect("a second identity in the demo");
    let id = new_id.clone();
    let set = move |kit: &mut Kit| {
        kit.state_mut().create_identity.result = Some(Err(CoreError::NotEnough));
        with_wallet(kit, |w| {
            w.unfinished_identity = Some(evolite_api::UnfinishedIdentity {
                locked: None,
                name: Some("satoshi-2026".into()),
                identity: Some(id.clone()),
            });
        });
    };
    set(&mut kit);
    let clicked = (0..20).any(|_| {
        set(&mut kit);
        kit.query_all_by_role(Role::Button)
            .find(|b| b.accesskit_node().label().is_some_and(|l| l == "Top up"))
            .map(|b| b.click())
            .is_some()
    });
    assert!(clicked, "«Top up» on the card");
    wait_for(
        &mut kit,
        "the new identity chosen and the form open",
        |kit| {
            kit.state().screen == Screen::Identity
                && kit.state().identity.top_up.is_some()
                && kit
                    .state()
                    .snapshot
                    .as_ref()
                    .and_then(|s| s.wallet.as_ref())
                    .and_then(|w| w.identity.as_ref())
                    .is_some_and(|i| i.id == new_id)
        },
    );
}

/// AC-T10, AC-D4, AC-D5, AC-T9 (analyst-44): created without a name, the new identity is the
/// chosen one on Identity with its banner, the DashPay-on-Android line (its slot is not 0), and
/// «×» closes the banner.
#[test]
fn a_new_identity_is_shown_with_its_banner_which_closes() {
    let (_turn, mut kit) = demo_app("create-identity-nameless", "en");
    wait_for(&mut kit, "«Create for …» on", |kit| {
        on_starting(kit, "Create for ") == Some(true)
    });
    // Two more lines on the form; the button is below the fold of the default window.
    kit.set_size(egui::vec2(1024.0, 1000.0));
    kit.run_steps(2);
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
    button(&kit, "Sign and create").click();
    wait_for(&mut kit, "Identity with the banner", |kit| {
        kit.state().screen == Screen::Identity && has_text(kit, "Identity created")
    });
    assert!(
        shows(&kit, "(no name)"),
        "the banner names it by its short id"
    );
    assert!(has_text(
        &kit,
        "DashPay on Android shows only the first identity of this phrase: this one is not visible there."
    ));
    assert!(has_text(
        &kit,
        "No names yet. With a name the identity can be found by @name and added to contacts."
    ));
    button(&kit, "Close").click();
    kit.run_steps(3);
    assert!(!has_text(&kit, "Identity created"));
}

/// R-9 (AC-T9): the DashPay-on-Android line only on an identity that is not slot 0.
#[test]
fn the_dashpay_android_line_is_only_off_slot_zero() {
    let line = "DashPay on Android shows only the first identity of this phrase: this one is not visible there.";
    let (_turn, mut kit) = demo_app("identity", "en");
    with_wallet(&mut kit, |w| {
        if let Some(i) = w.identity.as_mut() {
            i.slot = 0;
        }
    });
    assert!(!has_text(&kit, line), "slot 0");
    with_wallet(&mut kit, |w| {
        if let Some(i) = w.identity.as_mut() {
            i.slot = 1;
        }
    });
    assert!(has_text(&kit, line), "slot 1");
}

/// AC-D8 (frames 9 and 10): too little on Core says both sums in place of the InstantSend hint;
/// Core not checked now says it is being checked — and «Create» is off in both.
#[test]
fn too_little_or_unchecked_core_keeps_create_off() {
    let (_turn, mut kit) = demo_app("create-identity-short", "en");
    wait_for(&mut kit, "«At least ≈ … is needed»", |kit| {
        shows(kit, "is needed, Core has")
    });
    assert_eq!(on_starting(&kit, "Create for "), Some(false));
    drop(kit);
    drop(_turn);
    let (_turn, mut kit) = demo_app("create-identity-unchecked", "en");
    wait_for(&mut kit, "«still being checked»", |kit| {
        has_text(
            kit,
            "The Core balance is still being checked: you can create an identity once the sync is done.",
        )
    });
    assert_eq!(on_starting(&kit, "Create for "), Some(false));
}

/// Frame 8 (AC-D9): while the core creates, its steps stand over the form; «Hide» closes the
/// window only — the creation still waits, and «What happens» beside the form goes on.
#[test]
fn the_steps_stand_over_the_form_while_creating_and_hide() {
    let (_turn, mut kit) = demo_app("create-identity-nameless", "en");
    kit.run_steps(3);
    assert!(
        !has_text(&kit, "Identity creation"),
        "no steps before «Create»"
    );
    kit.state_mut().create_identity.set_waiting(true);
    kit.state_mut().create_identity.step = Some(2);
    kit.run_steps(3);
    assert!(has_text(&kit, "Identity creation"), "the steps' window");
    button(&kit, "Hide").click();
    kit.run_steps(3);
    assert!(!has_text(&kit, "Identity creation"), "hidden");
    assert!(
        kit.state().create_identity.waiting(),
        "the creation goes on"
    );
    assert!(has_text(&kit, "What happens"));
}

/// The designer's presets of an interrupted operation: `identity-empty-unfinished` is Identity
/// with no identity and a creation stopped after its Core lock; `shield-unfinished` is «Private
/// pool» with a move from Core that Platform has not taken yet.
#[test]
fn the_presets_of_an_interrupted_creation_and_pool_move_show_them() {
    let wallet = |kit: &Kit| kit.state().snapshot.as_ref().and_then(|s| s.wallet.clone());
    let (turn, mut kit) = demo_app("identity-empty-unfinished", "en");
    wait_for(&mut kit, "the creation stopped", |kit| {
        wallet(kit).is_some_and(|w| w.unfinished_identity.is_some())
    });
    kit.run_steps(3);
    let w = wallet(&kit).expect("a wallet");
    assert_eq!(kit.state().screen, Screen::Identity);
    assert!(
        w.identity.is_none() && w.identities.is_empty(),
        "no identity"
    );
    assert_eq!(w.identity_search, evolite_api::IdentitySearch::Done);
    assert!(has_words(&kit, "Continue creating"));
    let stopped = w.unfinished_identity.expect("the creation");
    assert_eq!(stopped.locked, Some(31_000_000));
    assert_eq!((stopped.identity, stopped.name), (None, None));
    drop(kit);
    drop(turn);

    let (turn, mut kit) = demo_app("create-identity-unfinished", "en");
    wait_for(&mut kit, "the creation form", |kit| {
        has_words(kit, "Making the identity stopped")
    });
    assert_eq!(kit.state().screen, Screen::CreateIdentity);
    drop(kit);
    drop(turn);

    let (_turn, mut kit) = demo_app("shield-unfinished", "en");
    wait_for(&mut kit, "the move stopped", |kit| {
        wallet(kit).is_some_and(|w| w.pool.unfinished_shield.is_some())
    });
    kit.run_steps(3);
    assert_eq!(kit.state().screen, Screen::Shielded);
    assert!(has_words(&kit, "A stopped shielding"));
    assert_eq!(
        wallet(&kit).expect("a wallet").pool.unfinished_shield,
        Some(30_000_000)
    );
}

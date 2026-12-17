//! The pause after too many wrong passwords on the unlock screen and in
//! "Open "…"" — the warning before it, the plate and the disabled button in it, the line after.

use super::*;
use crate::screens::Screen;

fn open_enabled(kit: &Kit, english: &str) -> Option<bool> {
    let name = crate::i18n::spoken(english);
    kit.query_all_by_role(Role::Button)
        .find(|n| n.accesskit_node().label().as_deref() == Some(name.as_str()))
        .map(|n| !n.accesskit_node().is_disabled())
}

fn wrong_tries(kit: &Kit) -> u32 {
    kit.state()
        .snapshot
        .as_ref()
        .and_then(|s| s.wallets.iter().find(|w| w.open))
        .map_or(0, |w| w.wrong_tries)
}

/// Types `password` into the focused password field and presses Enter.
fn type_and_enter(kit: &mut Kit, password: &str) {
    let field = kit
        .query_all_by_role(Role::PasswordInput)
        .next()
        .expect("the password field");
    assert!(
        field.accesskit_node().is_focused(),
        "the field takes the typing"
    );
    field.type_text(password);
    kit.run_steps(2);
    enter(kit);
}

/// The polite live region of the pause: what a screen reader says once.
fn spoken_pause(kit: &Kit) -> Option<String> {
    kit.query_all_by_role(Role::Status)
        .find_map(|n| n.accesskit_node().label())
}

/// AC-A1, A2, D1, D2, A13: wrong passwords on «Welcome back» — a warning after the 3rd and 4th,
/// the plate after the 5th; then the button is off, Enter sends nothing, the typing stays.
#[test]
fn the_fifth_wrong_password_pauses_the_unlock_screen() {
    let (_turn, mut kit) = demo_app("unlock", "en");
    wait_for(&mut kit, "«Welcome back»", |kit| {
        kit.state().screen == Screen::Unlock && has_text(kit, "Welcome back")
    });
    kit.run_steps(2);
    for n in 1..=5 {
        type_and_enter(&mut kit, evolite_core::DEMO_WRONG_PASSWORD);
        wait_for(&mut kit, "the answer", |kit| {
            !kit.state().unlock.waiting && wrong_tries(kit) == n
        });
        kit.run_steps(2);
        let warned = |k: &Kit, left: &str| {
            has_text(
                k,
                &format!("{left} before a pause. Check the keyboard layout and Caps Lock."),
            )
        };
        match n {
            1 | 2 => assert!(has_text(&kit, "Wrong password") && !warned(&kit, "2 attempts left")),
            3 => assert!(has_text(&kit, "Wrong password") && warned(&kit, "2 attempts left")),
            4 => assert!(has_text(&kit, "Wrong password") && warned(&kit, "1 attempt left")),
            _ => {}
        }
        assert_eq!(spoken_pause(&kit).is_some(), n == 5, "try {n}");
    }
    assert!(has_text(&kit, "Too many wrong passwords"));
    assert!(!has_text(&kit, "Wrong password"), "the plate in its place");
    assert!(
        has_text(&kit, "You can try again in 0:30.")
            || has_text(&kit, "You can try again in 0:29.")
    );
    let said = spoken_pause(&kit).unwrap();
    assert!(
        said.starts_with("Too many wrong passwords You can try again in 0:"),
        "{said}"
    );
    // The typing stays; neither the button nor Enter sends it.
    type_and_enter(&mut kit, "typed in the pause");
    kit.run_steps(3);
    assert_eq!(open_enabled(&kit, "Open the wallet"), Some(false));
    assert!(!kit.state().unlock.waiting, "nothing went to the core");
    assert_eq!(
        kit.state().unlock.password.expose(String::clone),
        "typed in the pause"
    );
    // The links stay (AC-A8).
    assert!(has_text(&kit, "Forgot the password? · Another wallet"));
    // The pause over (its end moved to now): the plate goes, «Wrong password» does not come
    // back, the next step is named, and the typing can go (AC-D5).
    show_edited(
        &mut kit,
        3,
        "the pause over",
        |app| {
            if let Some(s) = app.snapshot.as_mut() {
                s.wallets.iter_mut().for_each(|w| w.wait_until = None);
            }
        },
        |_| true,
    );
    assert!(!has_text(&kit, "Too many wrong passwords"));
    assert!(!has_text(&kit, "Wrong password"));
    assert!(has_text(
        &kit,
        "You can try again. If the password is wrong again, the next pause is 1 min."
    ));
    assert_eq!(open_enabled(&kit, "Open the wallet"), Some(true));
}

/// AC-D5: the pause over — no plate, the button on, and what the next wrong password costs.
#[test]
fn after_the_pause_the_next_one_is_named() {
    let (_turn, mut kit) = demo_app("unlock-wait-end", "en");
    wait_for(&mut kit, "the line after the pause", |kit| {
        has_text(
            kit,
            "You can try again. If the password is wrong again, the next pause is 1 min.",
        )
    });
    assert!(!has_text(&kit, "Too many wrong passwords"));
    assert_eq!(open_enabled(&kit, "Open the wallet"), Some(true));
}

/// In German the whole line is on screen with «1 Min.», no second point, in the window.
#[test]
fn german_says_the_next_pause_with_one_point_and_in_full() {
    let (_turn, mut kit) = demo_app("unlock-wait-end", "de");
    let end = "dauert die nächste Pause 1 Min.";
    wait_for(&mut kit, "the line after the pause", |kit| {
        has_words(kit, end)
    });
    let line = kit
        .query_all(By::new().role(Role::Label))
        .find(|n| n.value().is_some_and(|v| v.ends_with(end)))
        .expect("a line ending with «1 Min.»");
    assert!(
        kit.ctx.content_rect().contains_rect(line.rect()),
        "the whole line in the window: {:?}",
        line.rect()
    );
}

/// AC-A6, D3: «Savings» chosen in a pause has the plate and «Open» off; «Main», chosen, has
/// none and opens with its password.
#[test]
fn another_wallet_in_the_list_has_no_pause() {
    let (_turn, mut kit) = demo_app("wallet-unlock-wait", "en");
    wait_for(&mut kit, "the plate of «Savings»", |kit| {
        has_text(kit, "You can try again in 4:12.")
    });
    assert_eq!(open_enabled(&kit, "Open"), Some(false));
    kit.get_by_role_and_label(Role::RadioButton, "Main").click();
    kit.run_steps(3);
    assert!(!has_text(&kit, "Too many wrong passwords"));
    assert!(spoken_pause(&kit).is_none());
    type_and_enter(&mut kit, "main-wallet-26");
    wait_for(&mut kit, "«Main» open", |kit| {
        !kit.state().unlock.waiting && kit.state().unlock.error.is_none()
    });
}

/// AC-A7, D4: «Open "Savings"» in its pause — the plate instead of the catching-up note,
/// «Open» off, «Cancel» on; the open wallet stays.
#[test]
fn open_another_wallet_in_its_pause() {
    let (_turn, mut kit) = demo_app("wallet-switch-wait", "en");
    wait_for(&mut kit, "the dialog's plate", |kit| {
        has_text(kit, "You can try again in 4:12.")
    });
    assert!(!has_text(
        &kit,
        "After opening, about a minute to catch up: new blocks since it was last open."
    ));
    assert_eq!(open_enabled(&kit, "Open"), Some(false));
    assert_eq!(open_enabled(&kit, "Cancel"), Some(true));
    assert_eq!(kit.state().screen, Screen::Overview);
}

/// AC-D7: in Arabic the countdown reads 0:45, not 45:0.
#[test]
fn the_countdown_reads_left_to_right_in_arabic() {
    let (_turn, mut kit) = demo_app("unlock-wait", "ar");
    wait_for(&mut kit, "the plate", |kit| spoken_pause(kit).is_some());
    let shown = kit
        .query_all(By::new().role(Role::Label))
        .filter_map(|n| n.accesskit_node().value())
        .find(|v| v.contains("45"))
        .expect("the countdown line");
    assert!(shown.contains("0:45") && !shown.contains("45:0"), "{shown}");
}

/// (QA, dev-046292ed): a password refused in a pause in «Show the phrase» says the
/// pause and its countdown, as the unlock does, not «It did not work». One app per test, held
/// with its turn to the end (the kit drops before the turn): a second app in one test let the
/// turn go while the first was still alive.
#[test]
fn show_the_phrase_says_the_pause() {
    let (_turn, mut kit) = demo_app("phrase", "en");
    // The turn waits behind the suite's other apps; take the pause's end once the app is ours,
    // or a slow run lets it run out before the refusal is put in. Same in the next test.
    let until = chrono::Utc::now().timestamp() + 30;
    kit.state_mut()
        .settings
        .on_revealed(Err(evolite_api::CoreError::TooManyTries { until }));
    wait_for(&mut kit, "the pause's plate", |kit| {
        has_text(kit, "Too many wrong passwords")
    });
    assert!(has_words(&kit, "You can try again in 0:"));
    assert!(!has_words(&kit, "It did not work"));
}

/// The same in «Check the phrase», not «The vault did not open».
#[test]
fn check_the_phrase_says_the_pause() {
    let (_turn, mut kit) = demo_app("check-phrase", "en");
    // The preset asks the core on opening: its answer first, or it would come after the refusal
    // put in and take its place (the race the batch's run showed).
    wait_for(&mut kit, "the core's questions", |kit| {
        kit.state()
            .settings
            .check
            .as_ref()
            .is_some_and(|f| f.questions.is_some() && !f.waiting)
    });
    // The answer refuses the password step, before the words.
    if let Some(form) = kit.state_mut().settings.check.as_mut() {
        form.questions = None;
    }
    let until = chrono::Utc::now().timestamp() + 30;
    kit.state_mut()
        .settings
        .on_phrase_questions(&Err(evolite_api::CoreError::TooManyTries { until }));
    wait_for(&mut kit, "the pause's plate", |kit| {
        has_text(kit, "Too many wrong passwords")
    });
    assert!(has_words(&kit, "You can try again in 0:"));
    assert!(!has_text(&kit, "The vault did not open"));
}

/// Whether the last button named `english` (a dialog's, over its screen's) is enabled.
fn last_enabled(kit: &Kit, english: &str) -> Option<bool> {
    let name = crate::i18n::spoken(english);
    kit.query_all_by_role(Role::Button)
        .rfind(|n| n.accesskit_node().label().as_deref() == Some(name.as_str()))
        .map(|n| !n.accesskit_node().is_disabled())
}

/// B (AC-T3): the payment's last look in the wallet's pause — the plate with its
/// countdown under the password, «Sign and send» disabled even with a password typed; the pause
/// over, the plate goes and the button may sign.
#[test]
fn the_payments_password_waits_out_the_pause() {
    let (_turn, mut kit) = demo_app("send-confirm-wait", "en");
    wait_for(&mut kit, "the pause's plate", |kit| {
        has_text(kit, "Too many wrong passwords")
    });
    assert!(has_words(&kit, "You can try again in 0:"));
    kit.state_mut().send.password = crate::secret::Secret::new("main-wallet-26".into());
    kit.run_steps(2);
    assert_eq!(last_enabled(&kit, "Sign and send"), Some(false), "paused");
    kit.state_mut().end_pause_preset();
    wait_for(&mut kit, "the pause over", |kit| {
        !has_text(kit, "Too many wrong passwords")
    });
    wait_for(&mut kit, "the button back", |kit| {
        last_enabled(kit, "Sign and send") == Some(true)
    });
}

/// B (AC-T3): «Change password» in the wallet's pause — the plate in place of the
/// error, the button disabled with everything typed; the pause over, it may go.
#[test]
fn changing_the_password_waits_out_the_pause() {
    let (_turn, mut kit) = demo_app("change-password-wait", "en");
    if let Some(change) = kit.state_mut().settings.change.as_mut() {
        change.old = crate::secret::Secret::new("main-wallet-26".into());
        change.new = crate::secret::Secret::new("Another-wallet-27!".into());
        change.repeat = crate::secret::Secret::new("Another-wallet-27!".into());
    }
    wait_for(&mut kit, "the pause's plate", |kit| {
        has_text(kit, "Too many wrong passwords")
    });
    assert!(has_words(&kit, "You can try again in 0:"));
    assert_eq!(last_enabled(&kit, "Change password"), Some(false), "paused");
    kit.state_mut().end_pause_preset();
    wait_for(&mut kit, "the pause over", |kit| {
        !has_text(kit, "Too many wrong passwords")
    });
    wait_for(&mut kit, "the button back", |kit| {
        last_enabled(kit, "Change password") == Some(true)
    });
}

/// B QA (b): «Change password» warns after the 3rd and 4th wrong password, as the
/// unlock screen does.
#[test]
fn changing_the_password_warns_before_the_pause() {
    let (_turn, mut kit) = demo_app("change-password", "en");
    let warning = crate::screens::pause::warning(3).expect("a warning after the 3rd");
    // The open wallet at its 3rd wrong password, as the core would send it.
    show_edited(
        &mut kit,
        3,
        "the warning after the 3rd wrong password",
        |app| {
            if let Some(s) = app.snapshot.as_mut()
                && let Some(w) = s.wallets.iter_mut().find(|w| w.open)
            {
                w.wrong_tries = 3;
            }
        },
        |kit| has_words(kit, &warning),
    );
}

/// V (the analyst): turning the large-spend threshold off says so in its dialog —
/// not the words of a higher threshold.
#[test]
fn turning_the_threshold_off_says_no_spend_asks_the_tick() {
    let (_turn, mut kit) = demo_app("security", "en");
    kit.state_mut().settings.large_weaker = Some((None, Default::default()));
    kit.run_steps(3);
    assert!(has_words(&kit, "Then no spend will ask for the tick"));
    assert!(!has_words(
        &kit,
        "Then more spends will go without the tick"
    ));
    kit.state_mut().settings.large_weaker = Some((Some(1_000_000_000), Default::default()));
    kit.run_steps(3);
    assert!(has_words(&kit, "Then more spends will go without the tick"));
}

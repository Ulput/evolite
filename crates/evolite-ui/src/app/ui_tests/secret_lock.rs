//! A password typed into any form goes with the lock: each form is filled, the wallet locked, and
//! what was typed is gone — the form closed or its field empty. The guard of `secret.rs` proves
//! every secret is reachable from the lock's list; these prove the list really wipes it.

use super::*;
use crate::screens::Screen;
use crate::secret::Secret;

fn a_password() -> Secret<String> {
    Secret::new("main-wallet-26".into())
}

/// Opens `preset`, fills a form with `fill`, locks, and hands the app to `check` after the lock.
fn lock_after(preset: &str, fill: impl FnOnce(&mut App), check: impl FnOnce(&App)) {
    let (_turn, mut kit) = demo_app(preset, "en");
    kit.run_steps(3);
    fill(kit.state_mut());
    kit.run_steps(2);
    kit.state_mut().core.send(evolite_api::Command::Lock);
    wait_for(&mut kit, "the unlock screen", |kit| {
        kit.state().screen == Screen::Unlock
    });
    kit.run_steps(2);
    check(kit.state());
}

/// The payment's password on Send, on «Several recipients» and on «From mixed» — one field.
/// `send-many` itself is a training preset now: the mock opens the review of several
/// recipients as `send-many-confirm`.
#[test]
fn a_lock_wipes_the_payments_password() {
    for preset in ["send", "send-many-confirm", "send-mixed"] {
        lock_after(
            preset,
            |app| app.send.password = a_password(),
            |app| assert!(app.send.password.is_empty(), "{preset}"),
        );
    }
}

#[test]
fn a_lock_closes_the_deletion_with_its_password() {
    lock_after(
        "overview",
        |app| app.settings.delete = Some(crate::screens::delete_wallet::DeleteForm::forgot()),
        |app| assert!(app.settings.delete.is_none()),
    );
}

#[test]
fn a_lock_wipes_the_account_keys_password() {
    lock_after(
        "overview",
        |app| {
            app.settings.xpub_dialog = true;
            app.settings.xpub_password = a_password();
        },
        |app| {
            assert!(app.settings.xpub_password.is_empty());
            assert!(!app.settings.xpub_dialog, "the window closed");
        },
    );
}

#[test]
fn a_lock_wipes_the_phrase_dialogs_passwords() {
    lock_after(
        "overview",
        |app| {
            app.settings.phrase_dialog = true;
            app.settings.password = a_password();
            app.settings.check = Some(crate::screens::settings::PhraseCheckForm {
                password: a_password(),
                passphrase: a_password(),
                ..Default::default()
            });
        },
        |app| {
            assert!(app.settings.password.is_empty(), "«Show the phrase»");
            assert!(!app.settings.phrase_dialog);
            assert!(app.settings.check.is_none(), "«Check the phrase»");
        },
    );
}

#[test]
fn a_lock_closes_the_private_key_window() {
    lock_after(
        "identity-key-shown",
        |app| {
            let reveal = app.identity_keys.reveal.as_mut().expect("the key's window");
            reveal.password = a_password();
        },
        |app| assert!(app.identity_keys.reveal.is_none()),
    );
}

#[test]
fn a_lock_wipes_the_weaker_checks_and_each_sends_password() {
    lock_after(
        "overview",
        |app| {
            app.settings.large_weaker = Some((None, Default::default()));
            app.settings.each_off = Some(Default::default());
        },
        |app| {
            assert!(app.settings.large_weaker.is_none());
            assert!(app.settings.each_off.is_none());
        },
    );
}

/// The lock closes the message window through the screen states, and its password goes with it.
#[test]
fn a_lock_closes_the_message_window_and_its_state() {
    let (_turn, mut kit) = demo_app("overview", "en");
    kit.run_steps(3);
    let message = &mut kit.state_mut().message;
    message.open(crate::screens::message::Tab::Sign, "yAddress");
    message.type_in(
        crate::screens::message::Tab::Sign,
        (None, Some("hello"), Some("main-wallet-26")),
    );
    assert!(kit.state().message.is_open());
    kit.state_mut().core.send(evolite_api::Command::Lock);
    wait_for(&mut kit, "the unlock screen", |kit| {
        kit.state().screen == Screen::Unlock
    });
    kit.run_steps(2);
    assert!(
        !kit.state().message.is_open(),
        "the window and its state gone"
    );
}

/// The password of a Platform window's spend (the identity's top-up, the Platform address's
/// funding) goes with the lock too — not only Send's.
#[test]
fn a_lock_wipes_a_platform_windows_spend_password() {
    lock_after(
        "top-up",
        |app| {
            app.identity.top_up_flow.password.type_in("main-wallet-26");
            assert!(app.identity.top_up_flow.password.ready(true), "typed");
        },
        |app| {
            assert!(
                !app.identity.top_up_flow.password.ready(true),
                "the top-up's"
            )
        },
    );
    lock_after(
        "fund-address",
        |app| {
            app.fund_address.flow.password.type_in("main-wallet-26");
            assert!(app.fund_address.flow.password.ready(true), "typed");
        },
        |app| assert!(!app.fund_address.flow.password.ready(true), "the funding's"),
    );
}

//! Branch C: another wallet deleted in place (BUG-44), the screens of one wallet not shown in
//! another (BUG-45), "Switching…" while the core answers (BUG-39 №15).

use super::*;
use crate::app::WalletBusy;
use crate::screens::{self, Screen};
use evolite_api::{Command, CoreError, Password, VaultState};

/// The demo's second wallet ("Savings"), not open at start.
const SAVINGS: &str = "5e6f7a8b";

fn open_wallet(kit: &Kit) -> Option<String> {
    kit.state()
        .snapshot
        .as_ref()?
        .wallets
        .iter()
        .find(|w| w.open)
        .map(|w| w.id.clone())
}

/// Clicks a field, so that it takes the typing, and types `text` into it.
fn type_into_nth_last(kit: &mut Kit, role: Role, nth_from_end: usize, text: &str) {
    kit.query_all_by_role(role)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .nth(nth_from_end)
        .expect("the field")
        .click();
    kit.run_steps(2);
    kit.query_all_by_role(role)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .nth(nth_from_end)
        .expect("the field")
        .type_text(text);
    kit.run_steps(2);
}

/// BUG-44 (R-28): Settings → Wallets → "…" of a wallet that is not open → "Delete from this
/// computer" opens the deletion right there, by that wallet's password; the open wallet stays
/// open and unlocked, and the other one leaves the list.
#[test]
fn another_wallet_is_deleted_in_place_and_the_open_one_stays() {
    let (_turn, mut kit) = demo_app("wallet-more", "en");
    wait_for(&mut kit, "the wallet's menu", |kit| {
        kit.query_by_label("Delete from this computer").is_some()
    });
    button(&kit, "Delete from this computer").click();
    kit.run_steps(3);
    let other = kit
        .state()
        .settings
        .delete
        .as_ref()
        .map(|f| f.other.clone());
    assert_eq!(
        other,
        Some(Some((SAVINGS.to_owned(), "Savings".to_owned()))),
        "the deletion is Savings', here in Settings"
    );
    assert!(has_text(&kit, "Password of “Savings”"));
    assert_eq!(
        open_wallet(&kit).as_deref(),
        Some("a1b2c3d4"),
        "Main stays open"
    );

    type_into_nth_last(&mut kit, Role::PasswordInput, 0, "savings-password");
    type_into_nth_last(&mut kit, Role::TextInput, 0, "delete");
    // On its box (its words tick it too since BUG-40: `focus::the_words_of_a_checkbox_tick_it`).
    let rect = kit
        .get_by_role_and_label(Role::CheckBox, "The phrase is written down and checked")
        .rect();
    click_at_frame_by_frame(&mut kit, egui::pos2(rect.left() + 10.0, rect.center().y));
    let words: Vec<String> = kit
        .query_all_by_role(Role::TextInput)
        .map(|n| format!("{:?}", n.accesskit_node().value()))
        .chain(
            kit.query_all_by_role(Role::PasswordInput)
                .map(|n| format!("pw {:?}", n.accesskit_node().value())),
        )
        .chain(
            kit.query_all_by_role(Role::CheckBox)
                .map(|n| format!("cb {:?}", n.accesskit_node().toggled())),
        )
        .collect();
    assert!(
        !button(&kit, "Delete from the computer")
            .accesskit_node()
            .is_disabled(),
        "everything asked is there: {words:?}"
    );
    button(&kit, "Delete from the computer").click();
    kit.run_steps(2);
    wait_for(&mut kit, "Savings gone from the list", |kit| {
        kit.state()
            .snapshot
            .as_ref()
            .is_some_and(|s| !s.wallets.iter().any(|w| w.id == SAVINGS))
    });
    kit.run_steps(3);
    assert!(kit.state().settings.delete.is_none(), "the dialog closes");
    let snapshot = kit.state().snapshot.clone().unwrap();
    assert_eq!(snapshot.vault, VaultState::Unlocked, "Main is not locked");
    assert_eq!(open_wallet(&kit).as_deref(), Some("a1b2c3d4"));
    assert_eq!(kit.state().screen, Screen::Settings);
}

/// BUG-44: the other wallet's deletion is answered as "delete-other": a wrong password stays
/// in its dialog, and the open wallet's forms do not take it for their own deletion.
#[test]
fn a_wrong_password_for_another_wallet_keeps_its_dialog() {
    let (_turn, mut kit) = demo_app("wallet-more", "en");
    wait_for(&mut kit, "the wallet's menu", |kit| {
        kit.query_by_label("Delete from this computer").is_some()
    });
    button(&kit, "Delete from this computer").click();
    kit.run_steps(3);
    kit.state_mut().core.send(Command::DeleteWallet {
        password: Some(Password::new(String::new())),
        wallet: Some(SAVINGS.into()),
    });
    wait_for(&mut kit, "«Wrong password»", |kit| {
        has_text(kit, "Wrong password")
    });
    assert!(kit.state().settings.delete.is_some());
    assert!(
        kit.state()
            .snapshot
            .as_ref()
            .is_some_and(|s| s.wallets.iter().any(|w| w.id == SAVINGS))
    );
    assert_eq!(kit.state().screen, Screen::Settings);
}

/// BUG-45: Main's "Credits added" and its saved CSV are not shown once Savings is open.
#[test]
fn another_wallet_opens_without_the_first_ones_banners() {
    let (_turn, mut kit) = demo_app("overview", "en");
    wait_for(&mut kit, "Main open", |kit| {
        open_wallet(kit).as_deref() == Some("a1b2c3d4")
    });
    kit.state_mut().identity.top_up_result = Some((1_000_000, Ok(())));
    kit.state_mut().contacts.result = Some(Err(CoreError::WrongPassword));
    let saved: Result<(std::path::PathBuf, usize), String> =
        Ok(("transaction-history.csv".into(), 6));
    kit.ctx
        .data_mut(|d| d.insert_temp(egui::Id::new("csv-export"), saved));
    kit.run_steps(2);
    assert!(screens::activity::saved(&kit.ctx).is_some());

    kit.state_mut().core.send(Command::SwitchWallet {
        id: SAVINGS.into(),
        password: Some(Password::new("savings-password".into())),
    });
    wait_for(&mut kit, "Savings open", |kit| {
        open_wallet(kit).as_deref() == Some(SAVINGS)
    });
    kit.run_steps(2);
    assert!(
        kit.state().identity.top_up_result.is_none(),
        "Main's top-up"
    );
    assert!(kit.state().contacts.result.is_none());
    assert!(screens::activity::saved(&kit.ctx).is_none(), "Main's CSV");
    // A late answer to Main's top-up is not Savings' either (its number is Main's flow's).
    kit.state_mut().identity.on_top_up_done(Some(1), &Ok(()));
    assert!(kit.state().identity.top_up_result.is_none());
}

/// BUG-39 №15: "Add wallet" shows "Switching…" from the click until the app has the core's
/// answer, and not for good.
#[test]
fn switching_shows_from_add_wallet_until_the_answer() {
    let (_turn, mut kit) = demo_app("wallet-menu", "en");
    // While no answer has come (none asked of the demo core here), it is on screen.
    kit.state_mut().adding = Some(None);
    kit.state_mut().wallet_busy = Some((std::time::Instant::now(), WalletBusy::Adding));
    kit.run_steps(2);
    assert!(has_text(&kit, "Switching…"));
    // Never for good.
    kit.state_mut().wallet_busy = Some((
        std::time::Instant::now() - crate::app::WALLET_BUSY_FOR,
        WalletBusy::Adding,
    ));
    kit.run_steps(2);
    assert!(!has_text(&kit, "Switching…"));
    assert!(kit.state().wallet_busy.is_none());
    kit.state_mut().adding = None;
    kit.run_steps(2);

    button(&kit, "Add wallet").click();
    kit.run_steps(1);
    assert!(
        matches!(kit.state().wallet_busy, Some((_, WalletBusy::Adding))),
        "set by the click itself"
    );
    wait_for(&mut kit, "room for the new wallet", |kit| {
        kit.state().adding.is_none() && kit.state().screen == Screen::Welcome
    });
    kit.run_steps(2);
    assert!(kit.state().wallet_busy.is_none(), "gone with the answer");
    assert!(!has_text(&kit, "Switching…"));
}

/// BUG-39 №15: "‹ Back to “Main”" shows "Switching…" in its place from the click on, until
/// the core has stopped adding.
#[test]
fn switching_shows_from_back_to_until_the_core_is_back() {
    let (_turn, mut kit) = demo_app("wallet-menu", "en");
    button(&kit, "Add wallet").click();
    kit.run_steps(2);
    wait_for(&mut kit, "room for the new wallet", |kit| {
        kit.state()
            .snapshot
            .as_ref()
            .is_some_and(|s| s.adding_wallet)
            && kit.state().screen == Screen::Welcome
    });
    kit.run_steps(2);
    button(&kit, "Back to “Main”").click();
    kit.run_steps(1);
    assert!(
        matches!(kit.state().wallet_busy, Some((_, WalletBusy::Back))),
        "set by the click itself"
    );
    wait_for(&mut kit, "way back to “Main”", |kit| {
        kit.state()
            .snapshot
            .as_ref()
            .is_some_and(|s| !s.adding_wallet)
    });
    kit.run_steps(2);
    assert!(kit.state().wallet_busy.is_none());
    assert!(!has_text(&kit, "Switching…"));
}

/// A click of the pointer at `pos`, as a person makes it.
fn click_at_frame_by_frame(kit: &mut Kit, pos: egui::Pos2) {
    kit.event(egui::Event::PointerMoved(pos));
    kit.run_steps(1);
    for pressed in [true, false] {
        kit.event(egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: Default::default(),
        });
        kit.run_steps(1);
    }
    kit.run_steps(1);
}

/// FEAT-0009 AC-T9 (AC-A7): a lock takes History's filters and search with it. The demo core
/// does not lock, so the snapshot the app shows is locked here, as a lock's snapshot arrives;
/// a snapshot from the core may come first, so it is tried for a few frames.
#[test]
fn a_lock_starts_history_from_all() {
    use crate::screens::activity_filters::{Filters, Period, Status};
    let (_turn, mut kit) = demo_app("activity", "en");
    wait_for(&mut kit, "Main open", |kit| {
        open_wallet(kit).as_deref() == Some("a1b2c3d4")
    });
    kit.state_mut().history.filters = Filters {
        layer: 3,
        status: Some(Status::Confirmed),
        period: Period::Days(7),
        ..Filters::default()
    };
    kit.state_mut().history.query = "bob".into();
    kit.run_steps(2);
    assert_ne!(kit.state().history.filters, Filters::default());
    show_edited(
        &mut kit,
        1,
        "the filters dropped on the lock",
        |app| {
            if let Some(s) = app.snapshot.as_mut() {
                s.vault = VaultState::Locked;
            }
        },
        |k| k.state().history.filters == Filters::default(),
    );
    assert_eq!(kit.state().history.filters, Filters::default());
    assert!(kit.state().history.query.is_empty());
}

/// FEAT-0009 AC-T9 (AC-A7): History's filters and search are this wallet's; another wallet
/// starts from «All». The filters narrow the demo history, and the line says how far.
#[test]
fn another_wallet_starts_history_from_all() {
    use crate::screens::activity_filters::{Filters, Period, Status};
    let (_turn, mut kit) = demo_app("activity", "en");
    wait_for(&mut kit, "Main open", |kit| {
        open_wallet(kit).as_deref() == Some("a1b2c3d4")
    });
    let narrowed = Filters {
        layer: 1,
        status: Some(Status::Pending),
        period: Period::Days(30),
        ..Filters::default()
    };
    kit.state_mut().history.filters = narrowed;
    kit.state_mut().history.query = "bob".into();
    kit.run_steps(2);
    assert!(
        has_text(&kit, "Shown 1 of 37"),
        "the Sending payment to @bob"
    );
    kit.state_mut().core.send(Command::SwitchWallet {
        id: SAVINGS.into(),
        password: Some(Password::new("savings-password".into())),
    });
    wait_for(&mut kit, "Savings open", |kit| {
        open_wallet(kit).as_deref() == Some(SAVINGS)
    });
    kit.run_steps(2);
    assert_eq!(kit.state().history.filters, Filters::default());
    assert!(kit.state().history.query.is_empty());
}

/// BUG-214 (the review's scenario 10): a wallet switch while a pool move, a new identity and a
/// Platform address top-up wait for their answers — Main's answers, coming late, are shown in
/// none of Savings' windows, and every one of them is ready again.
#[test]
fn a_wallet_switch_mid_spend_shows_none_of_the_first_ones_answers() {
    let (_turn, mut kit) = demo_app("overview", "en");
    wait_for(&mut kit, "Main open", |kit| {
        open_wallet(kit).as_deref() == Some("a1b2c3d4")
    });
    let ask = |command: Option<Command>| match command {
        Some(Command::Spend { ask, .. }) => Some(ask),
        _ => None,
    };
    let app = kit.state_mut();
    let pool = ask(app.pool.flow.command(
        evolite_api::Spend::Unshield { amount: 100_000 },
        false,
        screens::shielded::PoolMove::Unshield,
    ));
    let identity = ask(app.create_identity.flow.command(
        evolite_api::Spend::CreateIdentity {
            name: None,
            top_up: 100_000,
        },
        false,
        (),
    ));
    let fund = ask(app.fund_address.flow.command(
        evolite_api::Spend::FundAddress { amount: 100_000 },
        false,
        100_000,
    ));
    assert!(pool.is_some() && identity.is_some() && fund.is_some());

    kit.state_mut().core.send(Command::SwitchWallet {
        id: SAVINGS.into(),
        password: Some(Password::new("savings-password".into())),
    });
    wait_for(&mut kit, "Savings open", |kit| {
        open_wallet(kit).as_deref() == Some(SAVINGS)
    });
    kit.run_steps(2);
    // Main's answers, late.
    let app = kit.state_mut();
    app.pool
        .on_done(pool, screens::shielded::PoolMove::Unshield, &Ok(()));
    app.create_identity.on_done(identity, &Ok(()));
    app.fund_address.on_done(fund, &Ok(()));
    kit.run_steps(2);
    let app = kit.state();
    assert!(app.pool.result.is_none(), "Main's pool move");
    assert!(app.create_identity.result.is_none(), "Main's identity");
    assert!(app.fund_address.result().is_none(), "Main's top-up");
    assert!(app.pool.flow.can_act(), "the pool ready");
    assert!(app.create_identity.flow.can_act(), "a new identity ready");
    assert!(app.fund_address.flow.can_act(), "the top-up ready");
    assert_eq!(app.fund_address.running(), None, "no top-up running");
}

/// BUG-326: identity A topped up, «Credits added» over its card; «Work as» B — the banner was
/// A's and goes, not shown over B's card as if B were topped up.
#[test]
fn another_identity_is_shown_without_the_last_ones_top_up() {
    let (_turn, mut kit) = demo_app("identity", "en");
    let shown = |kit: &Kit| {
        kit.state()
            .snapshot
            .as_ref()
            .and_then(|s| s.wallet.as_ref())
            .and_then(|w| w.identity.as_ref())
            .map(|i| i.id.clone())
    };
    wait_for(&mut kit, "the identity", |kit| shown(kit).is_some());
    let first = shown(&kit).expect("shown");
    let other = kit
        .state()
        .snapshot
        .as_ref()
        .and_then(|s| s.wallet.as_ref())
        .and_then(|w| {
            w.identities
                .iter()
                .find(|i| i.id != first)
                .map(|i| i.id.clone())
        })
        .expect("a second identity");
    kit.state_mut().identity.top_up_result = Some((100_000, Ok(())));
    kit.run_steps(3);
    assert!(has_words(&kit, "Credits added"), "A's banner over A's card");
    kit.state_mut()
        .core
        .send(Command::ChooseIdentity { id: other.clone() });
    wait_for(&mut kit, "B shown", |kit| {
        shown(kit).as_deref() == Some(other.as_str())
    });
    kit.run_steps(3);
    assert!(kit.state().identity.top_up_result.is_none(), "A's answer");
    assert!(!has_words(&kit, "Credits added"), "no banner over B's card");
}

/// BUG-326 r1 (Should): «Edit profile», «Add a name» and «Top up» opened for A, then B shown —
/// an identity made in the background is chosen when it is done, whatever is open. The forms
/// were A's and go: over B's card their «Save» would write from B.
#[test]
fn another_identity_is_shown_without_the_last_ones_forms() {
    let (_turn, mut kit) = demo_app("identity", "en");
    let shown = |kit: &Kit| {
        kit.state()
            .snapshot
            .as_ref()
            .and_then(|s| s.wallet.as_ref())
            .and_then(|w| w.identity.as_ref())
            .map(|i| i.id.clone())
    };
    wait_for(&mut kit, "the identity", |kit| shown(kit).is_some());
    let first = shown(&kit).expect("shown");
    let other = kit
        .state()
        .snapshot
        .as_ref()
        .and_then(|s| s.wallet.as_ref())
        .and_then(|w| {
            w.identities
                .iter()
                .find(|i| i.id != first)
                .map(|i| i.id.clone())
        })
        .expect("a second identity");
    kit.state_mut().identity.editing = Some(screens::identity::ProfileForm::default());
    kit.state_mut().identity.adding_name = Some(screens::identity::NameForm::default());
    kit.state_mut().identity.open_top_up();
    kit.run_steps(3);
    kit.state_mut()
        .core
        .send(Command::ChooseIdentity { id: other.clone() });
    wait_for(&mut kit, "B shown", |kit| {
        shown(kit).as_deref() == Some(other.as_str())
    });
    kit.run_steps(3);
    let id = &kit.state().identity;
    assert!(id.editing.is_none(), "A's profile form");
    assert!(id.adding_name.is_none(), "A's name form");
    assert!(id.top_up.is_none(), "A's top-up form");
}

/// BUG-326 r2 (the architect's Must): the switch in the background is the creation's — A's
/// forms open, «Create» answers (the banner waits for the new one), the snapshot chooses B. The
/// forms were A's and go; only forms opened while the banner waits are the new one's.
#[test]
fn a_made_identity_chosen_closes_the_last_ones_forms() {
    let (_turn, mut kit) = demo_app("identity", "en");
    let shown = |kit: &Kit| {
        kit.state()
            .snapshot
            .as_ref()
            .and_then(|s| s.wallet.as_ref())
            .and_then(|w| w.identity.as_ref())
            .map(|i| i.id.clone())
    };
    wait_for(&mut kit, "the identity", |kit| shown(kit).is_some());
    let first = shown(&kit).expect("shown");
    let other = kit
        .state()
        .snapshot
        .as_ref()
        .and_then(|s| s.wallet.as_ref())
        .and_then(|w| {
            w.identities
                .iter()
                .find(|i| i.id != first)
                .map(|i| i.id.clone())
        })
        .expect("a second identity");
    kit.state_mut().identity.editing = Some(screens::identity::ProfileForm::default());
    kit.state_mut().identity.adding_name = Some(screens::identity::NameForm::default());
    kit.run_steps(3);
    kit.state_mut()
        .identity
        .on_created(Some(Some(first.clone())));
    kit.run_steps(2);
    kit.state_mut()
        .core
        .send(Command::ChooseIdentity { id: other.clone() });
    wait_for(&mut kit, "B shown", |kit| {
        shown(kit).as_deref() == Some(other.as_str())
    });
    kit.run_steps(3);
    let id = &kit.state().identity;
    assert!(id.created.is_some(), "the creation's banner");
    assert!(id.editing.is_none(), "A's profile form");
    assert!(id.adding_name.is_none(), "A's name form");
}

/// Another wallet closes the message window with both its tabs — the address it signed with was
/// the last wallet's; another identity leaves it open.
#[test]
fn another_wallet_closes_the_message_window_another_identity_does_not() {
    use crate::screen_state::{ScreenState, Why};
    use crate::screens::message::Tab;
    let (_turn, mut kit) = demo_app("receive", "en");
    wait_for(&mut kit, "Main open", |kit| {
        open_wallet(kit).as_deref() == Some("a1b2c3d4")
    });
    let message = &mut kit.state_mut().message;
    message.open(Tab::Sign, "yAddress");
    message.type_in(Tab::Sign, (None, Some("hello"), Some("main-wallet-26")));
    message.type_in(Tab::Check, (Some("yOther"), Some("hi"), Some("sig")));
    message.forget(Why::IdentitySwitch);
    assert!(
        kit.state().message.is_open(),
        "another identity: still open"
    );
    kit.state_mut().core.send(Command::SwitchWallet {
        id: SAVINGS.into(),
        password: Some(Password::new("savings-password".into())),
    });
    wait_for(&mut kit, "Savings open", |kit| {
        open_wallet(kit).as_deref() == Some(SAVINGS)
    });
    kit.run_steps(2);
    assert!(!kit.state().message.is_open(), "another wallet: closed");
}

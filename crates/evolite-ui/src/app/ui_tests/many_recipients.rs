//! One Core payment to several recipients on the demo core — «+ Recipient» only
//! with the advanced features, the rows and «All», «Paste a list», the last look with one
//! password, and the one line in History.

use super::*;
use crate::screens::Screen;
use crate::screens::send::many::Row;

const A: &str = "yXdxCB2vAX6wPHeaQqyB6XJT9eSZGJx3qB";
/// Tall enough for the whole form: a click lands only on what is on screen.
const TALL: egui::Vec2 = egui::vec2(1024.0, 1800.0);
const B: &str = "yMXp7gU4uQ4mVQ4V1V3H6cPCXxWfNrsW3d";

fn send_screen(advanced: bool, size: egui::Vec2) -> (std::sync::MutexGuard<'static, ()>, Kit) {
    let (turn, mut kit) = demo_app("send", "en");
    kit.set_size(size);
    kit.state_mut().settings.set("advanced", advanced);
    kit.state_mut().send.recipient = A.into();
    kit.state_mut().send.amount = "0.1".into();
    kit.run_steps(4);
    (turn, kit)
}

/// An established contact of the demo, as `@name`.
fn established_name(kit: &Kit) -> String {
    let w = kit
        .state()
        .snapshot
        .as_ref()
        .unwrap()
        .wallet
        .as_ref()
        .unwrap();
    let c = w
        .contacts
        .iter()
        .find(|c| c.state == evolite_api::ContactState::Established && c.name.is_some())
        .expect("an established contact");
    format!("@{}", c.name.as_deref().unwrap())
}

fn add_recipient(kit: &mut Kit) {
    press(kit, "+ Recipient");
    wait_for(kit, "the second recipient row", |k| {
        k.state()
            .send
            .many
            .as_ref()
            .is_some_and(|m| m.rows.len() == 2)
    });
}

fn set_rows(kit: &mut Kit, rows: Vec<Row>) {
    kit.state_mut().send.many.as_mut().expect("rows").rows = rows;
    kit.run_steps(4);
}

fn row(to: &str, amount: &str) -> Row {
    Row {
        to: to.into(),
        amount: amount.into(),
        all: false,
    }
}

fn core_balance(kit: &Kit) -> evolite_api::Duffs {
    kit.state()
        .snapshot
        .as_ref()
        .unwrap()
        .wallet
        .as_ref()
        .unwrap()
        .balances
        .core
}

fn first_enabled(kit: &Kit, name: &str) -> bool {
    kit.query_all_by_role_and_label(Role::Button, name)
        .next()
        .is_some_and(|b| !b.accesskit_node().is_disabled())
}

/// A8 (R-9, Н2): «+ Recipient» only with the advanced features on; off, the form is as it was.
/// Mutant: `allowed` always true → red.
#[test]
fn another_recipient_is_offered_only_to_advanced_users() {
    let (_turn, kit) = send_screen(false, egui::vec2(1024.0, 768.0));
    assert!(
        kit.query_by_label("+ Recipient").is_none(),
        "off: one recipient"
    );
    drop(kit);
    drop(_turn);
    let (_turn, kit) = send_screen(true, TALL);
    assert!(kit.query_by_label("+ Recipient").is_some());
}

/// A1, A3, A7: two addresses and a contact — the last look asks each recipient's address (the
/// contact's from its key), nothing is spent before «Sign and send to 3 recipients»; then one
/// line «Sent to 3 recipients» in History with all three, and Core less the total and the fee.
#[test]
fn three_recipients_are_one_payment_and_one_line() {
    let (_turn, mut kit) = send_screen(true, TALL);
    add_recipient(&mut kit);
    let name = established_name(&kit);
    set_rows(
        &mut kit,
        vec![row(A, "0.1"), row(&name, "0.2"), row(B, "0.3")],
    );
    assert!(has_words(&kit, "To recipients"));
    let before = core_balance(&kit);
    button(&kit, "Check and send").click();
    wait_for(&mut kit, "the recipients checked", |k| {
        k.state()
            .send
            .many
            .as_ref()
            .is_some_and(|m| m.previews.len() == 3 && m.previews.values().all(Result::is_ok))
    });
    kit.run_steps(3);
    assert_eq!(core_balance(&kit), before, "A3: nothing spent by the look");
    if kit.query_by_role(Role::PasswordInput).is_some() {
        kit.get_by_role(Role::PasswordInput).click();
        kit.run_steps(2);
        kit.get_by_role(Role::PasswordInput).type_text("demo");
        kit.run_steps(3);
    }
    if kit
        .query_by_label("I checked the amount and where it goes")
        .is_some()
    {
        kit.get_by_label("I checked the amount and where it goes")
            .click();
        kit.run_steps(2);
    }
    button(&kit, "Sign and send to 3 recipients").click();
    wait_for(&mut kit, "the answer", |k| {
        matches!(k.state().send.result, Some(Ok(_)))
    });
    assert!(
        kit.state().send.many.is_none(),
        "the rows went with the payment"
    );
    let w = kit
        .state()
        .snapshot
        .as_ref()
        .unwrap()
        .wallet
        .as_ref()
        .unwrap();
    let line = &w.activity[0];
    assert_eq!(crate::text::activity_title(line), "Sent to 3 recipients");
    assert_eq!(crate::text::sent_to(line).len(), 3);
    assert_eq!(core_balance(&kit), before + line.amount);
}

/// A2 (UC-2): «All» on the second row gives it the rest after the others and the fee; the other
/// rows' «All» is off while it is on. Mutant: «All» allowed twice → red.
#[test]
fn all_goes_to_one_recipient_only() {
    let (_turn, mut kit) = send_screen(true, TALL);
    add_recipient(&mut kit);
    let mut second = row(B, "");
    second.all = true;
    set_rows(&mut kit, vec![row(A, "0.1"), second]);
    let buttons: Vec<bool> = kit
        .query_all_by_role_and_label(Role::Button, "All (the rest)")
        .map(|b| b.accesskit_node().is_disabled())
        .collect();
    assert_eq!(
        buttons,
        vec![true, false],
        "only the row with «All» may take it off"
    );
    let w = kit
        .state()
        .snapshot
        .as_ref()
        .unwrap()
        .wallet
        .as_ref()
        .unwrap();
    let (core, fees) = (w.balances.core, w.fees.clone());
    let rest = core - 10_000_000 - (fees.core_payment + evolite_api::extra_outputs_fee(1));
    assert!(
        has_words(&kit, &crate::format::amount(rest)),
        "the rest, shown"
    );
}

/// A4 (UC-3): a list of five lines, one wrong — four rows more, and the wrong one by its
/// number; A5: at 50 rows «+ Recipient» is off.
#[test]
fn a_pasted_list_adds_rows_and_fifty_is_the_limit() {
    let (_turn, mut kit) = send_screen(true, TALL);
    add_recipient(&mut kit);
    set_rows(&mut kit, vec![row(A, "0.1"), row("", "")]);
    button(&kit, "Paste a list").click();
    kit.run_steps(3);
    if let Some(many) = kit.state_mut().send.many.as_mut() {
        many.paste = Some(format!(
            "{B}, 0.01\n{A}; 0.02\n{B}\t0.03\n{A}, lots\n{B}, 0.04"
        ));
    }
    kit.run_steps(2);
    button(&kit, "Parse").click();
    kit.run_steps(4);
    let many = kit.state().send.many.as_ref().unwrap();
    assert_eq!(many.rows.len(), 5, "the first and four from the list");
    assert!(has_words(&kit, "Line 4: "));
    set_rows(&mut kit, (0..50).map(|_| row(A, "0.001")).collect());
    assert!(!first_enabled(&kit, "+ Recipient"), "no 51st");
}

/// §8d (A9): at 1024 × 768 and 800 × 440 the rows, «+ Recipient» and «Check and send» are
/// within the window's width, and the last look's sign button is on screen.
#[test]
fn the_rows_and_the_last_look_fit_small_windows() {
    for size in [egui::vec2(1024.0, 768.0), egui::vec2(800.0, 440.0)] {
        let (_turn, mut kit) = send_screen(true, size);
        kit.state_mut().send.add_recipient();
        kit.run_steps(3);
        set_rows(&mut kit, vec![row(A, "0.1"), row(B, "0.2"), row(A, "0.3")]);
        for name in ["+ Recipient", "Check and send"] {
            let r = button(&kit, name).rect();
            assert!(r.right() <= size.x, "{name} at {size:?}: {r:?}");
        }
        assert!(has_words(&kit, &format!("{} is in the list twice", A)));
        // The look as «Check and send» opens it (that button may be below the window).
        for to in [A, B] {
            kit.state_mut()
                .core
                .send(evolite_api::Command::PreviewPayment { to: to.into() });
        }
        kit.state_mut().send.confirming = true;
        wait_for(&mut kit, "the look", |k| {
            k.state()
                .send
                .many
                .as_ref()
                .is_some_and(|m| m.previews.len() == 2)
        });
        kit.run_steps(3);
        let sign = button(&kit, "Sign and send to 3 recipients").rect();
        assert!(
            sign.right() <= size.x && sign.bottom() <= size.y,
            "the sign button at {size:?}: {sign:?}"
        );
        assert!(kit.state().screen == Screen::Send);
    }
}

const PRIVACY: &str = "Every recipient sees the whole transaction";

/// R-12, AC-A10: a contact and an address — the muted line over the totals; the contact
/// taken out, or a contact alone, no line; at 1024 and 800 × 440 the line and «Check and send»
/// stay within the window. Mutant: the line for any list → red.
#[test]
fn a_payment_with_a_contact_among_several_says_what_recipients_see() {
    for size in [egui::vec2(1024.0, 768.0), egui::vec2(800.0, 440.0)] {
        let (_turn, mut kit) = send_screen(true, size);
        kit.state_mut().send.add_recipient();
        kit.run_steps(3);
        let name = established_name(&kit);
        set_rows(&mut kit, vec![row(A, "0.1"), row(&name, "0.2")]);
        assert!(
            has_words(&kit, PRIVACY),
            "a contact and an address at {size:?}"
        );
        let line = kit
            .query_all_by(|n| n.value().is_some_and(|v| v.starts_with(PRIVACY)))
            .next()
            .expect("the line")
            .rect();
        let check = button(&kit, "Check and send").rect();
        assert!(
            line.right() <= size.x && check.right() <= size.x,
            "{line:?} {check:?} at {size:?}"
        );
        set_rows(&mut kit, vec![row(A, "0.1"), row(B, "0.2")]);
        assert!(!has_words(&kit, PRIVACY), "addresses only");
        set_rows(&mut kit, vec![row(&name, "0.2"), row("", "")]);
        assert!(!has_words(&kit, PRIVACY), "one contact alone");
    }
}

/// The collateral of the demo's masternode as the scenario holds it.
const KNOWN_COLLATERAL: &str = "c0c0c0c0c0c0c0c0c0c0c0c0c0c0c0c0c0c0c0c0c0c0c0c0c0c0c0c0c0c0c0c0:1";

fn collateral_total(kit: &Kit) -> evolite_api::Duffs {
    kit.state()
        .snapshot
        .as_ref()
        .unwrap()
        .wallet
        .as_ref()
        .unwrap()
        .fees
        .core_collateral
}

/// A payment-to-several screen in the collateral scenario, the demo coin list in.
fn collateral_many_screen() -> (std::sync::MutexGuard<'static, ()>, Kit) {
    let (turn, mut kit) = demo_app("send-collateral", "en");
    kit.set_size(TALL);
    kit.state_mut().settings.set("advanced", true);
    kit.run_steps(3);
    super::coins::coins_in(&mut kit);
    add_recipient(&mut kit);
    (turn, kit)
}

/// Must 1: the automatic choice of rows does not count protected collaterals as spendable:
/// "All" is the rest of `core_sendable` and a fixed row above it is short, not ready.
#[test]
fn many_rows_with_collateral_use_only_core_sendable() {
    let (_turn, mut kit) = collateral_many_screen();
    let (sendable, fees) = {
        let w = kit
            .state()
            .snapshot
            .as_ref()
            .unwrap()
            .wallet
            .as_ref()
            .unwrap();
        let sendable = w.fees.core_sendable(w.balances.core);
        assert!(
            w.balances.core >= sendable + 200_000_000_000,
            "the collateral is in the balance"
        );
        (sendable, w.fees.clone())
    };

    set_rows(
        &mut kit,
        vec![
            row(A, "0.1"),
            Row {
                to: B.into(),
                amount: String::new(),
                all: true,
            },
        ],
    );
    let fee = fees
        .core_payment
        .saturating_add(evolite_api::extra_outputs_fee(1));
    let rest = sendable - 10_000_000 - fee;
    assert!(
        has_words(&kit, &crate::format::amount(rest)),
        "All is the sendable rest, not the balance with collateral"
    );
    wait_for(&mut kit, "the All row ready", ready);
    assert!(ready(&kit));

    // 100 DASH is above the sendable ordinary coins but below the balance with collateral:
    // fixed rows are short and cannot be checked.
    set_rows(&mut kit, vec![row(A, "100"), row(B, "0.1")]);
    let fixed = 10_000_000_000 + 10_000_000;
    let fee = fees.core_payment_to(fixed, 2);
    let short = fixed + fee - sendable;
    assert!(
        has_words(&kit, &format!("{} short", crate::format::amount(short))),
        "fixed rows say how much is short of core_sendable"
    );
    assert!(!ready(&kit), "protected collateral is not spendable");
}

/// Should 2: with a confirmed collateral chosen and an "All" row, the form and the
/// last look warn and ask for the password; Cancel keeps the choice, a signed payment spends
/// the collateral and lowers `core_collateral`.
#[test]
fn many_payment_spending_a_chosen_collateral_warns_and_signs() {
    let (_turn, mut kit) = demo_app("coins-collateral", "en");
    kit.set_size(TALL);
    super::coins::coins_in(&mut kit);
    super::coins::marked_tick(&kit, "Masternode collateral").click();
    kit.run_steps(3);
    button(&kit, "Choose collateral").click();
    kit.run_steps(3);
    button(&kit, "Apply").click();
    kit.run_steps(3);
    let before_collateral = collateral_total(&kit);
    assert_eq!(before_collateral, 200_000_000_000);

    kit.state_mut().settings.set("advanced", true);
    kit.run_steps(3);
    add_recipient(&mut kit);
    set_rows(
        &mut kit,
        vec![
            row(A, "0.1"),
            Row {
                to: B.into(),
                amount: String::new(),
                all: true,
            },
        ],
    );
    let w = kit
        .state()
        .snapshot
        .as_ref()
        .unwrap()
        .wallet
        .as_ref()
        .unwrap();
    let held = 100_000_000_000;
    let fee = w
        .fees
        .core_fee_for_inputs(1)
        .saturating_add(evolite_api::extra_outputs_fee(1));
    let rest = held - 10_000_000 - fee;
    assert!(has_words(&kit, &crate::format::amount(rest)));
    assert!(has_words(&kit, "Masternode collateral selected by hand"));
    wait_for(&mut kit, "Check and send ready", ready);
    press(&mut kit, "Check and send");
    wait_for(&mut kit, "the recipients checked", |k| {
        k.state()
            .send
            .many
            .as_ref()
            .is_some_and(|m| m.previews.len() == 2 && m.previews.values().all(Result::is_ok))
    });
    wait_for(&mut kit, "Check the payment", |k| {
        has_words(k, "Check the payment")
    });
    assert!(has_words(&kit, "You are spending a collateral"));
    assert!(has_words(&kit, "Wallet password"));
    assert!(
        button(&kit, "Sign and send to 2 recipients")
            .accesskit_node()
            .is_disabled()
    );
    kit.query_all_by_role_and_label(Role::Button, "Cancel")
        .last()
        .expect("the dialog Cancel")
        .click();
    kit.run_steps(3);
    assert!(
        kit.state().send.coins.chosen.contains(KNOWN_COLLATERAL)
            && kit.state().send.coins.allowed.contains(KNOWN_COLLATERAL)
    );
    assert_eq!(collateral_total(&kit), before_collateral);
    wait_for(&mut kit, "the dialog closed", |k| {
        !has_words(k, "Check the payment")
    });

    press(&mut kit, "Check and send");
    wait_for(&mut kit, "the password dialog again", |k| {
        has_words(k, "Wallet password") && has_words(k, "Check the payment")
    });
    kit.query_all_by_role(Role::PasswordInput)
        .next()
        .expect("the password field")
        .focus();
    kit.run_steps(2);
    kit.query_all_by_role(Role::PasswordInput)
        .next()
        .expect("the password field")
        .type_text("demo");
    kit.run_steps(3);
    if kit
        .query_by_label("I checked the amount and where it goes")
        .is_some()
    {
        kit.get_by_label("I checked the amount and where it goes")
            .click();
        kit.run_steps(2);
    }
    wait_for(&mut kit, "sign enabled", |k| {
        !button(k, "Sign and send to 2 recipients")
            .accesskit_node()
            .is_disabled()
    });
    button(&kit, "Sign and send to 2 recipients").click();
    wait_for(&mut kit, "the answer", |k| {
        matches!(k.state().send.result, Some(Ok(_)))
    });
    assert!(kit.state().send.many.is_none());
    assert!(kit.state().send.coins.chosen.is_empty() && kit.state().send.coins.allowed.is_empty());
    assert_eq!(collateral_total(&kit), before_collateral - held);
}

/// Should 1 and 2: a chosen collateral the ordinary coins pay around stays untouched in a
/// payment to several: no warning, no password, and the demo core accepts the ordinary-only
/// choice without spending the collateral.
#[test]
fn many_payment_pays_around_a_chosen_collateral_without_password() {
    let (_turn, mut kit) = demo_app("coins-collateral", "en");
    kit.set_size(TALL);
    super::coins::coins_in(&mut kit);
    kit.query_all_by_role(Role::CheckBox)
        .find(|n| {
            n.accesskit_node()
                .label()
                .is_some_and(|l| l.contains("5.0000 DASH"))
        })
        .expect("the ordinary 5 DASH coin")
        .click();
    kit.run_steps(3);
    super::coins::marked_tick(&kit, "Masternode collateral").click();
    kit.run_steps(3);
    button(&kit, "Choose collateral").click();
    kit.run_steps(3);
    button(&kit, "Apply").click();
    kit.run_steps(3);
    assert!(
        kit.state().send.coins.chosen.contains(KNOWN_COLLATERAL)
            && kit.state().send.coins.allowed.contains(KNOWN_COLLATERAL)
    );
    let before_collateral = collateral_total(&kit);

    kit.state_mut().settings.set("advanced", true);
    kit.run_steps(3);
    add_recipient(&mut kit);
    set_rows(&mut kit, vec![row(A, "0.1"), row(B, "0.1")]);
    assert!(has_words(&kit, "An ordinary coin is selected."));
    assert!(!has_words(&kit, "Masternode collateral selected by hand"));
    wait_for(&mut kit, "Check and send ready", ready);
    press(&mut kit, "Check and send");
    wait_for(&mut kit, "the recipients checked", |k| {
        k.state()
            .send
            .many
            .as_ref()
            .is_some_and(|m| m.previews.len() == 2 && m.previews.values().all(Result::is_ok))
    });
    wait_for(&mut kit, "Check the payment", |k| {
        has_words(k, "Check the payment")
    });
    assert!(!has_words(&kit, "Wallet password"));
    assert!(!has_words(&kit, "You are spending a collateral"));
    wait_for(&mut kit, "sign enabled without a password", |k| {
        !button(k, "Sign and send to 2 recipients")
            .accesskit_node()
            .is_disabled()
    });
    button(&kit, "Sign and send to 2 recipients").click();
    wait_for(&mut kit, "the answer", |k| {
        matches!(k.state().send.result, Some(Ok(_)))
    });
    assert!(kit.state().send.many.is_none());
    assert!(kit.state().send.coins.chosen.is_empty() && kit.state().send.coins.allowed.is_empty());
    assert_eq!(collateral_total(&kit), before_collateral);
}

//! Registration wizard on the demo core: the five steps, collateral lookup, service validation,
//! R-6 password prompt, review and cancel in Russian and Arabic.

use super::*;
use crate::screens::Screen;

fn open_masternode(preset: &str, lang: &str) -> (std::sync::MutexGuard<'static, ()>, Kit) {
    let (turn, mut kit) = demo_app_with_args(preset, lang, &["--network", "testnet"]);
    kit.set_size(egui::vec2(1024.0, 768.0));
    wait_for(&mut kit, "the wallet snapshot", |kit| {
        kit.state()
            .snapshot
            .as_ref()
            .and_then(|s| s.wallet.as_ref())
            .is_some()
    });
    kit.run_steps(4);
    (turn, kit)
}

fn click_spoken(kit: &mut Kit, text: &str) {
    let label = crate::i18n::spoken(text);
    kit.get_by_role_and_label(Role::Button, label.as_str())
        .click();
    kit.run_steps(4);
}

fn type_into_spoken(kit: &mut Kit, label: &str, text: &str) {
    let name = crate::i18n::spoken(label);
    kit.get_by_role_and_label(Role::TextInput, name.as_str())
        .click();
    kit.run_steps(2);
    kit.get_by_role_and_label(Role::TextInput, name.as_str())
        .type_text(text);
    kit.run_steps(3);
}

fn button_present(kit: &Kit, text: &str) -> bool {
    let label = crate::i18n::spoken(text);
    kit.query_all_by_role_and_label(Role::Button, label.as_str())
        .next()
        .is_some()
}

fn at_keys_step(kit: &Kit) -> bool {
    button_present(kit, "Continue") && !button_present(kit, "Back to collateral methods")
}

fn registration_flow(lang: &str) {
    let (turn, mut kit) = open_masternode("masternode-register-method", lang);
    assert_eq!(kit.state().screen, Screen::Masternodes);
    click_spoken(&mut kit, "Choose existing collateral");
    wait_for(&mut kit, "the existing collateral step", |kit| {
        button_present(kit, "Back to collateral methods")
    });
    click_spoken(&mut kit, "Continue");
    wait_for(&mut kit, "the keys step", at_keys_step);
    click_spoken(&mut kit, "Continue");

    let service_label = crate::i18n::spoken("Server address · IP:port");
    wait_for(&mut kit, "the service step", |kit| {
        kit.query_all_by_role_and_label(Role::TextInput, service_label.as_str())
            .next()
            .is_some()
    });
    assert!(button_present(&kit, "Show secret"));
    click_spoken(&mut kit, "Show secret");
    let password = crate::i18n::spoken("Wallet password");
    wait_for(&mut kit, "the reveal password field", |kit| {
        kit.query_all_by_role_and_label(Role::PasswordInput, password.as_str())
            .next()
            .is_some()
    });
    click_spoken(&mut kit, "Back");
    assert!(button_present(&kit, "Show secret"));

    type_into_spoken(&mut kit, "Server address · IP:port", "203.0.113.7");
    click_spoken(&mut kit, "Continue");
    assert!(button_present(&kit, "Show secret"));
    assert!(!button_present(&kit, "Register"));

    drop(kit);
    drop(turn);

    let (turn, mut kit) = open_masternode("masternode-register-method", lang);
    click_spoken(&mut kit, "Include collateral in registration");
    click_spoken(&mut kit, "Continue");
    wait_for(&mut kit, "the keys step", at_keys_step);
    click_spoken(&mut kit, "Continue");
    let text_input = crate::i18n::spoken("Server address · IP:port");
    wait_for(&mut kit, "the service step", |kit| {
        kit.query_all_by_role_and_label(Role::TextInput, text_input.as_str())
            .next()
            .is_some()
    });
    type_into_spoken(&mut kit, "Server address · IP:port", "203.0.113.7:19999");
    click_spoken(&mut kit, "Continue");
    wait_for(&mut kit, "the review step", |kit| {
        button_present(kit, "Register")
    });
    click_spoken(&mut kit, "Cancel");
    assert_eq!(kit.state().screen, Screen::Masternodes);
    assert!(!button_present(&kit, "Register"));
    drop(kit);
    drop(turn);
}

#[test]
fn registration_wizard_walks_to_review_and_cancels_in_russian_and_arabic() {
    for lang in ["ru", "ar"] {
        registration_flow(lang);
    }
}

#[test]
fn registration_password_steps_keep_their_footer_at_the_smallest_window() {
    let (turn, mut kit) = open_masternode("masternode-register-method", "en");
    click_spoken(&mut kit, "Choose existing collateral");
    wait_for(&mut kit, "the existing collateral step", |kit| {
        button_present(kit, "Back to collateral methods")
    });
    click_spoken(&mut kit, "Continue");
    wait_for(&mut kit, "the keys step", at_keys_step);
    click_spoken(&mut kit, "Continue");
    wait_for(&mut kit, "the service step", |kit| {
        button_present(kit, "Show secret")
    });
    click_spoken(&mut kit, "Show secret");
    let password = crate::i18n::spoken("Wallet password");
    wait_for(&mut kit, "the reveal password field", |kit| {
        kit.query_all_by_role_and_label(Role::PasswordInput, password.as_str())
            .next()
            .is_some()
    });
    kit.set_size(egui::vec2(800.0, 440.0));
    kit.run_steps(4);
    let wrong = super::dialog_scroll::kept(&kit);
    assert!(wrong.is_empty(), "BLS password at 800×440: {wrong:?}");
    assert_eq!(kit.query_all_by_role(Role::PasswordInput).count(), 1);
    kit.set_size(egui::vec2(1024.0, 768.0));
    kit.run_steps(4);
    click_spoken(&mut kit, "Back");
    let service_label = crate::i18n::spoken("Server address · IP:port");
    kit.get_by_role_and_label(Role::TextInput, service_label.as_str())
        .click();
    kit.run_steps(2);
    kit.get_by_role_and_label(Role::TextInput, service_label.as_str())
        .type_text("203.0.113.7:19999");
    kit.run_steps(3);
    click_spoken(&mut kit, "Continue");
    wait_for(&mut kit, "the review step", |kit| {
        button_present(kit, "Register")
    });
    kit.set_size(egui::vec2(800.0, 440.0));
    kit.run_steps(4);
    let wrong = super::dialog_scroll::kept(&kit);
    assert!(wrong.is_empty(), "review password at 800×440: {wrong:?}");
    assert_eq!(kit.query_all_by_role(Role::PasswordInput).count(), 1);
    drop(kit);
    drop(turn);
}

#[test]
fn registration_presets_show_transfer_and_evonode_steps() {
    let (turn, kit) = open_masternode("masternode-register-transfer", "en");
    assert!(has_words(
        &kit,
        "The wallet will send exactly 1 000 DASH from your balance to a fresh collateral address."
    ));
    assert!(has_words(&kit, "yR2aBcDeFgHiJkLmNoPqRsTuVwXyZ12345"));
    assert!(
        kit.query_all_by_role_and_label(Role::PasswordInput, "Wallet password")
            .next()
            .is_some()
    );
    assert!(button_present(&kit, "Sign and send"));
    drop(kit);
    drop(turn);

    let (turn, mut kit) = open_masternode("masternode-register-evonode", "en");
    assert!(has_words(&kit, "Node type and required collateral"));
    kit.get_by_role_and_label(Role::RadioButton, "Evonode · 4 000 DASH")
        .click();
    kit.run_steps(3);
    click_spoken(&mut kit, "Continue");
    wait_for(&mut kit, "the evonode collateral methods", |kit| {
        has_words(kit, "Required collateral: 4 000 DASH")
    });
    assert!(!has_words(&kit, "Required collateral: 1 000 DASH"));
    drop(kit);
    drop(turn);

    let (turn, mut kit) = open_masternode("masternode-register-internal", "en");
    assert!(has_words(
        &kit,
        "At registration the wallet will create the collateral and protect it from ordinary payments."
    ));
    click_spoken(&mut kit, "Continue");
    wait_for(&mut kit, "the keys step", |kit| {
        has_words(
            kit,
            "Prepare the server details and keys. The node has not been registered yet.",
        )
    });
    drop(kit);
    drop(turn);
}

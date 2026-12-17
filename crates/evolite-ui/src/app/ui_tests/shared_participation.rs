//! Shared-masternode participation, the mockup's example (N1–N4): the proposal review,
//! the distinct consent and funding signatures, the reward address change and the standby
//! exit, with the constant example banner, the password guards and the local-only outcomes.

use super::*;

const BANNER: &str =
    "This is the mockup's example: nothing is signed, saved or sent to the network.";
const REFUND: &str = "yZmCaT8EFEDoju9wDnzXijwDz5kE1QM3Aw";
const NEW_REWARD: &str = "yhgHfx4o231DZ3LAGLShbqy871kBbz78wT";
const VOTING: &str = "ycMdkB21wYGG7CeaUsetUzgj2RG14yteF5";

fn shared_click(kit: &mut Kit, name: &str) {
    press(kit, name);
    kit.run_steps(3);
}

fn shared_password(kit: &Kit) -> String {
    kit.query_all_by_role(Role::PasswordInput)
        .next()
        .expect("the wallet password field")
        .accesskit_node()
        .value()
        .unwrap_or_default()
}

fn shared_type_into(kit: &mut Kit, label: &str, text: &str) {
    kit.get_by_role_and_label(Role::TextInput, label).click();
    kit.run_steps(2);
    for _ in 0..40 {
        kit.key_press(Key::Backspace);
    }
    kit.get_by_role_and_label(Role::TextInput, label)
        .type_text(text);
    kit.run_steps(2);
}

fn shared_field(kit: &Kit, label: &str) -> String {
    kit.get_by_role_and_label(Role::TextInput, label)
        .accesskit_node()
        .value()
        .unwrap_or_default()
}

/// N1: the review shows every part of `SharedProposalReview`, the stages, the edited file,
/// the stranger's view and the zero-penalty warning.
#[test]
fn n1_reviews_every_field_stage_and_warning() {
    let (_turn, kit) = demo_app("proposal-frozen", "en");
    assert!(has_words(&kit, BANNER), "the example banner is visible");
    assert!(has_words(&kit, "Proposal conditions"));
    assert!(has_words(&kit, "K7QM-4XRA"), "the session code");
    assert!(has_words(&kit, "Revision"));
    assert!(has_words(&kit, "3"));
    assert!(has_words(&kit, "7c4e-91a2"), "the fingerprint");
    assert!(has_words(&kit, &"ab".repeat(32)), "the full session id");
    assert!(has_words(&kit, "Frozen"));
    assert!(has_words(&kit, "Share 1 of 2"));
    assert!(has_words(&kit, &crate::format::balance(25_000_000_000)));
    assert!(has_words(&kit, &crate::format::balance(100_000_000_000)));
    assert!(has_words(&kit, "25%"));
    assert!(has_words(&kit, "#1"));
    assert!(has_words(&kit, "#2"));
    assert!(has_words(&kit, "yLuqg3GX11URqXVA4hcMp56v3dcNH57HRY"));
    assert!(has_words(&kit, "yLtV8Zdw5wDViqARGYAo4mbp9Cha8Qs6BK"));
    assert!(
        has_words(&kit, "Rewards go to the refund address."),
        "an empty reward address means the refund address"
    );
    assert!(has_words(&kit, "yQKxq1Do8XrLEJrHb2ngo9tWazbFJ48gis"));
    assert!(has_words(&kit, &"8f".repeat(48)), "the operator key");
    assert!(has_words(&kit, "203.0.113.24:19999"));
    assert!(has_words(&kit, "5.25%"), "525 basis points");
    assert!(has_words(&kit, "50 blocks"));
    assert!(has_words(&kit, &crate::format::balance(500_000_000)));
    assert!(has_words(&kit, &crate::format::balance(50_000_000_000)));
    assert!(has_words(&kit, &crate::format::balance(24_999_999_000)));
    assert!(has_words(&kit, &crate::format::balance(1_000)));
    assert!(has_words(&kit, "0 of 2"));
    assert!(has_words(&kit, "yXjHD8tgFUZgpiggb7xZoJ1JndNkYLQ395"));
    assert!(enabled(&kit, "Sign consent"));
    assert_eq!(buttons(&kit, "Sign funding"), 0);
    drop(kit);
    drop(_turn);

    let (_turn, kit) = demo_app("proposal-draft", "en");
    assert!(has_words(&kit, "Draft"));
    assert!(has_words(&kit, "The conditions are not fixed yet."));
    assert!(has_words(&kit, "Signing is not available yet."));
    assert_eq!(buttons(&kit, "Sign consent"), 0);
    assert_eq!(buttons(&kit, "Sign funding"), 0);
    drop(kit);
    drop(_turn);

    let (_turn, kit) = demo_app("proposal-signed", "en");
    assert!(has_words(&kit, "Signing stage"));
    assert!(has_words(&kit, "1 of 2"));
    assert!(has_words(
        &kit,
        "You already signed the consent for this proposal."
    ));
    assert_eq!(buttons(&kit, "Sign consent"), 0);
    drop(kit);
    drop(_turn);

    let (_turn, kit) = demo_app("proposal-combined", "en");
    assert!(has_words(&kit, "Combined"));
    assert!(has_words(&kit, "Sign funding"));
    assert_eq!(buttons(&kit, "Sign consent"), 0);
    assert!(enabled(&kit, "Sign funding"));
    drop(kit);
    drop(_turn);

    for (preset, stage) in [
        ("proposal-complete", "Funding signed"),
        ("proposal-broadcast", "Broadcast"),
    ] {
        let (_turn, kit) = demo_app(preset, "en");
        assert!(has_words(&kit, stage), "{preset}");
        assert_eq!(buttons(&kit, "Sign consent"), 0, "{preset}");
        assert_eq!(buttons(&kit, "Sign funding"), 0, "{preset}");
        drop(kit);
        drop(_turn);
    }

    let (_turn, kit) = demo_app("proposal-stranger", "en");
    assert!(has_words(
        &kit,
        "This wallet does not own a share of this proposal."
    ));
    assert_eq!(buttons(&kit, "Sign consent"), 0);
    assert_eq!(buttons(&kit, "Sign funding"), 0);
    drop(kit);
    drop(_turn);

    let (_turn, kit) = demo_app("proposal-edited", "en");
    assert!(has_words(
        &kit,
        "This proposal was edited after it was copied."
    ));
    assert!(enabled(&kit, "Open another file"));
    assert_eq!(buttons(&kit, "Sign consent"), 0);
    assert_eq!(buttons(&kit, "Sign funding"), 0);
    drop(kit);
    drop(_turn);

    let (_turn, kit) = demo_app("proposal-zero-penalty", "en");
    assert!(has_words(&kit, "There is no early exit penalty"));
    drop(kit);
    drop(_turn);

    let (_turn, kit) = demo_app("proposal-open-empty", "en");
    assert!(has_words(&kit, "Choose file"));
    assert!(has_words(&kit, BANNER));
    drop(kit);
    drop(_turn);

    let (_turn, kit) = demo_app("proposal-open-loading", "en");
    assert!(has_words(&kit, "Checking the proposal"));
    assert!(has_words(&kit, "shared-proposal.json"));
    drop(kit);
    drop(_turn);

    let (_turn, kit) = demo_app("proposal-error", "en");
    assert!(has_words(&kit, "The proposal file could not be read."));
    assert!(has_words(&kit, "Choose file"));
    drop(kit);
    drop(_turn);
}

/// N2: consent and funding are different signatures with different consequences; an empty
/// password cannot sign, Enter does not sign, a wrong password clears the field and returns
/// the focus, and the saved previews stay local.
#[test]
fn n2_separates_consent_from_funding_and_guards_the_password() {
    let (_turn, mut kit) = demo_app("proposal-frozen", "en");
    shared_click(&mut kit, "Sign consent");
    assert!(has_words(&kit, "Sign consent"));
    assert!(has_words(
        &kit,
        "Signing the consent confirms the conditions with your owner key."
    ));
    assert!(!has_words(
        &kit,
        "Signing the funding signs only your own inputs."
    ));
    assert!(has_words(&kit, "Wallet password"));
    assert!(!enabled(&kit, "Sign consent"), "an empty field cannot sign");
    assert!(has_words(&kit, "Enter your wallet password to sign."));
    // Enter in the field does not sign.
    kit.query_all_by_role(Role::PasswordInput)
        .next()
        .expect("password field")
        .click();
    kit.run_steps(2);
    enter(&mut kit);
    assert!(has_words(&kit, "Wallet password"));
    assert!(!has_words(&kit, "Signing…"));
    assert!(!has_words(&kit, "The consent is signed."));
    // A wrong password: the message under the field, the field cleared, the focus back.
    type_password(&mut kit, "wrong");
    shared_click(&mut kit, "Sign consent");
    assert!(has_words(&kit, "Wrong password"));
    assert_eq!(shared_password(&kit), "");
    assert_eq!(focused(&kit).as_deref(), Some("Wallet password"));
    assert!(!has_words(&kit, "The consent is signed."));
    // The right one: local waiting, then the saved preview.
    type_password(&mut kit, "demo");
    shared_click(&mut kit, "Sign consent");
    wait_for(&mut kit, "consent saved", |kit| {
        has_words(kit, "The consent is signed.")
    });
    assert!(has_words(&kit, BANNER));
    assert!(has_words(&kit, "shared-proposal-consent-signed.json"));
    assert_eq!(buttons(&kit, "Sign consent"), 0);
    assert_eq!(buttons(&kit, "Back to masternodes"), 1);
    drop(kit);
    drop(_turn);

    let (_turn, mut kit) = demo_app("proposal-combined", "en");
    shared_click(&mut kit, "Sign funding");
    assert!(has_words(&kit, "Sign funding"));
    assert!(has_words(
        &kit,
        "Signing the funding signs only your own inputs."
    ));
    assert!(!has_words(
        &kit,
        "Signing the consent confirms the conditions with your owner key."
    ));
    assert!(!enabled(&kit, "Sign funding"));
    kit.query_all_by_role(Role::PasswordInput)
        .next()
        .expect("password field")
        .click();
    kit.run_steps(2);
    enter(&mut kit);
    assert!(!has_words(&kit, "Signing…"));
    type_password(&mut kit, "wrong");
    shared_click(&mut kit, "Sign funding");
    assert!(has_words(&kit, "Wrong password"));
    assert_eq!(shared_password(&kit), "");
    type_password(&mut kit, "demo");
    shared_click(&mut kit, "Sign funding");
    wait_for(&mut kit, "funding saved", |kit| {
        has_words(kit, "The funding signature is added.")
    });
    assert!(has_words(&kit, BANNER));
    assert!(has_words(&kit, "shared-proposal-funding-signed.json"));
    assert_eq!(buttons(&kit, "Sign funding"), 0);
    assert_eq!(buttons(&kit, "Back to masternodes"), 1);
    drop(kit);
    drop(_turn);

    let (_turn, kit) = demo_app("proposal-consent-zero-penalty", "en");
    assert!(has_words(&kit, "There is no early exit penalty"));
    assert!(has_words(&kit, "Wallet password"));
    assert!(!enabled(&kit, "Sign consent"));
    drop(kit);
    drop(_turn);

    let (_turn, kit) = demo_app("proposal-consent-waiting", "en");
    assert!(has_words(&kit, "Signing…"));
    assert_eq!(buttons(&kit, "Sign consent"), 0);
    assert!(has_words(&kit, BANNER));
    drop(kit);
    drop(_turn);

    let (_turn, kit) = demo_app("proposal-funding-waiting", "en");
    assert!(has_words(&kit, "Signing…"));
    assert_eq!(buttons(&kit, "Sign funding"), 0);
    drop(kit);
    drop(_turn);

    let (_turn, kit) = demo_app("proposal-consent-changed", "en");
    assert!(has_words(
        &kit,
        "The shared proposal has changed. Open the new copy."
    ));
    assert!(!enabled(&kit, "Sign consent"));
    drop(kit);
    drop(_turn);

    let (_turn, kit) = demo_app("proposal-funding-error", "en");
    assert!(has_words(
        &kit,
        "The shared proposal's fee has changed. Open the new copy."
    ));
    assert!(!enabled(&kit, "Sign funding"));
    drop(kit);
    drop(_turn);

    let (_turn, kit) = demo_app("proposal-consent-saved", "en");
    assert!(has_words(&kit, "The consent is signed."));
    assert!(has_words(&kit, "Nothing was sent to the network."));
    assert!(has_words(&kit, "shared-proposal-consent-signed.json"));
    assert_eq!(buttons(&kit, "Sign consent"), 0);
    assert_eq!(buttons(&kit, "Back to masternodes"), 1);
    drop(kit);
    drop(_turn);

    let (_turn, kit) = demo_app("proposal-funding-saved", "en");
    assert!(has_words(&kit, "The funding signature is added."));
    assert!(has_words(&kit, "Nothing was sent to the network."));
    assert!(has_words(&kit, "shared-proposal-funding-signed.json"));
    assert_eq!(buttons(&kit, "Sign funding"), 0);
    assert_eq!(buttons(&kit, "Back to masternodes"), 1);
    drop(kit);
    drop(_turn);
}

/// N3: the current reward address falls back to the refund address, validation keeps the
/// typed value, the network fee is unknown until signing, and the file stays local.
#[test]
fn n3_changes_the_reward_address_without_inventing_a_fee() {
    let (_turn, mut kit) = demo_app("shared-tools", "en");
    assert!(has_words(&kit, BANNER));
    assert!(has_words(&kit, "Current reward address"));
    assert!(has_words(&kit, REFUND));
    assert!(has_words(
        &kit,
        "Rewards now go to the share refund address."
    ));
    assert!(has_words(&kit, "Change reward address"));
    assert!(has_words(&kit, "Prepare standby exit"));
    shared_click(&mut kit, "Change reward address");
    assert!(has_words(&kit, "New reward address"));
    assert!(has_words(
        &kit,
        "Only the reward address of this share changes."
    ));
    assert!(!enabled(&kit, "Continue"));
    assert!(has_words(&kit, "Enter the new reward address to continue."));
    shared_type_into(&mut kit, "New reward address", "not-a-dash-address");
    assert!(has_words(
        &kit,
        "Enter a Dash testnet P2PKH or P2SH address."
    ));
    assert!(!enabled(&kit, "Continue"));
    assert_eq!(
        shared_field(&kit, "New reward address"),
        "not-a-dash-address"
    );
    shared_type_into(&mut kit, "New reward address", VOTING);
    assert!(has_words(
        &kit,
        "The reward address must differ from the voting address and every owner address."
    ));
    assert!(!enabled(&kit, "Continue"));
    assert_eq!(shared_field(&kit, "New reward address"), VOTING);
    shared_type_into(&mut kit, "New reward address", REFUND);
    assert!(has_words(&kit, "This is already the reward address."));
    assert!(!enabled(&kit, "Continue"));
    shared_type_into(&mut kit, "New reward address", NEW_REWARD);
    assert!(enabled(&kit, "Continue"));
    shared_click(&mut kit, "Continue");
    assert!(has_words(&kit, "Current reward address"));
    assert!(has_words(&kit, REFUND));
    assert!(has_words(&kit, "New reward address"));
    assert!(has_words(&kit, NEW_REWARD));
    assert!(has_words(&kit, "—"), "the fee is unknown until signing");
    assert!(has_words(
        &kit,
        "The network fee is calculated at signing and paid from your regular coins."
    ));
    assert!(has_words(
        &kit,
        "The wallet will save the signed update to a file."
    ));
    // Back keeps the typed address; forwarding asks for the password.
    shared_click(&mut kit, "Back");
    assert_eq!(shared_field(&kit, "New reward address"), NEW_REWARD);
    shared_click(&mut kit, "Continue");
    shared_click(&mut kit, "Continue");
    assert!(has_words(&kit, "Wallet password"));
    assert!(!enabled(&kit, "Sign and save…"));
    kit.query_all_by_role(Role::PasswordInput)
        .next()
        .expect("password field")
        .click();
    kit.run_steps(2);
    enter(&mut kit);
    assert!(!has_words(&kit, "Preparing the update"));
    type_password(&mut kit, "wrong");
    shared_click(&mut kit, "Sign and save…");
    assert!(has_words(&kit, "Wrong password"));
    assert_eq!(shared_password(&kit), "");
    assert_eq!(focused(&kit).as_deref(), Some("Wallet password"));
    type_password(&mut kit, "demo");
    shared_click(&mut kit, "Sign and save…");
    wait_for(&mut kit, "the update saved", |kit| {
        has_words(kit, "The signed update was saved on this computer.")
    });
    assert!(has_words(&kit, "It was not sent to the network."));
    assert!(has_words(&kit, "reward-update.hex"));
    assert!(has_words(&kit, "Back to share"));
    assert_eq!(buttons(&kit, "Sign and save…"), 0);
    assert_eq!(buttons(&kit, "Back to share"), 1);
    assert_eq!(buttons(&kit, "Broadcast"), 0);
    assert!(has_words(&kit, BANNER));
    drop(kit);
    drop(_turn);

    let (_turn, kit) = demo_app("shared-reward-invalid", "en");
    assert_eq!(
        shared_field(&kit, "New reward address"),
        "not-a-dash-address"
    );
    assert!(has_words(
        &kit,
        "Enter a Dash testnet P2PKH or P2SH address."
    ));
    assert!(!enabled(&kit, "Continue"));
    drop(kit);
    drop(_turn);

    let (_turn, kit) = demo_app("shared-reward-wrong-password", "en");
    assert!(has_words(&kit, NEW_REWARD));
    assert!(has_words(&kit, "Wrong password"));
    assert_eq!(focused(&kit).as_deref(), Some("Wallet password"));
    drop(kit);
    drop(_turn);

    let (_turn, kit) = demo_app("shared-reward-error", "en");
    assert!(has_words(&kit, "The file could not be saved."));
    assert!(has_words(&kit, NEW_REWARD));
    drop(kit);
    drop(_turn);

    let (_turn, kit) = demo_app("shared-reward-waiting", "en");
    assert!(has_words(&kit, "Preparing the update"));
    assert!(has_words(&kit, NEW_REWARD));
    drop(kit);
    drop(_turn);

    let (_turn, kit) = demo_app("shared-reward-saved", "en");
    assert!(has_words(
        &kit,
        "The signed update was saved on this computer."
    ));
    assert!(has_words(&kit, "reward-update.hex"));
    assert_eq!(buttons(&kit, "Sign and save…"), 0);
    assert_eq!(buttons(&kit, "Back to share"), 1);
    drop(kit);
    drop(_turn);
}

/// N4: the full and immediate variants use the fixed fee and the share's penalty; zero
/// penalty and a passed early period have no immediate variant; the signed-file warning is
/// shown before the password and again after saving.
#[test]
fn n4_prepares_standby_variants_with_the_file_warning() {
    let warning = "The file holds signed exit transactions.";
    let (_turn, mut kit) = demo_app("shared-standby-review", "en");
    assert!(has_words(&kit, BANNER));
    assert!(has_words(&kit, "Full refund"));
    assert!(has_words(&kit, "Immediate exit with penalty"));
    assert!(has_words(&kit, &crate::format::balance(25_000_000_000)));
    assert!(has_words(&kit, &crate::format::balance(24_999_999_000)));
    assert!(has_words(&kit, &crate::format::balance(24_499_999_000)));
    assert!(has_words(&kit, &crate::format::balance(500_000_000)));
    assert!(has_words(&kit, &crate::format::balance(1_000)));
    assert!(has_words(&kit, "Until block 1800000"));
    assert!(has_words(&kit, "From block 1800000"));
    assert!(has_words(&kit, "Fixed 1 000 duffs fee"));
    assert!(has_words(&kit, warning));
    assert!(enabled(&kit, "Prepare standby exit"));
    shared_click(&mut kit, "Prepare standby exit");
    assert!(has_words(&kit, "Wallet password"));
    assert!(
        has_words(&kit, warning),
        "the warning stays before the password"
    );
    assert!(!enabled(&kit, "Sign and save…"));
    kit.query_all_by_role(Role::PasswordInput)
        .next()
        .expect("password field")
        .click();
    kit.run_steps(2);
    enter(&mut kit);
    assert!(!has_words(&kit, "Preparing the standby exit"));
    type_password(&mut kit, "wrong");
    shared_click(&mut kit, "Sign and save…");
    assert!(has_words(&kit, "Wrong password"));
    assert_eq!(shared_password(&kit), "");
    assert_eq!(focused(&kit).as_deref(), Some("Wallet password"));
    type_password(&mut kit, "demo");
    shared_click(&mut kit, "Sign and save…");
    wait_for(&mut kit, "the standby file saved", |kit| {
        has_words(kit, "The standby file was saved on this computer.")
    });
    assert!(has_words(&kit, "Nothing was sent to the network."));
    assert!(has_words(&kit, "standby-dissolution.txt"));
    assert!(
        has_words(&kit, warning),
        "the warning is repeated after saving"
    );
    assert!(has_words(&kit, "Send it to the network yourself"));
    assert!(has_words(&kit, "Back to share"));
    assert_eq!(buttons(&kit, "Sign and save…"), 0);
    assert_eq!(buttons(&kit, "Back to share"), 1);
    assert_eq!(buttons(&kit, "Broadcast"), 0);
    assert!(has_words(&kit, BANNER));
    drop(kit);
    drop(_turn);

    let (_turn, kit) = demo_app("shared-standby-zero-penalty", "en");
    assert!(has_words(&kit, "There is no early exit penalty"));
    assert!(has_words(
        &kit,
        "Only the full refund variant is included in the file."
    ));
    assert!(has_words(&kit, "Full refund"));
    assert!(!has_words(&kit, "Immediate exit with penalty"));
    assert!(has_words(&kit, &crate::format::balance(24_999_999_000)));
    drop(kit);
    drop(_turn);

    let (_turn, kit) = demo_app("shared-standby-after-early", "en");
    assert!(has_words(
        &kit,
        "The early period has passed (block 1284012)."
    ));
    assert!(has_words(&kit, "Not applied"));
    assert!(
        !has_words(&kit, "Until block"),
        "no future-facing block line"
    );
    assert!(has_words(&kit, "Available now"));
    assert!(has_words(&kit, "Full refund"));
    assert!(!has_words(&kit, "Immediate exit with penalty"));
    assert!(has_words(&kit, &crate::format::balance(24_999_999_000)));
    drop(kit);
    drop(_turn);

    let (_turn, kit) = demo_app("shared-standby-password", "en");
    assert!(has_words(&kit, "Wallet password"));
    assert!(has_words(&kit, warning));
    assert!(!enabled(&kit, "Sign and save…"));
    drop(kit);
    drop(_turn);

    let (_turn, kit) = demo_app("shared-standby-wrong-password", "en");
    assert!(has_words(&kit, "Wrong password"));
    assert!(has_words(&kit, warning));
    assert_eq!(focused(&kit).as_deref(), Some("Wallet password"));
    drop(kit);
    drop(_turn);

    let (_turn, kit) = demo_app("shared-standby-error", "en");
    assert!(has_words(&kit, "The file could not be saved."));
    assert!(has_words(&kit, warning));
    drop(kit);
    drop(_turn);

    let (_turn, kit) = demo_app("shared-standby-waiting", "en");
    assert!(has_words(&kit, "Preparing the standby exit"));
    assert!(has_words(&kit, warning));
    drop(kit);
    drop(_turn);

    let (_turn, kit) = demo_app("shared-standby-saved", "en");
    assert!(has_words(
        &kit,
        "The standby file was saved on this computer."
    ));
    assert!(has_words(&kit, "standby-dissolution.txt"));
    assert!(has_words(&kit, warning));
    drop(kit);
    drop(_turn);
}

/// Escape and Back make the same safe step back; the password is cleared; reopening starts
/// clean; the banner is on every one of the 39 participation presets.
#[test]
fn back_escape_and_the_constant_banner_hold_in_every_preset() {
    let (_turn, mut kit) = demo_app("proposal-frozen", "en");
    kit.key_press(Key::Escape);
    kit.run_steps(3);
    assert!(!has_words(&kit, BANNER), "Escape returns to the nodes");
    assert!(enabled(&kit, "Open proposal"));
    shared_click(&mut kit, "Open proposal");
    assert!(has_words(&kit, BANNER));
    assert!(has_words(&kit, "Choose file"));
    shared_click(&mut kit, "Back");
    assert!(!has_words(&kit, BANNER));
    drop(kit);
    drop(_turn);

    let (_turn, mut kit) = demo_app("proposal-frozen", "en");
    shared_click(&mut kit, "Sign consent");
    type_password(&mut kit, "demo");
    kit.key_press(Key::Escape);
    kit.run_steps(3);
    assert!(has_words(&kit, "Proposal conditions"));
    assert!(!has_words(&kit, "Wallet password"));
    shared_click(&mut kit, "Sign consent");
    assert_eq!(shared_password(&kit), "", "the password was cleared");
    drop(kit);
    drop(_turn);

    for preset in [
        "proposal-open-empty",
        "proposal-open-loading",
        "proposal-draft",
        "proposal-frozen",
        "proposal-signed",
        "proposal-combined",
        "proposal-complete",
        "proposal-broadcast",
        "proposal-stranger",
        "proposal-edited",
        "proposal-zero-penalty",
        "proposal-error",
        "proposal-stale",
        "proposal-fee-stale",
        "proposal-frozen-hidden",
        "proposal-consent-password",
        "proposal-consent-waiting",
        "proposal-consent-saved",
        "proposal-consent-wrong-password",
        "proposal-consent-changed",
        "proposal-consent-zero-penalty",
        "proposal-funding-password",
        "proposal-funding-waiting",
        "proposal-funding-saved",
        "proposal-funding-error",
        "proposal-funding-zero-penalty",
        "proposal-funding-wrong-password",
        "shared-tools",
        "shared-reward-input",
        "shared-reward-invalid",
        "shared-reward-current",
        "shared-reward-voting",
        "shared-reward-review",
        "shared-reward-password",
        "shared-reward-waiting",
        "shared-reward-saved",
        "shared-reward-wrong-password",
        "shared-reward-error",
        "shared-standby-review",
        "shared-standby-review-hidden",
        "shared-standby-review-bottom",
        "shared-standby-after-early",
        "shared-standby-zero-penalty",
        "shared-standby-not-cover",
        "shared-standby-password",
        "shared-standby-waiting",
        "shared-standby-saved",
        "shared-standby-wrong-password",
        "shared-standby-error",
    ] {
        let (_turn, kit) = demo_app(preset, "en");
        assert!(has_words(&kit, BANNER), "the example banner is on {preset}");
        drop(kit);
        drop(_turn);
    }
}

/// RTL (Arabic), light theme and 800×440: each representative screen keeps its localized
/// example banner and main action, and draws no cut or overlapping words.
#[test]
fn representative_screens_fit_800x440_in_arabic_light_theme() {
    for (preset, action) in [
        ("proposal-frozen", "Sign consent"),
        ("proposal-consent-password", "Sign consent"),
        ("proposal-funding-password", "Sign funding"),
        ("shared-reward-review", "Continue"),
        ("shared-standby-review", "Prepare standby exit"),
    ] {
        let (_turn, mut kit) = demo_app_with_args(preset, "ar", &["--theme", "light"]);
        kit.set_size(egui::vec2(800.0, 440.0));
        kit.run_steps(3);
        assert_eq!(crate::i18n::current().code(), "ar");
        assert!(crate::i18n::rtl());
        let banner = crate::i18n::t(BANNER).into_owned();
        let action = crate::i18n::spoken(action);
        assert!(
            has_words(&kit, &banner),
            "{preset}: the Arabic example banner is visible"
        );
        assert!(has_words(&kit, &action), "{preset}: «{action}»");
        let trouble = super::smallest_window::text_trouble(&kit);
        assert!(
            trouble.is_empty(),
            "{preset} in Arabic, light, 800×440: {trouble:#?}"
        );
        drop(kit);
        drop(_turn);
    }
}

/// «Hide amounts» masks the participation sums and percentages like the rest of the wallet.
#[test]
fn hidden_amounts_mask_the_participation_sums() {
    let (_turn, mut kit) = demo_app("proposal-frozen", "en");
    kit.state_mut().settings.set("hide-amounts", true);
    kit.run_steps(3);
    assert!(has_words(&kit, "•••• DASH"));
    assert!(!has_words(&kit, &crate::format::amount(25_000_000_000)));
    assert!(has_words(&kit, "Share 1 of 2 · ••••"));
    assert!(!has_words(&kit, "Share 1 of 2 · 25%"));
    drop(kit);
    drop(_turn);

    let (_turn, mut kit) = demo_app("shared-standby-review", "en");
    kit.state_mut().settings.set("hide-amounts", true);
    kit.run_steps(3);
    assert!(has_words(&kit, "•••• DASH"));
    assert!(!has_words(&kit, &crate::format::amount(24_999_999_000)));
    drop(kit);
    drop(_turn);
}

fn node_rect(kit: &Kit, node: &egui_kittest::Node<'_>) -> Option<egui::Rect> {
    let ppp = kit.ctx.pixels_per_point();
    let b = node.accesskit_node().bounding_box()?;
    Some(egui::Rect::from_min_max(
        egui::pos2(b.x0 as f32 / ppp, b.y0 as f32 / ppp),
        egui::pos2(b.x1 as f32 / ppp, b.y1 as f32 / ppp),
    ))
}

fn visible_rect(kit: &Kit, r: egui::Rect) -> bool {
    r.width() > 0.5 && r.height() > 0.5 && kit.ctx.content_rect().expand(1.0).contains_rect(r)
}

fn text_rect(kit: &Kit, part: &str) -> Option<egui::Rect> {
    kit.query_all_by(|n| {
        n.label().is_some_and(|l| says(&l, part)) || n.value().is_some_and(|v| says(&v, part))
    })
    .filter_map(|n| node_rect(kit, &n))
    .find(|r| r.width() > 0.5 && r.height() > 0.5)
}

fn visible_text(kit: &Kit, part: &str) -> bool {
    text_rect(kit, part).is_some_and(|r| visible_rect(kit, r))
}

fn visible_role(kit: &Kit, role: Role, name: Option<&str>) -> bool {
    kit.query_all_by(|n| {
        n.role() == role
            && match name {
                Some(name) => n.label().as_deref() == Some(name),
                None => true,
            }
    })
    .filter_map(|n| node_rect(kit, &n))
    .any(|r| visible_rect(kit, r))
}

fn visible_button(kit: &Kit, name: &str) -> bool {
    visible_role(kit, Role::Button, Some(name))
}

fn set_window(kit: &mut Kit, width: f32, height: f32) {
    kit.set_size(egui::vec2(width, height));
    kit.run_steps(3);
}

const SIZES: [(f32, f32); 3] = [(800.0, 440.0), (1024.0, 768.0), (1280.0, 800.0)];

/// M-1/M-2: on every window size the password field, its status or error, the sign button and
/// the zero-penalty warning (when present) are in the window at once, not only in the tree.
#[test]
fn n2_signing_controls_and_warnings_are_visible_without_scrolling() {
    for (preset, action) in [
        ("proposal-consent-password", "Sign consent"),
        ("proposal-funding-password", "Sign funding"),
        ("proposal-consent-wrong-password", "Sign consent"),
        ("proposal-funding-wrong-password", "Sign funding"),
        ("proposal-consent-zero-penalty", "Sign consent"),
        ("proposal-funding-zero-penalty", "Sign funding"),
    ] {
        for (width, height) in SIZES {
            let (_turn, mut kit) = demo_app(preset, "en");
            set_window(&mut kit, width, height);
            let case = format!("{preset} at {width}x{height}");
            assert!(
                visible_role(&kit, Role::PasswordInput, None),
                "{case}: the password field is in the window"
            );
            assert!(
                visible_button(&kit, action),
                "{case}: «{action}» is in the window"
            );
            if preset.contains("wrong-password") {
                assert!(
                    visible_text(&kit, "Wrong password"),
                    "{case}: the error is under the field in the window"
                );
            } else {
                assert!(
                    visible_text(&kit, "Enter your wallet password to sign."),
                    "{case}: the reason is in the window"
                );
            }
            if preset.contains("zero-penalty") {
                assert!(
                    visible_text(&kit, "There is no early exit penalty"),
                    "{case}: the warning is in the window with the field"
                );
            }
            drop(kit);
            drop(_turn);
        }
    }

    for preset in ["proposal-consent-waiting", "proposal-funding-waiting"] {
        for (width, height) in SIZES {
            let (_turn, mut kit) = demo_app(preset, "en");
            set_window(&mut kit, width, height);
            assert!(
                visible_text(&kit, "Signing…"),
                "{preset} at {width}x{height}: the waiting status is in the window"
            );
            drop(kit);
            drop(_turn);
        }
    }

    for (preset, message) in [
        (
            "proposal-consent-changed",
            "The shared proposal has changed. Open the new copy.",
        ),
        (
            "proposal-funding-error",
            "The shared proposal's fee has changed. Open the new copy.",
        ),
    ] {
        for (width, height) in SIZES {
            let (_turn, mut kit) = demo_app(preset, "en");
            set_window(&mut kit, width, height);
            let case = format!("{preset} at {width}x{height}");
            assert!(
                visible_text(&kit, message),
                "{case}: the error is in the window"
            );
            assert!(
                visible_button(&kit, "Open another file"),
                "{case}: «Open another file» is in the window"
            );
            assert!(
                !has_words(&kit, "Wallet password"),
                "{case}: no password field"
            );
            drop(kit);
            drop(_turn);
        }
    }

    // The full details stay reachable from the compact summary.
    let (_turn, mut kit) = demo_app("proposal-consent-password", "en");
    shared_click(&mut kit, "Details");
    assert!(has_words(&kit, "Session ID"));
    assert!(has_words(&kit, "Hide details"));
    shared_click(&mut kit, "Hide details");
    assert!(!has_words(&kit, "Session ID"));
    drop(kit);
    drop(_turn);
}

/// M-3: a changed proposal or fee stays blocked after «Back» or Escape until another file is
/// loaded, and the blocked review offers «Open another file» instead of signing.
#[test]
fn stale_proposal_stays_blocked_until_another_file_is_loaded() {
    for (preset, message) in [
        (
            "proposal-consent-changed",
            "The shared proposal has changed. Open the new copy.",
        ),
        (
            "proposal-funding-error",
            "The shared proposal's fee has changed. Open the new copy.",
        ),
    ] {
        let (_turn, mut kit) = demo_app(preset, "en");
        shared_click(&mut kit, "Back");
        assert!(has_words(&kit, "Proposal conditions"), "{preset}");
        assert!(has_words(&kit, message), "{preset}: stale notice on N1");
        assert_eq!(buttons(&kit, "Sign consent"), 0, "{preset}: consent locked");
        assert_eq!(buttons(&kit, "Sign funding"), 0, "{preset}: funding locked");
        assert!(enabled(&kit, "Open another file"), "{preset}");
        shared_click(&mut kit, "Open another file");
        wait_for(&mut kit, "a new file unlocks signing", |kit| {
            enabled(kit, "Sign consent") && !has_words(kit, message)
        });
        drop(kit);
        drop(_turn);
    }

    let (_turn, mut kit) = demo_app("proposal-consent-changed", "en");
    kit.key_press(Key::Escape);
    kit.run_steps(3);
    assert!(has_words(&kit, "Proposal conditions"));
    assert!(has_words(
        &kit,
        "The shared proposal has changed. Open the new copy."
    ));
    assert_eq!(buttons(&kit, "Sign consent"), 0);
    assert_eq!(buttons(&kit, "Sign funding"), 0);
    drop(kit);
    drop(_turn);

    for (preset, message) in [
        (
            "proposal-stale",
            "The shared proposal has changed. Open the new copy.",
        ),
        (
            "proposal-fee-stale",
            "The shared proposal's fee has changed. Open the new copy.",
        ),
    ] {
        let (_turn, kit) = demo_app(preset, "en");
        assert!(has_words(&kit, message), "{preset}");
        assert_eq!(buttons(&kit, "Sign consent"), 0, "{preset}");
        assert_eq!(buttons(&kit, "Sign funding"), 0, "{preset}");
        assert!(enabled(&kit, "Open another file"), "{preset}");
        drop(kit);
        drop(_turn);
    }
}

/// M-5: a draft marks its shares/terms as draft and warns at the top; an already signed share
/// says so in the upper part of the review before the general details.
#[test]
fn draft_and_signed_warnings_are_in_the_first_screen() {
    let (_turn, mut kit) = demo_app("proposal-draft", "en");
    set_window(&mut kit, 800.0, 440.0);
    assert!(visible_text(&kit, "The conditions are not fixed yet."));
    assert!(has_words(&kit, "Shares · Draft"));
    assert!(has_words(&kit, "Conditions · Draft"));
    assert!(has_words(&kit, "Contributions · Draft"));
    drop(kit);
    drop(_turn);

    let (_turn, mut kit) = demo_app("proposal-signed", "en");
    set_window(&mut kit, 800.0, 440.0);
    let signed = text_rect(
        &kit,
        "You already signed the consent for this proposal. Send the file back to the coordinator.",
    )
    .expect("the signed status");
    assert!(
        visible_rect(&kit, signed),
        "the signed status is in the first screen: {signed:?}"
    );
    let details = text_rect(&kit, "Session ID").expect("the identity details");
    assert!(
        signed.top() < details.top(),
        "the signed status stands above the details: {signed:?} vs {details:?}"
    );
    assert_eq!(buttons(&kit, "Sign consent"), 0);
    drop(kit);
    drop(_turn);
}

/// M-6 and S-3: save errors name the next step, and the added states (funding zero penalty and
/// wrong password, reward validation, standby not-cover, hidden amounts, scrolled action) work.
#[test]
fn added_states_and_save_error_next_steps_are_covered() {
    let (_turn, kit) = demo_app("shared-reward-error", "en");
    assert!(has_words(
        &kit,
        "The file could not be saved. Choose another folder or enter the password and try again."
    ));
    drop(kit);
    drop(_turn);

    let (_turn, kit) = demo_app("shared-standby-error", "en");
    assert!(has_words(
        &kit,
        "The file could not be saved. Choose another folder or enter the password and try again."
    ));
    drop(kit);
    drop(_turn);

    for lang in ["de", "fr", "ar"] {
        {
            let (_turn, mut kit) = demo_app("shared-reward-error", lang);
            set_window(&mut kit, 800.0, 440.0);
            let line = crate::i18n::t(
                "The file could not be saved. Choose another folder or enter the password and try again.",
            )
            .into_owned();
            assert!(has_words(&kit, &line), "{lang}: the localized next step");
        }
        {
            let (_turn, mut kit) = demo_app("shared-standby-error", lang);
            set_window(&mut kit, 800.0, 440.0);
            let line = crate::i18n::t(
                "The file could not be saved. Choose another folder or enter the password and try again.",
            )
            .into_owned();
            assert!(has_words(&kit, &line), "{lang}: the localized next step");
        }
    }

    let (_turn, kit) = demo_app("proposal-funding-zero-penalty", "en");
    assert!(has_words(&kit, "There is no early exit penalty"));
    assert!(has_words(&kit, "Wallet password"));
    drop(kit);
    drop(_turn);

    let (_turn, kit) = demo_app("proposal-funding-wrong-password", "en");
    assert!(has_words(&kit, "Wrong password"));
    assert_eq!(focused(&kit).as_deref(), Some("Wallet password"));
    drop(kit);
    drop(_turn);

    let (_turn, kit) = demo_app("shared-reward-current", "en");
    assert!(has_words(&kit, "This is already the reward address."));
    assert!(!enabled(&kit, "Continue"));
    drop(kit);
    drop(_turn);

    let (_turn, kit) = demo_app("shared-reward-voting", "en");
    assert!(has_words(
        &kit,
        "The reward address must differ from the voting address and every owner address."
    ));
    assert!(!enabled(&kit, "Continue"));
    drop(kit);
    drop(_turn);

    let (_turn, kit) = demo_app("shared-standby-not-cover", "en");
    assert!(has_words(
        &kit,
        "The share amount does not cover the penalty and the fee."
    ));
    assert!(!enabled(&kit, "Prepare standby exit"));
    drop(kit);
    drop(_turn);

    let (_turn, mut kit) = demo_app("shared-standby-review-bottom", "en");
    set_window(&mut kit, 800.0, 440.0);
    assert!(
        visible_button(&kit, "Prepare standby exit"),
        "the scrolled review shows its action"
    );
    drop(kit);
    drop(_turn);

    for (preset, amount) in [
        ("proposal-frozen-hidden", 25_000_000_000_i64),
        ("shared-standby-review-hidden", 24_999_999_000_i64),
    ] {
        let (_turn, kit) = demo_app(preset, "en");
        assert!(has_words(&kit, "•••• DASH"), "{preset}");
        assert!(
            !has_words(&kit, &crate::format::amount(amount)),
            "{preset}: the amount is hidden"
        );
        drop(kit);
        drop(_turn);
    }
}

/// Waiting states keep one named Tab stop (the waiting status), with no action button to
/// repeat the command or leave the step.
#[test]
fn waiting_states_keep_a_named_tab_stop() {
    for (preset, status) in [
        ("proposal-open-loading", "Checking the proposal…"),
        ("proposal-consent-waiting", "Signing…"),
        ("proposal-funding-waiting", "Signing…"),
        ("shared-reward-waiting", "Preparing the update…"),
        ("shared-standby-waiting", "Preparing the standby exit…"),
    ] {
        let (_turn, mut kit) = demo_app(preset, "en");
        tab(&mut kit, false);
        kit.run_steps(2);
        assert_eq!(
            focused(&kit).as_deref(),
            Some(status),
            "{preset}: the waiting status is the Tab stop"
        );
        enter(&mut kit);
        kit.run_steps(2);
        assert!(
            has_words(&kit, status),
            "{preset} stays waiting after Enter"
        );
        assert_eq!(buttons(&kit, "Sign consent"), 0, "{preset}");
        assert_eq!(buttons(&kit, "Sign funding"), 0, "{preset}");
        assert_eq!(buttons(&kit, "Sign and save…"), 0, "{preset}");
        drop(kit);
        drop(_turn);
    }
}

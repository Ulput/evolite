//! On the demo core: «Masternodes» (S1–S5) — the menu item only for a
//! wallet with masternodes, after «Tokens»; a card per node with what is known and «—» for what
//! is not; a node found by a voting key without payouts or collateral; each status with its
//! words; the fade in a low menu; the header in place while the cards scroll.

use super::*;
use crate::screens::Screen;
use crate::screens::sidebar::menu_more_below;

/// The app on `preset` at `size`, the wallet's masternodes in the snapshot.
fn at(preset: &str, lang: &str, size: egui::Vec2) -> (std::sync::MutexGuard<'static, ()>, Kit) {
    let (turn, mut kit) = demo_app(preset, lang);
    kit.set_size(size);
    wait_for(&mut kit, "the masternodes", |kit| {
        kit.state()
            .snapshot
            .as_ref()
            .and_then(|s| s.wallet.as_ref())
            .is_some_and(|w| !w.masternodes.is_empty())
    });
    kit.run_steps(4);
    (turn, kit)
}

/// The menu item named `name`, if it is drawn.
fn menu_item_at(kit: &Kit, name: &str) -> Option<egui::Rect> {
    kit.query_all_by(|n| n.role() == Role::Button && n.label().as_deref() == Some(name))
        .map(|n| n.rect())
        .min_by(|a, b| a.left().total_cmp(&b.left()))
}

/// What a node says: a label's words are its value, a named widget's its label.
fn node_says(n: &egui_kittest::kittest::AccessKitNode<'_>) -> Option<String> {
    n.label().or_else(|| n.value())
}

/// How many nodes begin with `part`.
fn count(kit: &Kit, part: &str) -> usize {
    kit.query_all_by(|n| node_says(n).is_some_and(|l| l.starts_with(part)))
        .count()
}

/// No masternodes, no item; with them the item stands right after «Tokens» and opens
/// the section. Mutant: the item always pushed — the first assert is red.
#[test]
fn the_item_is_there_only_with_masternodes_after_tokens() {
    let (turn, mut kit) = demo_app("overview", "en");
    kit.set_size(egui::vec2(1280.0, 800.0));
    kit.run_steps(4);
    assert!(
        menu_item_at(&kit, "Masternodes").is_none(),
        "no masternodes, no item"
    );
    drop(kit);
    drop(turn);

    let (_turn, mut kit) = at("masternodes", "en", egui::vec2(1280.0, 800.0));
    let tokens = menu_item_at(&kit, "Tokens").expect("Tokens");
    let nodes = menu_item_at(&kit, "Masternodes").expect("the item");
    assert!(
        (nodes.top() - tokens.bottom() - 4.0).abs() < 0.5,
        "right after «Tokens»: {tokens:?} then {nodes:?}"
    );
    kit.get_by_role_and_label(Role::Button, "Overview").click();
    kit.run_steps(3);
    kit.get_by_role_and_label(Role::Button, "Masternodes")
        .click();
    kit.run_steps(3);
    assert_eq!(kit.state().screen, Screen::Masternodes);
}

/// S1: the header with the count and the view-only line; the kinds, the
/// chips; «—» for a payout not known; the node found by a voting key has no payout, payment or
/// collateral rows and says why; every node its ProTxHash with «Copy».
#[test]
fn the_cards_say_what_is_known_and_a_dash_for_the_rest() {
    let (_turn, kit) = at("masternodes", "en", egui::vec2(1280.0, 900.0));
    assert_eq!(kit.state().screen, Screen::Masternodes);
    assert!(has_words(
        &kit,
        "View only: a node cannot be registered or its keys changed here."
    ));
    assert!(has_words(&kit, "Evonode"));
    assert_eq!(count(&kit, "Working"), 2, "two working");
    assert_eq!(count(&kit, "PoSe banned"), 1);
    assert_eq!(
        count(&kit, "Payout address: "),
        2,
        "none for the voting key's node"
    );
    assert_eq!(count(&kit, "Collateral: "), 2);
    assert_eq!(count(&kit, "ProTxHash: "), 3);
    assert!(
        has_words(&kit, "Payout address: —"),
        "the evonode's payout unknown"
    );
    assert!(has_words(&kit, "Last payment to this address: —"));
    assert!(has_words(&kit, "Last payment to this address: today, "));
    assert!(has_words(&kit, "Found by a voting key of this phrase"));
    assert!(has_words(
        &kit,
        "The checked list counts the node as not working."
    ));
    assert_eq!(count(&kit, "Copy: ProTxHash"), 3, "each ProTxHash copied");
}

/// The three-node preset above has three full cards. The fourth switches the screen
/// to compact rows, each opening its own details, even in a short window.
#[test]
fn four_nodes_have_compact_status_rows_with_accessible_details() {
    let (_turn, mut kit) = at("masternodes-statuses", "en", egui::vec2(800.0, 440.0));
    assert_eq!(count(&kit, "ProTxHash: "), 0);
    for (n, chip, explanation) in [
        (7, "Waiting for the list", "The registration is there;"),
        (8, "Revoked", "The operator revoked the node."),
        (9, "Out of the list", "It is no longer in the checked list:"),
        (10, "List loading", "The masternode list is still loading"),
    ] {
        let row = format!("203.0.113.{n}:19999, Masternode, {chip}");
        kit.get_by_role_and_label(Role::Button, &row).click();
        kit.run_steps(3);
        assert!(has_words(&kit, explanation), "{chip}");
        assert_eq!(count(&kit, "ProTxHash: "), 1);
        assert!(has_words(&kit, &format!("{n:02x}").repeat(32)));
        kit.get_by_role_and_label(Role::Button, &row).click();
        kit.run_steps(3);
        assert_eq!(count(&kit, "ProTxHash: "), 0);
    }
    assert_eq!(count(&kit, "Working"), 0);
}

/// In 800 × 600 the eleventh item is past the edge — the fade, Tab reaches it; in
/// 1024 × 768 all fit, no fade.
#[test]
fn in_800_by_600_the_menu_fades_and_tab_reaches_the_item() {
    let (_turn, mut kit) = at("masternodes", "en", egui::vec2(800.0, 600.0));
    assert_eq!(menu_more_below(&kit.ctx), Some(true), "the fade");
    tab_to(&mut kit, "Masternodes");
    kit.run_steps(30);
    assert_eq!(menu_more_below(&kit.ctx), Some(false), "brought into view");
    kit.set_size(egui::vec2(1024.0, 768.0));
    kit.run_steps(4);
    assert_eq!(
        menu_more_below(&kit.ctx),
        Some(false),
        "no fade at 1024 × 768"
    );
}

/// S5: in 800 × 440 the cards scroll under the header, which stays; the last ProTxHash
/// comes into view.
#[test]
fn in_800_by_440_the_cards_scroll_and_the_header_stays() {
    let (_turn, mut kit) = at("masternodes", "en", egui::vec2(800.0, 440.0));
    let header = |kit: &Kit| {
        kit.query_all_by(|n| {
            node_says(n).as_deref()
                == Some("View only: a node cannot be registered or its keys changed here.")
        })
        .next()
        .expect("the line")
        .rect()
    };
    let before = header(&kit);
    let last = |kit: &Kit| {
        kit.query_all_by(|n| node_says(n).is_some_and(|l| l.starts_with("ProTxHash: ")))
            .map(|n| n.rect())
            .max_by(|a, b| a.top().total_cmp(&b.top()))
            .expect("a ProTxHash")
    };
    assert!(last(&kit).bottom() > 440.0, "the last card past the edge");
    kit.input_mut()
        .events
        .push(egui::Event::PointerMoved(egui::pos2(450.0, 300.0)));
    kit.input_mut().events.push(egui::Event::MouseWheel {
        unit: egui::MouseWheelUnit::Point,
        delta: egui::vec2(0.0, -1000.0),
        modifiers: egui::Modifiers::NONE,
        phase: egui::TouchPhase::Move,
    });
    kit.run_steps(30);
    assert_eq!(header(&kit), before, "the header in its place");
    assert!(last(&kit).bottom() <= 440.0, "the last ProTxHash in view");
}

/// In Arabic the section opens and the ids are read as they are, not mirrored.
#[test]
fn in_arabic_the_ids_are_as_they_are() {
    let (_turn, kit) = at("masternodes", "ar", egui::vec2(1280.0, 900.0));
    assert_eq!(kit.state().screen, Screen::Masternodes);
    assert!(has_words(&kit, &"07".repeat(32)), "the ProTxHash whole");
}

/// The item in both modes: Simple and Advanced alike, it is there with masternodes and is not
/// without them.
#[test]
fn the_item_does_not_depend_on_the_mode() {
    for advanced in [false, true] {
        let (turn, mut kit) = at("masternodes", "en", egui::vec2(1280.0, 800.0));
        kit.state_mut().settings.set("advanced", advanced);
        kit.run_steps(4);
        assert!(
            menu_item_at(&kit, "Masternodes").is_some(),
            "advanced {advanced}: the item with masternodes"
        );
        drop(kit);
        drop(turn);

        let (turn, mut kit) = demo_app("overview", "en");
        kit.set_size(egui::vec2(1280.0, 800.0));
        kit.state_mut().settings.set("advanced", advanced);
        kit.run_steps(4);
        assert!(
            menu_item_at(&kit, "Masternodes").is_none(),
            "advanced {advanced}: no masternodes, no item"
        );
        drop(kit);
        drop(turn);
    }
}

/// Hidden amounts: the last payment's sum reads «••••»; when it was stays.
#[test]
fn hidden_amounts_hide_the_last_payment() {
    let (_turn, mut kit) = at("masternodes", "en", egui::vec2(1280.0, 900.0));
    let line = |kit: &Kit| {
        kit.query_all_by(|n| {
            node_says(n).is_some_and(|l| l.starts_with("Last payment to this address: today, "))
        })
        .next()
        .and_then(|n| node_says(&n.accesskit_node()))
        .expect("the paid node's line")
    };
    let seen = line(&kit);
    let sum = seen.rsplit(" · ").next().expect("the sum").to_owned();
    assert!(
        sum.contains("DASH") && !sum.contains('•'),
        "seen at first: {seen}"
    );
    kit.state_mut().settings.flip_hide_amounts();
    kit.run_steps(3);
    let hidden = line(&kit);
    assert!(hidden.contains("•••• DASH"), "«••••» instead: {hidden}");
    assert!(!hidden.contains(&sum), "the sum is not seen: {hidden}");
}

/// The section opened for a wallet without masternodes (another wallet, the node gone) leaves
/// for Overview, and the menu has no item.
#[test]
fn without_masternodes_the_section_leaves_for_overview() {
    let (_turn, mut kit) = demo_app("overview", "en");
    kit.set_size(egui::vec2(1280.0, 800.0));
    wait_for(&mut kit, "the wallet", |kit| {
        kit.state()
            .snapshot
            .as_ref()
            .is_some_and(|s| s.wallet.is_some())
    });
    kit.state_mut().screen = Screen::Masternodes;
    kit.run_steps(4);
    assert_eq!(kit.state().screen, Screen::Overview);
    assert!(menu_item_at(&kit, "Masternodes").is_none(), "no item");
}

#[test]
fn shared_exit_reviews_the_refund_before_asking_for_a_password() {
    let (_turn, mut kit) = at("masternode-share", "en", egui::vec2(1280.0, 900.0));
    kit.get_by_role_and_label(Role::Button, "Your share")
        .click();
    kit.run_steps(3);
    kit.get_by_role_and_label(Role::Button, "Prepare exit")
        .click();
    wait_for(&mut kit, "reviewed terms", |kit| {
        has_words(kit, "Share refund address")
    });
    assert!(has_words(&kit, "Early exit penalty"));
    assert!(has_words(&kit, "Amount to return"));
    kit.get_by_role_and_label(Role::Button, "Continue").click();
    kit.run_steps(3);
    assert!(has_words(&kit, "Wallet password"));
    kit.get_by_role_and_label(Role::Button, "Back").click();
    kit.run_steps(3);
    assert!(has_words(&kit, "Share refund address"));
}

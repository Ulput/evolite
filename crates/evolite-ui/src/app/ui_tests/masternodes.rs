//! On the demo core: «Masternodes» (S1–S5) — registration on testnet, existing nodes on both networks, after «Tokens»; a card per node with what is known and «—» for what
//! is not; a node found by a voting key without payouts or collateral; each status with its
//! words; the fade in a low menu; the header in place while the cards scroll.

use super::*;
use crate::screens::Screen;
use crate::screens::sidebar::menu_more_below;

/// The app on `preset` at `size`, the wallet's masternodes in the snapshot.
fn at(preset: &str, lang: &str, size: egui::Vec2) -> (std::sync::MutexGuard<'static, ()>, Kit) {
    let (turn, mut kit) = demo_app_with_args(preset, lang, &["--network", "testnet"]);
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

// The demo supplies its own network with each snapshot. Exercise mainnet
// visibility through the same snapshot override as the sidebar tests.
fn show_mainnet(kit: &mut Kit) {
    show_edited(
        kit,
        4,
        "mainnet with no nodes",
        |app| {
            app.snapshot.as_mut().expect("wallet snapshot").network = evolite_api::Network::Mainnet
        },
        |_| true,
    );
}

fn intro(kit: &Kit) -> &'static str {
    match kit.state().snapshot.as_ref().unwrap().network {
        evolite_api::Network::Testnet => "Choose “Actions” on a node to change its settings.",
        evolite_api::Network::Mainnet => {
            "View only: a node cannot be registered or its keys changed here."
        }
    }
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

/// On mainnet, no masternodes, no item; with them the item stands right after «Tokens» and opens
/// the section. Mutant: the item always pushed — the first assert is red.
#[test]
fn mainnet_requires_nodes_and_the_item_follows_tokens() {
    let (turn, mut kit) = demo_app("overview", "en");
    kit.set_size(egui::vec2(1280.0, 800.0));
    show_mainnet(&mut kit);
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

/// S1: the header with the count and the actions hint; the kinds, the
/// chips; «—» for a payout not known; the node found by a voting key has no payout, payment or
/// collateral rows and says why; every node its ProTxHash with «Copy».
#[test]
fn the_cards_say_what_is_known_and_a_dash_for_the_rest() {
    let (_turn, kit) = at("masternodes", "en", egui::vec2(1280.0, 900.0));
    assert_eq!(kit.state().screen, Screen::Masternodes);
    assert!(has_words(&kit, intro(&kit)));
    assert!(has_words(&kit, "EvoNode"));
    assert_eq!(count(&kit, "Working"), 2, "two working");
    assert_eq!(count(&kit, "Suspended (PoSe)"), 1);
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
    assert!(has_words(&kit, "Last payment to this address: unknown"));
    // The demo payment is three hours old and can fall on the previous local day.
    assert!(
        has_words(&kit, "Last payment to this address: today, ")
            || has_words(&kit, "Last payment to this address: yesterday · ")
    );
    assert!(has_words(&kit, "Found by a voting key of this phrase"));
    assert!(has_words(
        &kit,
        "The checked list counts the node as not working."
    ));
    assert_eq!(count(&kit, "Copy: ProTxHash"), 3, "each ProTxHash copied");
    assert_eq!(
        count(&kit, "Copy: Payout address"),
        1,
        "the known payout address copied"
    );
    assert_eq!(count(&kit, "Copy: Collateral"), 2, "each collateral copied");
}

/// The three-node preset above has three full cards. The fourth switches the screen
/// to compact rows, each opening its own details, even in a short window.
#[test]
fn four_nodes_have_compact_status_rows_with_accessible_details() {
    let (_turn, mut kit) = at("masternodes-statuses", "en", egui::vec2(800.0, 440.0));
    assert!(has_words(
        &kit,
        "Select a node to see its details and actions."
    ));
    assert!(!has_words(
        &kit,
        "Choose “Actions” on a node to change its settings."
    ));
    assert_eq!(count(&kit, "ProTxHash: "), 0);
    for (n, chip, explanation) in [
        (7, "Waiting for the list", "The registration is there;"),
        (8, "Revoked", "The operator revoked the node."),
        (9, "Out of the list", "It is no longer in the checked list:"),
        (
            10,
            "Status unknown",
            "The status will appear after the network check.",
        ),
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

/// In 800 × 600 the eleventh item is past the edge — the fade, Tab reaches the last item
/// (DAO); in 1024 × 768 all fit, no fade.
#[test]
fn in_800_by_600_the_menu_fades_and_tab_reaches_the_item() {
    let (_turn, mut kit) = at("masternodes", "en", egui::vec2(800.0, 600.0));
    assert_eq!(menu_more_below(&kit.ctx), Some(true), "the fade");
    tab_to(&mut kit, "DAO");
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
        kit.query_all_by(|n| node_says(n).as_deref() == Some(intro(kit)))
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
        show_mainnet(&mut kit);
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
    kit.state_mut().dev.frozen_now = Some(chrono::Local::now());
    kit.run_steps(2);
    let line = |kit: &Kit| {
        kit.query_all_by(|n| {
            node_says(n).is_some_and(|l| {
                l.starts_with("Last payment to this address: ") && l.contains(" · ")
            })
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
    assert_eq!(
        seen.split_once(" · ").unwrap().0,
        hidden.split_once(" · ").unwrap().0
    );
    assert!(hidden.contains("•••• DASH"), "«••••» instead: {hidden}");
    assert!(!hidden.contains(&sum), "the sum is not seen: {hidden}");
}

/// The mainnet section opened for a wallet without masternodes (another wallet, the node gone) leaves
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
    show_mainnet(&mut kit);
    assert_eq!(kit.state().screen, Screen::Overview);
    assert!(menu_item_at(&kit, "Masternodes").is_none(), "no item");
}

/// A shared-only wallet offers «Your share» and no «Actions» menu; the header must not send the
/// user to a control the card does not have.
#[test]
fn a_shared_only_list_does_not_point_to_an_absent_actions_menu() {
    let (_turn, kit) = at("masternode-share", "en", egui::vec2(1280.0, 900.0));
    assert_eq!(kit.state().screen, Screen::Masternodes);
    assert!(has_words(&kit, "Your share"));
    assert!(has_words(&kit, "Shared masternode"));
    assert!(has_words(&kit, "Your share: 250 of 1 000 DASH · 25 %"));
    assert!(has_words(&kit, "Participants: 3"));
    assert!(has_words(&kit, "Voting right: no voting key"));
    assert!(has_words(&kit, "Reward address: yReward8"));
    assert!(has_words(&kit, "Share refund address: yPq8"));
    assert!(has_words(&kit, "Other participants"));
    assert!(has_words(&kit, "yPeer1"));
    assert!(has_words(&kit, "yPeer2"));
    assert!(has_words(&kit, "Early period: until block "));
    assert!(has_words(&kit, "Penalty for leaving now: 5.0000 DASH"));
    for absent in [
        "Collateral:",
        "Payout address:",
        "Last payment to this address",
        "Prepare exit",
        "v24",
    ] {
        assert!(!has_words(&kit, absent), "{absent}");
    }
    assert!(
        kit.query_all_by_role_and_label(Role::Button, "Your share")
            .next()
            .is_none()
    );
    assert!(
        kit.query_all_by(|n| n.role() == Role::Button && n.label().as_deref() == Some("Actions"))
            .next()
            .is_none(),
        "the shared card has no Actions menu"
    );
    assert!(!has_words(
        &kit,
        "Choose “Actions” on a node to change its settings."
    ));
    assert!(!has_words(
        &kit,
        "Select a node to see its details and actions."
    ));
}

#[test]
fn active_share_has_two_distinct_rewards_and_no_refund() {
    let (_turn, kit) = at("masternode-share", "en", egui::vec2(1280., 900.));
    let wallet = kit
        .state()
        .snapshot
        .as_ref()
        .unwrap()
        .wallet
        .as_ref()
        .unwrap();
    let node = &wallet.masternodes[0];
    let share = node.share.as_ref().unwrap();
    assert_eq!(node.status, evolite_api::MasternodeStatus::Active);
    let [newer, older] = wallet.activity.as_slice() else {
        panic!("expected exactly two rewards");
    };
    for line in [newer, older] {
        assert!(matches!(
            &line.kind,
            evolite_api::ActivityKind::MasternodeReward { pro_tx: Some(id), matures_in: None }
                if id == &node.pro_tx
        ));
        assert_eq!(line.address, share.reward_address);
        assert_eq!(line.key, format!("core:{}", line.txid.as_deref().unwrap()));
        assert!(line.amount > 0);
    }
    assert_ne!(newer.id, older.id);
    assert_ne!(newer.key, older.key);
    assert!(newer.block.unwrap() > older.block.unwrap());
    assert!(newer.at > older.at);
}

#[test]
fn shared_card_hides_the_percentage_and_penalty_and_expires_at_the_end_block() {
    let (_turn, mut kit) = at("masternode-share", "en", egui::vec2(1280., 900.));
    kit.state_mut().settings.flip_hide_amounts();
    kit.run_steps(4);
    assert!(has_words(&kit, "Your share: •••• DASH"));
    assert!(has_words(&kit, "Penalty for leaving now: •••• DASH"));
    assert!(!has_words(&kit, "25 %"));
    assert!(!has_words(&kit, "5.0000 DASH"));
    show_edited(
        &mut kit,
        3,
        "the end block",
        |app| {
            let snap = app.snapshot.as_mut().unwrap();
            let node = &mut snap.wallet.as_mut().unwrap().masternodes[0];
            node.share.as_mut().unwrap().early_until = Some(snap.sync.headers_height);
        },
        |_| true,
    );
    assert!(!has_words(&kit, "Early period"));
    assert!(!has_words(&kit, "Penalty for leaving now"));
    assert!(has_words(&kit, "Other participants"));
}

#[test]
fn dissolved_share_keeps_the_refund_and_the_node_identifier() {
    let (_turn, kit) = at("masternode-share-dissolved", "en", egui::vec2(1280., 900.));
    for present in [
        "Dissolved",
        "Your share:",
        "Share refund address: yPq8",
        "ProTxHash: ",
        "Your refund is in",
    ] {
        assert!(has_words(&kit, present), "{present}");
    }
    for absent in [
        "Reward address:",
        "Participants:",
        "Other participants",
        "Early period",
        "Penalty for leaving now",
        "Collateral:",
    ] {
        assert!(!has_words(&kit, absent), "{absent}");
    }
}

#[test]
fn dissolved_node_only_promises_a_refund_for_its_full_hash_in_this_wallet() {
    use evolite_api::ActivityKind;

    let (_turn, mut kit) = at("masternode-share-dissolved", "en", egui::vec2(1280., 900.));
    let wallet = kit
        .state()
        .snapshot
        .as_ref()
        .unwrap()
        .wallet
        .as_ref()
        .unwrap();
    let original = wallet.masternodes[0].clone();
    let history = wallet.activity.clone();
    let hash = &original.pro_tx;
    let mut other = hash.clone();
    other.replace_range(30..32, "ab");
    assert_ne!(hash, &other);
    assert_eq!(
        crate::text::short_pro_tx(hash),
        crate::text::short_pro_tx(&other)
    );

    let check = |kit: &Kit| {
        assert!(has_words(kit, "Dissolved"));
        assert!(has_words(kit, hash));
        assert!(has_words(kit, "The shared masternode is dissolved"));
        assert!(!has_words(kit, "Your refund is in"));
    };
    show_wallet_edited(
        &mut kit,
        3,
        "own rewards, foreign refund",
        |wallet| {
            let share = wallet.masternodes[0].share.as_mut().unwrap();
            share.refund_address = Some("yForeignRefund".into());
            wallet
                .activity
                .retain(|line| matches!(&line.kind, ActivityKind::MasternodeReward { .. }));
            assert!(
                wallet
                    .activity
                    .iter()
                    .any(|line| line.address == share.reward_address)
            );
        },
        |_| true,
    );
    assert!(has_words(&kit, "Share refund address: yForeignRefund"));
    check(&kit);

    show_wallet_edited(
        &mut kit,
        3,
        "another node's refund",
        |wallet| {
            wallet.masternodes[0].clone_from(&original);
            wallet.activity.clone_from(&history);
            let refund = wallet
                .activity
                .iter_mut()
                .find_map(|line| match &mut line.kind {
                    ActivityKind::ShareRefund { pro_tx } => Some(pro_tx),
                    _ => None,
                })
                .expect("demo refund");
            refund.clone_from(&other);
        },
        |_| true,
    );
    check(&kit);

    show_wallet_edited(
        &mut kit,
        3,
        "missing history",
        |wallet| {
            wallet.activity.clear();
        },
        |_| true,
    );
    check(&kit);

    show_wallet_edited(
        &mut kit,
        3,
        "voting key only",
        |wallet| {
            let node = &mut wallet.masternodes[0];
            node.voting_only = true;
            node.share = None;
            wallet.activity.clear();
        },
        |_| true,
    );
    assert!(has_words(&kit, "Found by a voting key"));
    check(&kit);
}

#[test]
fn compact_shared_rows_put_dissolved_first_and_hide_the_percentage() {
    let (_turn, mut kit) = at("masternode-share", "en", egui::vec2(1024., 768.));
    let edit = |app: &mut App| {
        let nodes = &mut app
            .snapshot
            .as_mut()
            .unwrap()
            .wallet
            .as_mut()
            .unwrap()
            .masternodes;
        if nodes.len() == 1 {
            for n in 8..=10 {
                let mut node = nodes[0].clone();
                node.service = Some(format!("203.0.113.{n}:19999"));
                node.pro_tx = format!("{n:02x}").repeat(32);
                if n == 10 {
                    node.status = evolite_api::MasternodeStatus::Dissolved;
                }
                nodes.push(node);
            }
        }
    };
    show_edited(&mut kit, 4, "compact shares", edit, |_| true);
    assert!(has_words(&kit, "shared: 4"));
    let row = |n, status: &str| format!("203.0.113.{n}:19999, Shared, {status}, your share 25 %");
    let first = kit
        .get_by_role_and_label(Role::Button, &row(10, "Dissolved"))
        .rect();
    let active = kit
        .get_by_role_and_label(Role::Button, &row(7, "Working"))
        .rect();
    assert!(first.bottom() <= active.top());
    kit.state_mut().settings.flip_hide_amounts();
    show_edited(&mut kit, 4, "hidden shares", edit, |_| true);
    assert!(has_words(&kit, "203.0.113.10:19999, Shared, Dissolved"));
    assert!(!has_words(&kit, "25 %"));
    crate::screens::masternodes::open_node(&kit.ctx, &"09".repeat(32));
    show_edited(&mut kit, 4, "the requested share", edit, |_| true);
    assert_eq!(count(&kit, "ProTxHash: "), 1);
    assert!(has_words(&kit, &"09".repeat(32)));
    assert!(has_words(&kit, "Your share: •••• DASH"));
}

#[test]
fn shared_card_scrolls_to_the_hash_in_russian_and_arabic_at_800_by_440() {
    for lang in ["ru", "ar"] {
        for theme in ["dark", "light"] {
            let (_turn, mut kit) = demo_app_with_args(
                "masternode-share",
                lang,
                &["--network", "testnet", "--theme", theme],
            );
            kit.set_size(egui::vec2(800., 440.));
            let hash = "07".repeat(32);
            wait_for(&mut kit, "the shared node", |kit| has_words(kit, &hash));
            kit.run_steps(5);
            let rect = |kit: &Kit| {
                kit.query_all_by(|n| node_says(n).is_some_and(|s| s.contains(&hash)))
                    .next()
                    .unwrap()
                    .rect()
            };
            assert!(rect(&kit).bottom() > 440.);
            for id in ["yPeer1", "yPeer2", "yPq8", "yReward8"] {
                let row = kit
                    .query_all_by(|n| node_says(n).is_some_and(|s| s.contains(id)))
                    .next()
                    .unwrap()
                    .rect();
                assert!(
                    row.left() >= 0. && row.right() <= 800.,
                    "{lang} {theme} {row:?}"
                );
            }
            kit.hover_at(egui::pos2(430., 300.));
            kit.event(egui::Event::MouseWheel {
                unit: egui::MouseWheelUnit::Point,
                delta: egui::vec2(0., -1000.),
                modifiers: egui::Modifiers::NONE,
                phase: egui::TouchPhase::Move,
            });
            kit.run_steps(30);
            assert!(rect(&kit).bottom() <= 440., "{lang} {theme}");
        }
    }
}

#[test]
fn share_history_opens_the_refunded_node_and_masks_both_amounts() {
    // Keep the literal preset visible to the UI test map's coverage check.
    let (_turn, mut kit) = demo_app("masternode-share-history", "en");
    kit.set_size(egui::vec2(1280., 960.));
    let short = crate::text::short_pro_tx(&"07".repeat(32));
    let title = format!("Share refund {short}");
    wait_for(&mut kit, "share refund in History", |kit| {
        has_words(kit, &title)
    });
    kit.run_steps(4);
    assert_eq!(kit.state().screen, Screen::Activity);
    assert!(has_words(&kit, &title));
    assert!(has_words(&kit, &format!("Masternode reward {short}")));
    assert!(has_words(&kit, "250.0000 DASH"));
    assert!(has_words(&kit, "0.4431 DASH"));
    assert!(has_words(&kit, "0.4275 DASH"));
    kit.state_mut().settings.flip_hide_amounts();
    kit.run_steps(4);
    assert!(!has_words(&kit, "250.0000 DASH"));
    assert!(!has_words(&kit, "0.4431 DASH"));
    assert!(!has_words(&kit, "0.4275 DASH"));
    kit.query_all_by(|n| n.role() == Role::Button && n.label().is_some_and(|s| s.contains(&title)))
        .next()
        .expect("refund row")
        .click();
    kit.run_steps(5);
    assert!(has_words(&kit, "The shared masternode is dissolved"));
    assert!(has_words(&kit, "yPq8RkT2"));
    assert!(has_words(&kit, "In the CSV: Transfer-in"));
    assert!(!has_words(&kit, "250.0000 DASH"));
    kit.get_by_role_and_label(Role::Button, "Open").click();
    kit.run_steps(5);
    assert_eq!(kit.state().screen, Screen::Masternodes);
    assert!(has_words(&kit, "Dissolved"));
    assert!(has_words(&kit, &"07".repeat(32)));
    assert!(has_words(&kit, "Your refund is in"));
}

#[test]
fn shared_exit_reviews_the_refund_before_asking_for_a_password() {
    let (_turn, mut kit) = at("masternode-share-exit", "en", egui::vec2(1280.0, 900.0));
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

#[test]
fn the_reward_pilot_reviews_the_core_amount_and_delivers_the_demo_receipt() {
    let (_turn, mut kit) =
        demo_app_with_args("masternode-rewards", "en", &["--network", "testnet"]);
    wait_for(&mut kit, "a reward balance and a payout key", |kit| {
        kit.query_all_by_role_and_label(Role::Button, "Withdraw rewards")
            .next()
            .is_some()
    });
    kit.get_by_role_and_label(Role::Button, "Withdraw rewards")
        .click();
    kit.run_steps(3);
    assert!(has_words(&kit, "Receiving address in Dash Core"));
    kit.query_all_by_role(Role::TextInput)
        .last()
        .expect("amount")
        .click();
    kit.run_steps(2);
    kit.query_all_by_role(Role::TextInput)
        .last()
        .expect("amount")
        .type_text("1");
    kit.run_steps(2);
    kit.get_by_role_and_label(Role::Button, "Continue").click();
    kit.run_steps(3);
    assert!(
        has_words(&kit, "yLKU4EJxjbv8peagVRM3UykZDJoaUUrXSn"),
        "the reviewed destination is the wallet's receiving address"
    );
    assert!(has_words(&kit, "To receive in Dash Core"));
    assert!(has_words(&kit, &crate::format::amount(99_999_810)));
    kit.query_all_by_role(Role::PasswordInput)
        .next()
        .expect("password")
        .click();
    kit.run_steps(2);
    kit.query_all_by_role(Role::PasswordInput)
        .next()
        .expect("password")
        .type_text("test password");
    kit.run_steps(2);
    kit.query_all_by_role_and_label(Role::Button, "Withdraw rewards")
        .last()
        .expect("confirm")
        .click();
    wait_for(&mut kit, "proved demo result", |kit| {
        has_words(kit, "Waiting for the Platform payout")
    });
    kit.query_all_by_role_and_label(Role::Button, "Close")
        .last()
        .expect("wait dialog footer")
        .click();
    kit.run_steps(3);
    assert!(has_words(
        &kit,
        "Request accepted. The Dash Core payout is being processed."
    ));
    kit.state_mut().screen = Screen::Activity;
    wait_for(&mut kit, "the submitted withdrawal in History", |kit| {
        has_words(kit, "Masternode withdrawal")
    });
}

#[test]
fn actions_only_offer_usable_routes_and_restore_focus_on_escape() {
    let (_turn, mut kit) = at("masternodes", "en", egui::vec2(1024., 768.));
    let buttons = |node: &egui_kittest::kittest::AccessKitNode<'_>| {
        node.role() == Role::Button && node.label().as_deref() == Some("Actions")
    };
    assert_eq!(
        kit.query_all_by(buttons).count(),
        2,
        "the voting-only card has no management actions"
    );
    kit.query_all_by(buttons).next().unwrap().click();
    kit.run_steps(4);
    assert_change_unavailable(&kit);
    kit.key_press(egui::Key::Escape);
    kit.run_steps(4);
    assert!(!has_words(&kit, "Change keys and payouts"));
    assert!(
        kit.query_all_by(buttons)
            .next()
            .unwrap()
            .accesskit_node()
            .is_focused()
    );
}

#[test]
fn closing_actions_by_toggle_or_outside_click_focuses_the_second_node() {
    for toggle in [true, false] {
        let (_turn, mut kit) = at("masternodes", "en", egui::vec2(1024., 768.));
        let trigger = kit
            .query_all_by_role_and_label(Role::Button, "Actions")
            .nth(1)
            .unwrap()
            .rect()
            .center();
        click_at(&mut kit, trigger, 4);
        assert!(has_words(&kit, "Service update or revoke"));
        let outside = kit.ctx.content_rect().right_center() - egui::vec2(6., 0.);
        click_at(&mut kit, if toggle { trigger } else { outside }, 4);
        assert!(!has_words(&kit, "Service update or revoke"));
        let mut actions = kit.query_all_by_role_and_label(Role::Button, "Actions");
        assert!(!actions.next().unwrap().accesskit_node().is_focused());
        assert!(actions.next().unwrap().accesskit_node().is_focused());
    }
}

#[test]
fn closing_a_missing_nodes_dialog_does_not_focus_its_replacement() {
    let (_turn, mut kit) = at("masternode-update-explain", "en", egui::vec2(1024., 768.));
    assert!(has_words(&kit, "From this wallet you can:"));
    let replace = |app: &mut App| {
        let wallet = app.snapshot.as_mut().unwrap().wallet.as_mut().unwrap();
        let node = wallet
            .masternodes
            .iter_mut()
            .find(|node| node.status == evolite_api::MasternodeStatus::PoseBanned)
            .unwrap();
        node.pro_tx = "fe".repeat(32);
    };
    show_edited(
        &mut kit,
        4,
        "the selected node disappeared",
        replace,
        |kit| has_words(kit, "Masternode check"),
    );
    kit.key_press(egui::Key::Escape);
    draw_edited(&mut kit, 4, replace);
    assert!(!has_words(&kit, "Masternode check"));
    let actions = kit
        .query_all_by_role_and_label(Role::Button, "Actions")
        .map(|trigger| trigger.accesskit_node().is_focused())
        .collect::<Vec<_>>();
    assert_eq!(actions, [false, false]);
}

fn assert_change_unavailable(kit: &Kit) {
    assert!(
        kit.get_by_role_and_label(Role::Button, "Change keys and payouts")
            .accesskit_node()
            .is_disabled()
    );
    assert!(has_words(
        kit,
        "Changing keys and payout address is not available yet."
    ));
    assert!(!has_words(kit, "Keys and payouts"));
    assert!(!has_words(kit, "New operator public key"));
    assert!(!has_words(kit, "New payout address"));
}

#[test]
fn read_only_preset_keeps_keys_separate_from_payout() {
    let (_turn, mut kit) = at("masternode-update-keys", "en", egui::vec2(1024., 768.));
    wait_for(&mut kit, "the keys and payout card", |kit| {
        has_words(
            kit,
            "Changing keys and payout address is not available yet.",
        )
    });
    assert!(has_words(&kit, "Operator key"));
    assert!(has_words(&kit, "Voting address"));
    assert!(has_words(&kit, "Payout address"));
    assert!(has_words(&kit, "203.0.113.7:19999"));
    assert!(!has_words(&kit, "New operator public key"));
    assert!(!has_words(&kit, "New payout address"));
    assert!(
        kit.query_all_by_role_and_label(Role::Button, "Copy: Operator key")
            .next()
            .is_some()
    );
    assert!(
        kit.query_all_by_role_and_label(Role::Button, "Copy: Voting address")
            .next()
            .is_some()
    );
    assert!(
        kit.query_all_by_role_and_label(Role::Button, "Copy: Payout address")
            .next()
            .is_some()
    );
    kit.query_all_by_role_and_label(Role::Button, "Close")
        .last()
        .expect("keys dialog footer")
        .click();
    kit.run_steps(4);
    assert!(!has_words(
        &kit,
        "Changing keys and payout address is not available yet."
    ));
}

#[test]
fn service_update_or_revoke_explains_the_owner_side_alternatives() {
    let (_turn, mut kit) = at("masternodes", "en", egui::vec2(1024., 768.));
    let actions = |kit: &Kit| {
        kit.query_all_by(|n| n.role() == Role::Button && n.label().as_deref() == Some("Actions"))
            .map(|n| n.rect())
            .collect::<Vec<_>>()
    };
    // The PoSe-banned evonode has management actions but no operator service or revocation forms.
    let rows = actions(&kit);
    assert_eq!(rows.len(), 2);
    kit.query_all_by_role_and_label(Role::Button, "Actions")
        .nth(1)
        .unwrap()
        .click();
    kit.run_steps(4);
    assert!(has_words(&kit, "Change keys and payouts"));
    assert!(has_words(&kit, "Service update or revoke"));
    assert!(!has_words(&kit, "Change service"));
    assert!(!has_words(&kit, "Revoke operator key"));
    kit.get_by_role_and_label(Role::Button, "Service update or revoke")
        .click();
    kit.run_steps(4);
    assert!(has_words(
        &kit,
        "Your operator sends these from the server. This wallet does not sign them: it does not use the operator key."
    ));
    assert!(has_words(
        &kit,
        "A service update changes the IP address or port and brings a banned node back. A revocation ends the operator's role."
    ));
    assert!(has_words(
        &kit,
        "Replace the operator: Change keys and payouts gives the masternode a new operator key."
    ));
    assert!(has_words(
        &kit,
        "End the masternode: spend or move its collateral."
    ));
    assert!(!has_words(&kit, "New IP address and port"));
    assert!(!has_words(&kit, "Reason for revocation"));
    assert_change_unavailable(&kit);
    kit.query_all_by_role_and_label(Role::Button, "Close")
        .last()
        .expect("keys card footer")
        .click();
    kit.run_steps(4);
    assert!(!has_words(
        &kit,
        "Changing keys and payout address is not available yet."
    ));
    let trigger = kit
        .query_all_by_role_and_label(Role::Button, "Actions")
        .nth(1)
        .unwrap();
    assert!(trigger.accesskit_node().is_focused());
}

#[test]
fn long_server_explanation_scrolls_to_the_last_line_in_both_themes() {
    for theme in ["dark", "light"] {
        let (_turn, mut kit) = demo_app_with_args(
            "masternode-update-explain",
            "ru",
            &["--network", "testnet", "--theme", theme],
        );
        kit.set_size(egui::vec2(800., 440.));
        let last = crate::i18n::spoken("End the masternode: spend or move its collateral.");
        wait_for(&mut kit, "the owner alternatives", |kit| {
            has_words(kit, &last)
        });
        kit.run_steps(6);
        let seen = |kit: &Kit| crate::components::dialog_seen(&kit.ctx).unwrap();
        let top = seen(&kit);
        let view = top.scrolled.expect("long explanation must scroll");
        assert_eq!(top.fade.expect("more below").bottom(), view.bottom());
        assert!(super::dialog_scroll::kept(&kit).is_empty());
        kit.hover_at(view.center());
        for _ in 0..10 {
            kit.event(egui::Event::MouseWheel {
                unit: egui::MouseWheelUnit::Point,
                delta: egui::vec2(0., -200.),
                phase: egui::TouchPhase::Move,
                modifiers: Default::default(),
            });
            kit.run_steps(4);
            if seen(&kit).fade.is_none() {
                break;
            }
        }
        let end = seen(&kit);
        assert!(end.offset > 0. && end.fade.is_none());
        assert_eq!(end.footer, top.footer);
        assert!(
            dialog_say_rects(&kit, &last)
                .iter()
                .any(|r| view.expand(1.).contains_rect(*r)),
            "{theme}"
        );
    }
}

#[test]
fn a_shared_node_has_no_keys_service_or_false_check_action() {
    let (turn, mut kit) = at("masternodes", "en", egui::vec2(1280., 900.));
    show_edited(
        &mut kit,
        3,
        "shared nodes",
        |app| {
            if let Some(wallet) = app.snapshot.as_mut().and_then(|s| s.wallet.as_mut()) {
                for node in &mut wallet.masternodes {
                    node.share = Some(evolite_api::MasternodeShare {
                        mine: 100_000_000,
                        total: 400_000_000,
                        index: 1,
                        of: 4,
                        early_until: None,
                        penalty: 0,
                        reward_address: Some("ySharedReward".into()),
                        refund_address: Some("ySharedRefund".into()),
                        others: vec!["yOtherShare".into()],
                    });
                }
            }
        },
        |kit| {
            kit.query_all_by_role_and_label(Role::Button, "Actions")
                .next()
                .is_none()
        },
    );
    assert!(
        kit.query_all_by_role_and_label(Role::Button, "Actions")
            .next()
            .is_none(),
        "shared nodes have no actions"
    );
    assert!(!has_words(&kit, "Change keys and payouts"));
    assert!(!has_words(&kit, "Service update or revoke"));
    assert!(!has_words(&kit, "Check masternode"));
    assert!(!has_words(&kit, "Change service"));
    assert!(!has_words(&kit, "Revoke operator key"));
    assert!(has_words(&kit, "ProTxHash: "));
    drop(kit);
    drop(turn);
}

#[test]
fn active_regular_node_offers_keys_and_the_explanation_only() {
    let (_turn, mut kit) = at("masternodes", "en", egui::vec2(800., 600.));
    kit.query_all_by(|n| n.role() == Role::Button && n.label().as_deref() == Some("Actions"))
        .next()
        .unwrap()
        .click();
    kit.run_steps(4);
    assert!(has_words(&kit, "Change keys and payouts"));
    assert!(has_words(&kit, "Service update or revoke"));
    assert!(!has_words(&kit, "Change service"));
    assert!(!has_words(&kit, "Revoke operator key"));
    kit.get_by_role_and_label(Role::Button, "Service update or revoke")
        .click();
    kit.run_steps(4);
    assert!(has_words(&kit, "From this wallet you can:"));
    assert!(has_words(&kit, "203.0.113.7:19999"));
    assert!(!has_words(&kit, "New payout address"));
    kit.query_all_by_role_and_label(Role::Button, "Close")
        .last()
        .expect("explanation footer")
        .click();
    kit.run_steps(4);
    assert!(!has_words(&kit, "From this wallet you can:"));
    let trigger = kit
        .query_all_by_role_and_label(Role::Button, "Actions")
        .next()
        .expect("the regular node's action button");
    assert!(trigger.accesskit_node().is_focused());
}

#[test]
fn rewards_and_node_updates_are_independent_dialogs() {
    let (_turn, mut kit) =
        demo_app_with_args("masternode-rewards", "en", &["--network", "testnet"]);
    kit.set_size(egui::vec2(1280.0, 800.0));
    kit.run_steps(4);
    wait_for(&mut kit, "a reward balance and a payout key", |kit| {
        kit.query_all_by_role_and_label(Role::Button, "Withdraw rewards")
            .next()
            .is_some()
    });
    kit.get_by_role_and_label(Role::Button, "Withdraw rewards")
        .click();
    kit.run_steps(4);
    assert!(has_words(&kit, "Receiving address in Dash Core"));
    assert!(!has_words(
        &kit,
        "Changing keys and payout address is not available yet."
    ));
    kit.state_mut().screen = Screen::Overview;
    kit.run_steps(4);
    kit.state_mut().screen = Screen::Masternodes;
    kit.run_steps(4);
    assert!(!has_words(&kit, "Receiving address in Dash Core"));
    kit.query_all_by_role_and_label(Role::Button, "Actions")
        .next()
        .unwrap()
        .click();
    kit.run_steps(4);
    assert_change_unavailable(&kit);
    kit.get_by_role_and_label(Role::Button, "Service update or revoke")
        .click();
    kit.run_steps(4);
    assert!(has_words(&kit, "From this wallet you can:"));
    assert_change_unavailable(&kit);
    assert!(!has_words(&kit, "Receiving address in Dash Core"));
}

#[test]
fn a_new_wallet_can_start_registration_without_an_update_target() {
    let (_turn, mut kit) = demo_app_with_args("overview", "en", &["--network", "testnet"]);
    kit.set_size(egui::vec2(1280., 800.));
    kit.run_steps(4);
    wait_for(&mut kit, "the empty wallet", |kit| {
        menu_item_at(kit, "Masternodes").is_some()
    });
    kit.get_by_role_and_label(Role::Button, "Masternodes")
        .click();
    kit.run_steps(4);
    assert!(
        kit.query_all_by_role_and_label(Role::Button, "Actions")
            .next()
            .is_none()
    );
    kit.get_by_role_and_label(Role::Button, "Create masternode")
        .click();
    kit.run_steps(4);
    assert!(has_words(
        &kit,
        "The wallet registers the node on the network. Set up the server yourself. The collateral stays in your wallet."
    ));
    kit.get_by_role_and_label(Role::Button, "Cancel").click();
    kit.run_steps(4);
    assert_eq!(kit.state().screen, Screen::Masternodes);
    assert!(
        kit.query_all_by_role_and_label(Role::Button, "Cancel")
            .next()
            .is_none()
    );
}

#[test]
fn registration_presets_open_their_page_and_lookup_result() {
    let size = egui::vec2(1024., 768.);
    for (preset, expected) in [
        ("masternode-register", "Node type and required collateral"),
        (
            "masternode-register-method",
            "Required collateral: 1 000 DASH",
        ),
        (
            "masternode-register-evonode-method",
            "There are no confirmed free receipts of this amount yet.",
        ),
        (
            "masternode-register-existing",
            "Available receipt · confirmed",
        ),
        (
            "masternode-register-no-collateral",
            "There are no confirmed free receipts of this amount yet.",
        ),
        (
            "masternode-register-transfer",
            "The wallet will send exactly 1 000 DASH from your balance to a fresh collateral address.",
        ),
        (
            "masternode-register-internal",
            "At registration the wallet will create the collateral and protect it from ordinary payments.",
        ),
        (
            "masternode-register-selected",
            "Prepare the server details and keys. The node has not been registered yet.",
        ),
    ] {
        let (turn, mut kit) = at(preset, "en", size);
        assert_eq!(kit.state().screen, Screen::Masternodes, "{preset}");
        wait_for(&mut kit, preset, |kit| has_words(kit, expected));
        assert!(has_words(&kit, expected), "{preset}");
        drop(kit);
        drop(turn);
    }

    let (turn, mut kit) = at("masternode-register-no-collateral", "en", size);
    wait_for(&mut kit, "empty collateral list", |kit| {
        has_words(
            kit,
            "There are no confirmed free receipts of this amount yet.",
        )
    });
    assert!(!has_words(&kit, "Available receipt · confirmed"));
    drop(kit);
    drop(turn);

    let (turn, mut kit) = at("masternode-register-method", "en", size);
    wait_for(&mut kit, "collateral methods", |kit| {
        has_words(kit, "Required collateral: 1 000 DASH")
    });
    assert!(has_words(&kit, "Choose existing collateral"));
    assert!(!has_words(
        &kit,
        "There are no confirmed free receipts of this amount yet."
    ));
    drop(kit);
    drop(turn);

    let (turn, mut kit) = at("masternode-register-existing", "en", size);
    wait_for(&mut kit, "the existing collateral list", |kit| {
        has_words(kit, "Collateral · txid:vout")
    });
    assert!(
        kit.query_all_by_role_and_label(Role::Button, "Copy: Collateral · txid:vout")
            .next()
            .is_some()
    );
    drop(kit);
    drop(turn);

    let (turn, mut kit) = at("masternode-register-selected", "en", size);
    wait_for(&mut kit, "the selected collateral", |kit| {
        has_words(
            kit,
            "Prepare the server details and keys. The node has not been registered yet.",
        )
    });
    assert!(has_words(&kit, "Owner public key"));
    assert!(has_words(
        &kit,
        "Prepare the server details and keys. The node has not been registered yet."
    ));
    drop(kit);
    drop(turn);

    let (turn, mut kit) = at("masternode-register-evonode", "en", size);
    assert!(has_words(&kit, "Node type and required collateral"));
    kit.get_by_role_and_label(Role::Button, "Continue").click();
    wait_for(&mut kit, "evonode collateral", |kit| {
        has_words(kit, "Required collateral: 4 000 DASH.")
    });
    assert!(!has_words(&kit, "Required collateral: 1 000 DASH."));
    drop(kit);
    drop(turn);
}

#[test]
fn update_presets_open_the_named_page_and_keep_other_fields_out() {
    let size = egui::vec2(1024., 768.);
    let (turn, mut kit) = at("masternode-actions", "en", size);
    wait_for(&mut kit, "actions menu", |kit| {
        has_words(kit, "Change keys and payouts")
    });
    assert!(has_words(&kit, "Service update or revoke"));
    assert!(!has_words(&kit, "Change service"));
    assert!(!has_words(&kit, "Revoke operator key"));
    kit.key_press(egui::Key::Escape);
    kit.run_steps(4);
    assert!(!has_words(&kit, "Change keys and payouts"));
    drop(kit);
    drop(turn);

    for preset in [
        "masternode-update",
        "masternode-update-keys",
        "masternode-update-payout",
    ] {
        let (turn, mut kit) = at(preset, "en", size);
        wait_for(&mut kit, preset, |kit| {
            has_words(
                kit,
                "Changing keys and payout address is not available yet.",
            )
        });
        assert!(has_words(&kit, "Operator key"), "{preset}");
        assert!(has_words(&kit, "Voting address"), "{preset}");
        assert!(has_words(&kit, "Payout address"), "{preset}");
        assert!(!has_words(&kit, "New operator public key"), "{preset}");
        assert!(!has_words(&kit, "New payout address"), "{preset}");
        assert!(!has_words(&kit, "Sign and send"), "{preset}");
        assert!(
            kit.query_all_by_role_and_label(Role::Button, "Copy: Operator key")
                .next()
                .is_some()
        );
        assert!(
            kit.query_all_by_role_and_label(Role::Button, "Copy: Voting address")
                .next()
                .is_some()
        );
        assert!(
            kit.query_all_by_role_and_label(Role::Button, "Copy: Payout address")
                .next()
                .is_some()
        );
        drop(kit);
        drop(turn);
    }

    let (turn, mut kit) = at("masternode-update-explain", "en", size);
    wait_for(&mut kit, "explanation", |kit| {
        has_words(kit, "From this wallet you can:")
    });
    assert!(has_words(&kit, "198.51.100.4:19999"));
    assert!(has_words(
        &kit,
        "End the masternode: spend or move its collateral."
    ));
    assert!(!has_words(&kit, "New payout address"));
    assert!(!has_words(&kit, "New operator public key"));
    assert!(!has_words(&kit, "Reason for revocation"));
    drop(kit);
    drop(turn);

    let (turn, kit) = at("masternode-update-unverified", "en", size);
    assert!(has_words(&kit, "Masternode check"));
    assert!(has_words(&kit, "Not confirmed"));
    assert!(has_words(
        &kit,
        "The checked list could not confirm this masternode. Wait for sync and try again."
    ));
    assert!(!has_words(&kit, "The masternode could not be verified."));
    assert!(!has_words(&kit, "New payout address"));
    assert!(!has_words(&kit, "New operator public key"));
    assert!(!has_words(&kit, "Checking the masternode…"));
    assert!(
        kit.query_all_by_role_and_label(Role::Button, "Check again")
            .next()
            .is_some()
    );
    drop(kit);
    drop(turn);

    let (turn, mut kit) = at("masternode-update-unverified", "en", size);
    kit.get_by_role_and_label(Role::Button, "Check again")
        .click();
    wait_for(&mut kit, "the checked node menu", |kit| {
        has_words(kit, "Change keys and payouts")
    });
    assert!(has_words(&kit, "Service update or revoke"));
    drop(kit);
    drop(turn);
}

/// The withdrawal form and its confirmation fit 800×440 with every fee row and the
/// amount to receive in sight, not under a scroll. The confirmation keeps all of them in
/// sight in the window's content area too, with the title bar's height taken out (and a
/// further 8 px of height as margin for the real window's font metrics), and inside the clip
/// the summary is drawn through (the scroll viewport when it scrolls as one).
#[test]
fn reward_dialogs_show_every_fee_at_800_by_440() {
    use crate::components::dialog_seen;
    for lang in ["en", "ru", "de", "ar"] {
        for (preset, sizes) in [
            ("masternode-rewards-withdraw", &[(800.0_f32, 440.0_f32)][..]),
            (
                "masternode-rewards-confirm",
                &[
                    (800.0, 440.0),
                    (800.0, 408.0),
                    (800.0, 400.0),
                    (1024.0, 768.0),
                ][..],
            ),
        ] {
            for (width, height) in sizes {
                let size = egui::vec2(*width, *height);
                let (turn, mut kit) = at(preset, lang, size);
                wait_for(&mut kit, preset, |kit| {
                    dialog_seen(&kit.ctx).is_some_and(|d| d.name == "reward-withdrawal")
                });
                kit.run_steps(4);
                let seen = dialog_seen(&kit.ctx).expect("the reward dialog");
                assert!(
                    seen.scrolled.is_none() && !seen.one_scroll,
                    "{preset}/{lang}/{width}x{height}: the dialog scrolls: {seen:?}"
                );
                if preset == "masternode-rewards-confirm" {
                    let window = kit.ctx.content_rect();
                    let (summary, in_sight) = seen.summary.expect("its summary");
                    let clip = seen.summary_clip.expect("its clip");
                    assert!(
                        in_sight && window.contains_rect(summary) && clip.contains_rect(summary),
                        "{lang}/{width}x{height}: the summary {summary:?} is in sight in {clip:?} of {window:?}"
                    );
                    let fee = crate::i18n::spoken(tr!("Platform fee"));
                    let left = crate::i18n::spoken(tr!("Estimated reward balance"));
                    let password = crate::i18n::spoken(tr!("Wallet password"));
                    let password_rects = dialog_say_rects(&kit, &password);
                    let password_top = password_rects
                        .iter()
                        .map(|r| r.top())
                        .fold(f32::INFINITY, f32::min);
                    assert!(
                        password_top.is_finite(),
                        "{lang}/{width}x{height}: the password"
                    );
                    for rect in &password_rects {
                        assert!(
                            window.contains_rect(*rect),
                            "{lang}/{width}x{height}: the password {rect:?} outside {window:?}"
                        );
                        assert!(
                            rect.top() >= summary.bottom() - 0.5,
                            "{lang}/{width}x{height}: the password {rect:?} over the summary {summary:?}"
                        );
                    }
                    for (name, part) in [("Platform fee", fee), ("Estimated balance", left)] {
                        let rects = dialog_say_rects(&kit, &part);
                        assert!(
                            !rects.is_empty(),
                            "{lang}/{width}x{height}: {name} is drawn"
                        );
                        for rect in rects {
                            assert!(
                                window.contains_rect(rect),
                                "{lang}/{width}x{height}: {name} {rect:?} outside {window:?}"
                            );
                            assert!(
                                clip.contains_rect(rect),
                                "{lang}/{width}x{height}: {name} {rect:?} clipped by {clip:?}"
                            );
                            assert!(
                                rect.bottom() <= password_top + 0.5,
                                "{lang}/{width}x{height}: {name} {rect:?} under the password at {password_top}"
                            );
                        }
                    }
                }
                drop(kit);
                drop(turn);
            }
        }
    }
}

#[test]
fn reward_presets_open_the_named_withdrawal_state() {
    let size = egui::vec2(1280., 800.);
    let (turn, mut kit) = at("masternode-rewards-withdraw", "en", size);
    wait_for(&mut kit, "withdrawal form", |kit| {
        has_words(kit, "Receiving address in Dash Core")
    });
    assert!(has_words(&kit, "Amount"));
    assert!(has_words(&kit, "Core fee"));
    assert!(has_words(&kit, "To receive in Dash Core"));
    assert!(has_words(&kit, "Platform fee"));
    assert!(enabled(&kit, "Continue"));
    assert!(
        kit.query_all_by_role_and_label(Role::Button, "Copy: Receiving address in Dash Core")
            .next()
            .is_some()
    );
    assert!(!has_words(&kit, "Review"));
    assert!(kit.query_all_by_role(Role::PasswordInput).next().is_none());
    drop(kit);
    drop(turn);

    let (turn, mut kit) = at("masternode-rewards-confirm", "en", size);
    wait_for(&mut kit, "confirmation", |kit| {
        has_words(kit, "To receive in Dash Core")
    });
    assert!(has_words(&kit, &crate::format::amount(99_999_810)));
    assert!(kit.query_all_by_role(Role::PasswordInput).next().is_some());
    assert!(
        kit.query_all_by_role_and_label(Role::Button, "Withdraw rewards")
            .next()
            .is_some()
    );
    assert!(
        kit.query_all_by_role_and_label(Role::Button, "Review")
            .next()
            .is_none()
    );
    drop(kit);
    drop(turn);

    let (turn, mut kit) = at("masternode-rewards-checking", "en", size);
    wait_for(&mut kit, "unknown outcome", |kit| {
        has_words(
            kit,
            "The outcome is still unknown. Do not send this withdrawal again. You can close this window and check later.",
        )
    });
    assert!(has_words(&kit, "Withdrawal status"));
    assert!(has_words(&kit, "Check status"));
    assert!(!has_words(&kit, "Waiting for the Platform payout"));
    assert!(!has_words(&kit, "Retrying the payout"));
    assert!(!has_words(&kit, "Back to masternodes"));
    drop(kit);
    drop(turn);

    let (turn, mut kit) = at("masternode-rewards-queued", "en", size);
    wait_for(&mut kit, "queued payout", |kit| {
        has_words(kit, "Waiting for the Platform payout")
    });
    assert!(has_words(
        &kit,
        "Request accepted. The Dash Core payout is being processed."
    ));
    assert!(has_words(&kit, "Withdrawal status"));
    assert!(!has_words(&kit, "Checking withdrawal…"));
    assert!(has_words(&kit, "Check status"));
    assert!(!has_words(&kit, "Retrying the payout"));
    assert!(!has_words(&kit, "Paid out"));
    drop(kit);
    drop(turn);
}

#[test]
fn reward_presets_show_retrying_paid_and_failed_states() {
    let size = egui::vec2(1280., 800.);
    let (turn, mut kit) = at("masternode-rewards-retrying", "en", size);
    wait_for(&mut kit, "retrying payout", |kit| {
        has_words(kit, "Retrying the payout")
    });
    assert!(has_words(&kit, "Withdrawal status"));
    assert!(!has_words(&kit, "Checking withdrawal…"));
    assert!(!has_words(&kit, "Waiting for the Platform payout"));
    assert!(!has_words(&kit, "Paid out"));
    drop(kit);
    drop(turn);

    let (turn, mut kit) = at("masternode-rewards-paid", "en", size);
    wait_for(&mut kit, "paid payout", |kit| {
        has_words(kit, "Received in Dash Core")
    });
    assert!(has_words(
        &kit,
        "This amount already includes the Core fee."
    ));
    assert!(has_words(&kit, "Paid out"));
    assert!(has_words(&kit, "Back to masternodes"));
    assert!(!has_words(&kit, "Check status"));
    assert!(!has_words(
        &kit,
        "The outcome is still unknown. Do not send this withdrawal again. You can close this window and check later."
    ));
    drop(kit);
    drop(turn);

    let (turn, mut kit) = at("masternode-rewards-failed", "en", size);
    wait_for(&mut kit, "failed payout", |kit| {
        has_words(
            kit,
            "The network rejected the payout. No funds were sent to the receiving address.",
        )
    });
    assert!(has_words(&kit, "Not paid out"));
    assert!(has_words(
        &kit,
        "Check the details before making a new attempt."
    ));
    assert!(has_words(&kit, "Back to masternodes"));
    assert!(!has_words(&kit, "Received in Dash Core"));
    assert!(has_words(&kit, "Retry"));
    kit.get_by_role_and_label(Role::Button, "Retry").click();
    wait_for(&mut kit, "the withdrawal form again", |kit| {
        has_words(kit, "Receiving address in Dash Core") && !has_words(kit, "Back to masternodes")
    });
    assert!(has_words(&kit, "Amount"));
    assert!(enabled(&kit, "Continue"));
    assert!(!has_words(&kit, "Back to masternodes"));
    drop(kit);
    drop(turn);
}

#[test]
fn reward_presets_show_missing_key_and_disabled_withdrawal() {
    let size = egui::vec2(1280., 800.);
    let (turn, mut kit) = at("masternode-rewards-missing-key", "en", size);
    wait_for(&mut kit, "missing payout key", |kit| {
        has_words(kit, "No verified payout key is available for this EvoNode.")
    });
    assert!(
        has_words(&kit, "Payout address: yLQmwB9hninHD8Ceh2UAqLFWCzirppNLik"),
        "the missing-key preset still shows the node's payout address"
    );
    assert!(
        kit.query_all_by_role_and_label(Role::Button, "Withdraw rewards")
            .next()
            .is_some()
    );
    assert!(!enabled(&kit, "Withdraw rewards"));
    drop(kit);
    drop(turn);
}

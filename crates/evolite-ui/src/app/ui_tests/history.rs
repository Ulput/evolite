//! History, Receive and the private pool (branch H:, №1, 10, 12): what a person
//! sees there.

use super::*;
use crate::screens::Screen;
use evolite_api::{Activity, ActivityKind, Chain, Proof};

/// The id of the operation [`with_undated`] adds.
const UNDATED: u64 = 0x4747_4747;

/// Puts a note found in the pool — an operation without a time of its own, as the real core
/// gives it — into the wallet the app shows, and draws, three frames in a row: a snapshot of the
/// demo core in between would take it away.
fn with_undated(kit: &mut Kit) {
    show_wallet_edited(kit, 3, "the undated note", undated, |_| true);
}

fn undated(wallet: &mut evolite_api::Wallet) {
    if !wallet.activity.iter().any(|a| a.id == UNDATED) {
        wallet.activity.push(Activity {
            id: UNDATED,
            kind: ActivityKind::PoolReceived,
            chain: Chain::Platform,
            at: 0,
            amount: 1_000_000,
            proof: Proof::Proved,
            txid: None,
            fee: None,
            block: None,
            address: None,
            layers: evolite_api::layer::POOL,
            flow: evolite_api::Flow::In,
            key: String::new(),
            detail: None,
            note: None,
            rate: None,
            tax_transfer: false,
        });
    }
}

/// Must: a withdrawal from the pool to the wallet's own Core is its own line —
/// «From the pool to your Core balance», with «Arrives on Core in a few minutes» until the
/// Core payment it became is here — and never «Sent privately».
#[test]
fn a_withdrawal_to_own_core_is_not_sent_privately() {
    let (_turn, mut kit) = demo_app("activity", "en");
    // The pool's operations only.
    kit.state_mut().history.filters.layer = 4;
    let to_core = |id, arrived, amount| Activity {
        layers: evolite_api::layer::POOL | evolite_api::layer::CORE,
        flow: evolite_api::Flow::Between,
        ..platform_op(id, ActivityKind::PoolToCore { arrived }, amount)
    };
    with_ops(
        &mut kit,
        &[
            to_core(0x4949_0001, false, -150_000),
            to_core(0x4949_0002, true, -90_000),
        ],
    );
    let lines = kit
        .query_all_by(|n| {
            n.label()
                .is_some_and(|l| l.contains("From the pool to your Core balance"))
        })
        .count();
    assert!(lines >= 2, "both lines say where it went: {lines}");
    assert!(
        shows(&kit, " · Arrives on Core in a few minutes"),
        "the one on its way says when"
    );
}

/// A note found in the pool has no time. History puts it under «No date» with
/// «Platform · time unknown», its card says «time unknown» — 1970 is nowhere.
#[test]
fn an_operation_without_a_time_is_not_dated_1970() {
    let (_turn, mut kit) = demo_app("activity", "en");
    // The pool's operations only: a short list, all of it on screen.
    kit.state_mut().history.filters.layer = 4;
    with_undated(&mut kit);
    assert!(has_text(&kit, "NO DATE"), "the day header");
    assert!(
        shows(&kit, "Received privately · ") && shows(&kit, " · Platform · time unknown"),
        "the row"
    );
    assert!(!shows(&kit, "JANUARY") && !shows(&kit, "1970"));
    crate::screens::open_card(&kit.ctx, UNDATED);
    with_undated(&mut kit);
    assert!(
        has_text(&kit, "Platform · time unknown"),
        "the card's header"
    );
    assert!(!shows(&kit, "1970") && !shows(&kit, "Jan"));
}

/// №1: «Copy txid» in an operation's card says «Copied» for a moment, then is itself
/// again.
#[test]
fn copy_txid_says_copied_for_a_moment() {
    let (_turn, mut kit) = demo_app("activity-card", "en");
    wait_for(&mut kit, "the card's txid", |kit| {
        kit.query_by_role_and_label(Role::Button, "Copy txid")
            .is_some()
    });
    button(&kit, "Copy txid").click();
    kit.run_steps(2);
    assert!(
        kit.query_by_role_and_label(Role::Button, "Copied")
            .is_some(),
        "«Copied» at once"
    );
    assert!(
        kit.query_by_role_and_label(Role::Button, "Copy txid")
            .is_none()
    );
    // egui's clock moves with the frames.
    wait_for(&mut kit, "«Copy txid» back", |kit| {
        kit.query_by_role_and_label(Role::Button, "Copy txid")
            .is_some()
    });
    assert!(
        kit.query_by_role_and_label(Role::Button, "Copied")
            .is_none()
    );
}

/// №1: «Copy» of the private address says «Copied» too.
#[test]
fn copy_of_the_private_address_says_copied() {
    let (_turn, mut kit) = demo_app("pool-address", "en");
    wait_for(&mut kit, "the private address", |kit| {
        kit.query_by_label("Copy").is_some()
    });
    button(&kit, "Copy").click();
    kit.run_steps(2);
    assert!(kit.query_by_label("Copied").is_some());
}

/// №10: An amount typed in «Request an amount» (a wrong one too) is gone after the
/// person leaves «Receive» and comes back; while there, it stays.
#[test]
fn receive_forgets_the_requested_amount_on_leaving() {
    let (_turn, mut kit) = demo_app("receive", "en");
    kit.state_mut().receive.amount = "abc".into();
    kit.run_steps(2);
    assert!(
        has_text(&kit, "Enter an amount, e.g. 0.25"),
        "the mistake is said"
    );
    assert_eq!(
        kit.state().receive.amount,
        "abc",
        "kept while on the screen"
    );
    kit.state_mut().screen = Screen::Overview;
    kit.run_steps(2);
    kit.state_mut().screen = Screen::Receive;
    kit.run_steps(2);
    assert_eq!(kit.state().receive.amount, "");
    assert!(!has_text(&kit, "Enter an amount, e.g. 0.25"));
}

/// №12: With no operations in the pool its card says so instead of standing empty.
#[test]
fn an_empty_pool_says_it_has_no_operations() {
    let (_turn, mut kit) = demo_app("shielded", "en");
    assert!(!has_text(&kit, "No operations in the pool yet"));
    show_wallet_edited(
        &mut kit,
        3,
        "no operations in the pool",
        |w| w.pool.operations.clear(),
        |_| true,
    );
    assert!(has_text(&kit, "No operations in the pool yet"));
}

/// Puts `ops` into the wallet the app shows, as [`with_undated`] does.
fn with_ops(kit: &mut Kit, ops: &[Activity]) {
    show_wallet_edited(
        kit,
        3,
        "the operations",
        |wallet| {
            for op in ops {
                if !wallet.activity.iter().any(|a| a.id == op.id) {
                    wallet.activity.insert(0, op.clone());
                }
            }
        },
        |_| true,
    );
}

fn platform_op(id: u64, kind: ActivityKind, amount: i64) -> Activity {
    Activity {
        id,
        kind,
        chain: Chain::Platform,
        at: chrono::Utc::now().timestamp() - 3_600,
        amount,
        proof: Proof::Proved,
        txid: None,
        fee: None,
        block: None,
        address: None,
        layers: evolite_api::layer::IDENTITY,
        flow: evolite_api::Flow::Out,
        key: String::new(),
        detail: None,
        note: None,
        rate: None,
        tax_transfer: false,
    }
}

/// A withdrawal Platform has not paid yet shows its own state in History, Overview and its
/// card, never the proof's «Completed».
#[test]
fn an_unpaid_withdrawal_shows_its_platform_state() {
    use evolite_api::WithdrawalState;
    let queued = platform_op(
        0x5858_0009,
        ActivityKind::Withdrawal {
            to: "yQueuedWithdrawal1234567890".into(),
            status: Some(WithdrawalState::Queued),
        },
        -5_000_000,
    );
    for preset in ["activity", "overview"] {
        let (_turn, mut kit) = demo_app(preset, "en");
        show_wallet_edited(
            &mut kit,
            3,
            "one queued withdrawal",
            |wallet| wallet.activity = vec![queued.clone()],
            |_| true,
        );
        wait_for(&mut kit, "the queued withdrawal", |kit| {
            painted_has(kit, "In the queue")
        });
        assert!(has_words(&kit, "In the queue"), "{preset}: its state");
        assert!(!has_text(&kit, "Completed"), "{preset}: not completed");
        if preset == "activity" {
            crate::screens::open_card(&kit.ctx, queued.id);
            wait_for(&mut kit, "the queued withdrawal card", |kit| {
                crate::components::dialog_seen(&kit.ctx).is_some()
            });
            assert!(
                dialog_has_words(&kit, "In the queue"),
                "the card's state chip"
            );
            assert!(
                !dialog_has_words(&kit, "Completed"),
                "the card is not completed"
            );
        }
    }
}

/// Part 2: a contact request to us is a line of the History with how it stands and the
/// identity of ours it came to; its card opens Contacts, where it is answered. Ours that
/// answered theirs says so, and a withdrawal says how far it got.
#[test]
fn requests_to_us_and_withdrawals_say_how_they_stand() {
    use evolite_api::{RequestState, WithdrawalState};
    let (_turn, mut kit) = demo_app("activity", "en");
    // Identity operations: a short list, all of it on screen.
    kit.state_mut().history.filters.layer = 5;
    let waiting = 0x5858_0001;
    with_ops(
        &mut kit,
        &[
            platform_op(
                waiting,
                ActivityKind::ContactRequestIn {
                    from: "@carol".into(),
                    ours: Some("@satoshi".into()),
                    state: RequestState::Waiting,
                },
                0,
            ),
            platform_op(
                0x5858_0002,
                ActivityKind::ContactRequestIn {
                    from: "@dave".into(),
                    ours: None,
                    state: RequestState::TheyAccepted,
                },
                0,
            ),
            platform_op(
                0x5858_0003,
                ActivityKind::ContactRequest {
                    to: "@erin".into(),
                    accepting: true,
                    ours: None,
                },
                -1_000,
            ),
            platform_op(
                0x5858_0005,
                ActivityKind::ContactRequest {
                    to: "@frank".into(),
                    accepting: false,
                    ours: Some("@satoshi".into()),
                },
                -1_000,
            ),
            platform_op(
                0x5858_0004,
                ActivityKind::Withdrawal {
                    to: "yWithdrawalAddress1234567890".into(),
                    status: Some(WithdrawalState::Complete),
                },
                -5_000_000,
            ),
        ],
    );
    assert!(shows(&kit, "Contact request from @carol"), "the request");
    assert!(
        shows(&kit, " · for @satoshi · Waiting for an answer"),
        "who it came to, how it stands"
    );
    assert!(shows(&kit, "Your request was accepted: @dave"));
    assert!(shows(&kit, " · You are contacts now"));
    assert!(shows(&kit, "You accepted the request from @erin"));
    // Ours says which identity of ours it went from.
    assert!(shows(&kit, "Contact request to @frank"));
    assert!(shows(&kit, " · from @satoshi"), "who sent it");
    assert!(shows(&kit, " · Paid out"), "the withdrawal's status");
    crate::screens::open_card(&kit.ctx, waiting);
    with_ops(&mut kit, &[]);
    assert!(
        shows(&kit, "Status: Waiting for an answer"),
        "the card's status"
    );
    button(&kit, "Open in Contacts").click();
    kit.run_steps(3);
    assert_eq!(kit.state().screen, Screen::Contacts);
}

/// «Backup» says what the phrase brings back and what stays on this computer only.
#[test]
fn backup_says_what_the_phrase_brings_back() {
    let (_turn, kit) = demo_app("backup", "en");
    assert!(has_text(&kit, "What the phrase brings back"));
    assert!(has_text(&kit, crate::screens::settings::KEPT_HERE));
    // The designer's corrected text («1a»): no longer «the history of operations».
    assert!(has_text(
        &kit,
        "Core money, credits and the private pool; identities and names; DashPay contacts and profile. evolite reads again from the network the history of Core payments, names, contact requests, the profile, withdrawals and the pool."
    ));
    assert!(has_text(&kit, crate::screens::settings::KEPT_HERE_TEXT));
}

/// «1A»: «Delete the wallet from the computer» says, before deleting, what stays on the
/// network and what is lost with this computer's copy. The designer (2026-11-06): the line on
/// what stays is the first one, instead of the old intro that said nearly the same; in «Forgot
/// the password?» it comes after the line about the password.
#[test]
fn deleting_says_what_comes_back_and_what_does_not() {
    const PASSWORD: &str = "The password cannot be recovered: it encrypts the phrase on this computer. Delete the wallet from here and restore it — or another one — from the phrase.";
    use crate::screens::settings::{KEPT_HERE, KEPT_HERE_TEXT, STAYS_ON_NETWORK};
    for (preset, lines) in [
        ("delete", &[STAYS_ON_NETWORK, KEPT_HERE, KEPT_HERE_TEXT][..]),
        (
            "forgot",
            &[PASSWORD, STAYS_ON_NETWORK, KEPT_HERE, KEPT_HERE_TEXT][..],
        ),
    ] {
        let (_turn, kit) = demo_app(preset, "ru");
        let mut above = f32::MIN;
        for key in lines {
            let shown = crate::i18n::t(key).into_owned();
            assert_ne!(shown, *key, "«{key}» is in Russian");
            let top = kit
                .query_all_by(|n| {
                    n.value().as_deref() == Some(shown.as_str())
                        || n.label().as_deref() == Some(shown.as_str())
                })
                .next()
                .unwrap_or_else(|| panic!("{preset}: «{shown}» in the dialog"))
                .rect()
                .top();
            assert!(top > above, "{preset}: «{shown}» below the line before it");
            above = top;
        }
        let old = "The money, identities and names stay on the network. Only the recovery phrase brings them back.";
        assert!(!has_text(&kit, old), "{preset}: the old intro is gone");
        assert!(
            !has_text(&kit, &crate::i18n::t(old)),
            "{preset}: the old intro is gone"
        );
    }
}

/// «Receive» scrolls, as the other screens do. In a low window «Earlier
/// addresses» goes on under the bottom edge; the wheel brings the card's end into the window.
#[test]
fn receive_scrolls_to_the_end_of_earlier_addresses() {
    const HIGH: f32 = 520.0;
    let (_turn, mut kit) = demo_app("receive", "en");
    kit.set_size(egui::vec2(1024.0, HIGH));
    kit.run_steps(3);
    assert!(has_text(&kit, "Earlier addresses"), "the demo has some");
    // The lowest thing drawn on the screen, right of the menu: the card's last row.
    let lowest = |kit: &Kit| {
        kit.query_all_by(|n| matches!(n.role(), Role::Button | Role::Label))
            .filter(|n| n.rect().left() > 300.0)
            .map(|n| n.rect().bottom())
            .fold(f32::MIN, f32::max)
    };
    let before = lowest(&kit);
    assert!(before > HIGH, "the card goes on under the edge: {before}");
    let title = words(&kit, "Earlier addresses").rect();
    assert!(
        title.top() > HIGH - 20.0,
        "the card starts at the edge: {title:?}"
    );
    // The pointer over the screen, right of the menu (the card itself is under the edge).
    kit.hover_at(egui::pos2(600.0, HIGH / 2.0));
    for _ in 0..4 {
        kit.event(egui::Event::MouseWheel {
            unit: egui::MouseWheelUnit::Point,
            delta: egui::vec2(0.0, -400.0),
            phase: egui::TouchPhase::Move,
            modifiers: Default::default(),
        });
        kit.run_steps(4);
    }
    let after = lowest(&kit);
    let moved = words(&kit, "Earlier addresses").rect();
    assert!(
        moved.bottom() < HIGH,
        "the title came up: {title:?} → {moved:?}"
    );
    assert!(
        after <= HIGH,
        "the card's end is in the window after the wheel: {before} → {after}"
    );
}

/// The id of the asset lock [`lock`] makes.
const LOCK: u64 = 0x5757_0001;

/// An asset lock of 0.5 DASH to @werner555, its Core transaction chain-locked: a top-up or the
/// identity's creation, its credits as given.
fn lock(creates: bool, credits: evolite_api::Credits) -> Activity {
    Activity {
        id: LOCK,
        kind: ActivityKind::TopUp {
            identity: "@werner555".into(),
            creates,
            credits,
        },
        chain: Chain::CoreToPlatform,
        at: chrono::Utc::now().timestamp() - 3_600,
        amount: -50_000_263,
        proof: Proof::ChainLock,
        txid: Some("57".repeat(32)),
        fee: Some(263),
        block: Some(1_583_410),
        address: None,
        layers: evolite_api::layer::CORE | evolite_api::layer::IDENTITY,
        flow: evolite_api::Flow::Between,
        key: String::new(),
        detail: None,
        note: None,
        rate: None,
        tax_transfer: false,
    }
}

/// Puts `op` into the shown wallet in place of the line with its id, for a few frames (the
/// demo core's snapshots in between would take it away).
fn with_op(kit: &mut Kit, op: &Activity) {
    show_wallet_edited(
        kit,
        3,
        "the wallet edited",
        |wallet| {
            wallet.activity.retain(|a| a.id != op.id);
            wallet.activity.insert(0, op.clone());
        },
        |_| true,
    );
}

/// The rows of History a screen reader sees (buttons «title · amount · detail»), top first.
fn history_rows(kit: &Kit) -> Vec<(String, egui::Rect)> {
    let mut rows: Vec<_> = kit
        .query_all_by_role(Role::Button)
        .filter_map(|n| {
            let name = n.accesskit_node().label()?;
            (name.matches(" · ").count() >= 2 && name.contains("DASH")).then(|| (name, n.rect()))
        })
        .collect();
    rows.sort_by(|a, b| a.1.top().total_cmp(&b.1.top()));
    rows
}

/// The id of the payment [`with_new_payment`] adds.
const NEW_PAYMENT: u64 = 0x7171_7171;

/// A payment just signed, as the real core then lists it: first in the history, pending. The
/// demo core never sends (`never_pretends_to_send`), so it is put into the wallet the app shows,
/// again for a few frames: a snapshot of the demo core in between would take it away.
fn with_new_payment(kit: &mut Kit) {
    show_wallet_edited(kit, 3, "the wallet edited", add_new_payment, |_| true);
}

/// The new payment on top of the wallet's history, once.
fn add_new_payment(wallet: &mut evolite_api::Wallet) {
    if !wallet.activity.iter().any(|a| a.id == NEW_PAYMENT) {
        let mut paid = wallet.activity[0].clone();
        paid.id = NEW_PAYMENT;
        paid.kind = ActivityKind::Sent {
            to: "yNewPaymentAddress".into(),
        };
        paid.chain = Chain::Core;
        paid.at = paid.at.max(1) + 60;
        paid.amount = -71_717_171;
        paid.proof = Proof::Mempool;
        wallet.activity.insert(0, paid);
    }
}

/// A top-up Platform has not credited is not «final» and nothing more: its row says in
/// red that the credits did not come, its card says «Credits: not added», why, and leads to
/// Identity, where «Continue the top-up» is.
#[test]
fn a_top_up_without_credits_says_so_and_leads_to_identity() {
    use evolite_api::Credits;
    let (_turn, mut kit) = demo_app("activity", "en");
    kit.state_mut().history.filters.layer = 5;
    with_op(&mut kit, &lock(false, Credits::NotAdded));
    assert!(shows(&kit, "Top-up of @werner555 · "), "the row's title");
    assert!(shows(&kit, " · credits not added"), "the row says it");
    crate::screens::open_card(&kit.ctx, LOCK);
    with_op(&mut kit, &lock(false, Credits::NotAdded));
    assert!(shows(&kit, "Credits: not added"), "the card's line");
    assert!(has_text(&kit, "@werner555"), "to whom");
    assert!(has_text(&kit, "your identity"));
    assert!(has_text(
        &kit,
        "The top-up was interrupted. You can continue it on the Identity screen; the DASH are not lost"
    ));
    assert!(
        !shows(&kit, "An identity or the Platform address of this wallet"),
        "no vague recipient"
    );
    button(&kit, "Continue on the Identity screen").click();
    kit.run_steps(3);
    assert_eq!(kit.state().screen, Screen::Identity);
    assert!(
        kit.query_by_label("Continue on the Identity screen")
            .is_none(),
        "the card closed"
    );
}

/// These tests look for one line by its words: without the demo's lock not added (
/// mockup 06), which says the same, and with the list short enough to show it.
fn with_the_demos_first_lines(kit: &mut Kit) {
    wait_for(kit, "the demo's history", |kit| {
        kit.state()
            .snapshot
            .as_ref()
            .is_some_and(|s| s.wallet.is_some())
    });
    show_wallet_edited(
        kit,
        1,
        "the demo's first lines",
        |w| w.activity.retain(|a| a.id <= 17),
        |_| true,
    );
}

/// Once «Continue» went through, the same line says so at once — no red, «added» in
/// the card, no way to continue — on History and on Overview's latest operations.
#[test]
fn a_top_up_that_finishes_stops_saying_not_added() {
    use evolite_api::Credits;
    let (_turn, mut kit) = demo_app("activity", "en");
    with_the_demos_first_lines(&mut kit);
    kit.state_mut().history.filters.layer = 5;
    with_op(&mut kit, &lock(false, Credits::NotAdded));
    assert!(shows(&kit, " · credits not added"));
    with_op(&mut kit, &lock(false, Credits::Added));
    assert!(shows(&kit, "Top-up of @werner555 · "));
    assert!(!shows(&kit, "credits not added"), "the row updated");
    crate::screens::open_card(&kit.ctx, LOCK);
    with_op(&mut kit, &lock(false, Credits::Added));
    assert!(shows(&kit, "Credits: added"));
    assert!(
        kit.query_by_label("Continue on the Identity screen")
            .is_none()
    );
    assert!(!shows(&kit, "The top-up was interrupted"));
    // Not known (a restore found the lock): said calmly, as decided (R-3а).
    with_op(&mut kit, &lock(false, Credits::Unknown));
    assert!(shows(&kit, "Credits: no record"), "said when not known");
    assert!(!shows(&kit, "Credits: added"));
    // Overview's latest operations draw the same row.
    kit.ctx
        .data_mut(|d| d.remove::<u64>(egui::Id::new("activity-card")));
    kit.state_mut().screen = Screen::Overview;
    with_op(&mut kit, &lock(false, Credits::NotAdded));
    assert!(shows(&kit, " · credits not added"), "Overview too");
    with_op(&mut kit, &lock(false, Credits::Added));
    assert!(!shows(&kit, "credits not added"));
}

/// An asset lock that made the identity is its creation, not a top-up — in Russian
/// «Создание identity @…» — and one cut short says the creation is to be continued.
#[test]
fn an_identity_creation_is_not_called_a_top_up() {
    use evolite_api::Credits;
    let (_turn, mut kit) = demo_app("activity", "ru");
    with_the_demos_first_lines(&mut kit);
    kit.state_mut().history.filters.layer = 5;
    with_op(&mut kit, &lock(true, Credits::Added));
    assert!(shows(&kit, "Создание личности @werner555 · "), "the row");
    assert!(!shows(&kit, "Пополнение @werner555"));
    with_op(&mut kit, &lock(true, Credits::NotAdded));
    assert!(shows(&kit, " · кредиты не зачислены"));
    crate::screens::open_card(&kit.ctx, LOCK);
    with_op(&mut kit, &lock(true, Credits::NotAdded));
    assert!(shows(&kit, "Кредиты: не зачислены"));
    assert!(has_text(
        &kit,
        "Создание личности прервалось. Его можно продолжить на экране «Личность» — DASH не потеряны"
    ));
    assert!(
        kit.query_by_label("Продолжить на экране «Личность»")
            .is_some()
    );
}

/// The rail → History, and whether its top row is the new payment, in sight under the header.
fn history_opens_on_the_new_payment(kit: &mut Kit) {
    kit.get_by_role_and_label(Role::Button, "History").click();
    // The payment kept in while History opens: a snapshot of the demo core in between took it
    // out again, and the top row was an older one (flaky under load).
    show_wallet_edited(
        kit,
        4,
        "History with the new payment",
        add_new_payment,
        |kit| kit.state().screen == Screen::Activity,
    );
    let header = button(kit, "Export CSV").rect().bottom();
    assert!(header > 0.0, "the header in sight: {header}");
    let rows = history_rows(kit);
    let (first, rect) = rows.first().expect("rows in History");
    assert!(
        rect.top() >= header,
        "the top row «{first}» is above the list's top: {} < {header}",
        rect.top()
    );
    assert!(
        first.contains("0.71717171"),
        "the new payment first: «{first}»"
    );
}

/// After a payment, the rail → History opens at the top: the new operation is the
/// first row and it is in sight under the header, not scrolled off. Not reproduced on the demo
/// (2026-11-07); kept as a guard, with [`history_seen_and_scrolled_opens_at_the_new_payment`].
#[test]
fn history_after_a_payment_opens_with_the_new_row_in_sight() {
    let (_turn, mut kit) = demo_app("send", "en");
    with_new_payment(&mut kit);
    history_opens_on_the_new_payment(&mut kit);
}

/// The other way: History seen and scrolled down, then «Send» and a payment — the rail →
/// History opens at the top again, on the new payment.
#[test]
fn history_seen_and_scrolled_opens_at_the_new_payment() {
    let (_turn, mut kit) = demo_app("activity", "en");
    // A low window: the list goes on under the bottom edge.
    kit.set_size(egui::vec2(1024.0, 480.0));
    kit.run_steps(3);
    let row_top = |kit: &Kit| history_rows(kit).first().map(|(_, r)| r.top());
    let before = row_top(&kit).expect("rows in History");
    kit.hover_at(egui::pos2(600.0, 300.0));
    for _ in 0..4 {
        kit.event(egui::Event::MouseWheel {
            unit: egui::MouseWheelUnit::Point,
            delta: egui::vec2(0.0, -400.0),
            phase: egui::TouchPhase::Move,
            modifiers: Default::default(),
        });
        kit.run_steps(4);
    }
    let after = row_top(&kit);
    assert!(
        after.is_none_or(|top| top < before - 100.0),
        "the wheel scrolled the list: {before} → {after:?}"
    );
    kit.get_by_role_and_label(Role::Button, "Send").click();
    kit.run_steps(4);
    with_new_payment(&mut kit);
    history_opens_on_the_new_payment(&mut kit);
}

/// Scrolls History's list with the wheel over it, `times` steps of 400 points down.
fn wheel_down(kit: &mut Kit, times: usize) {
    kit.hover_at(egui::pos2(600.0, 440.0));
    for _ in 0..times {
        kit.event(egui::Event::MouseWheel {
            unit: egui::MouseWheelUnit::Point,
            delta: egui::vec2(0.0, -400.0),
            phase: egui::TouchPhase::Move,
            modifiers: Default::default(),
        });
        kit.run_steps(4);
    }
}

/// The answer of «Export CSV» comes, as the button puts it (the demo does not export).
fn csv_saved(kit: &mut Kit) {
    let saved: Result<(std::path::PathBuf, usize), String> =
        Ok(("transaction-history-2026-11-07.csv".into(), 31));
    kit.ctx
        .data_mut(|d| d.insert_temp(egui::Id::new("csv-export"), saved));
    kit.run_steps(3);
}

/// The list starts from its top under the search: the first day's name, then its first row,
/// both below the filters; `first` is that row.
fn list_from_its_top(kit: &Kit, first: &str, at: &str) {
    let filters = kit
        .query_all_by_role(Role::TextInput)
        .map(|n| n.rect().bottom())
        .fold(0.0, f32::max);
    let rows = history_rows(kit);
    let (name, row) = rows.first().expect("rows in History");
    assert_eq!(name, first, "{at}: the first row");
    assert!(
        row.top() > filters,
        "{at}: the first row «{name}» under the filters: {} ≤ {filters}",
        row.top()
    );
    let when = kit
        .state()
        .snapshot
        .as_ref()
        .and_then(|s| s.wallet.as_ref())
        .and_then(|w| w.activity.first())
        .map(|a| a.at)
        .expect("an operation");
    let day = crate::i18n::t(&crate::text::day(when, chrono::Local::now())).to_uppercase();
    let label = words(kit, &day).rect();
    assert!(
        label.top() > filters && label.bottom() <= row.top(),
        "{at}: «{day}» {label:?} between the filters {filters} and the first row {row:?}"
    );
}

/// «Export CSV» → the answer's banner above the list, and the list starts from its
/// top under it: the first day and its first row, below the filters — whether the list was at
/// its start or scrolled down (1024 × 480: the list goes on under the bottom edge), in Russian
/// as found and in English. Before the fix a scrolled list stayed scrolled, its first rows
/// hidden above, under the filters. The real-wallet case (at the start, 1 of 1) is not
/// reproduced on the demo.
#[test]
fn after_the_csv_export_the_list_starts_from_its_top() {
    for lang in ["ru", "en"] {
        for scrolled in [false, true] {
            let (_turn, mut kit) = demo_app("activity", lang);
            kit.set_size(egui::vec2(1024.0, 480.0));
            kit.run_steps(3);
            let first = history_rows(&kit).first().expect("rows").0.clone();
            let at = format!("{lang}, scrolled {scrolled}");
            list_from_its_top(&kit, &first, &format!("{at}, before"));
            if scrolled {
                wheel_down(&mut kit, 2);
                let top = history_rows(&kit).first().map(|(_, r)| r.top());
                let search = kit
                    .query_all_by_role(Role::TextInput)
                    .map(|n| n.rect().bottom())
                    .fold(0.0, f32::max);
                assert!(
                    top.is_some_and(|t| t < search),
                    "{at}: the wheel scrolled the list: {top:?}"
                );
            }
            csv_saved(&mut kit);
            assert!(
                crate::screens::activity::saved(&kit.ctx).is_some(),
                "{at}: the banner"
            );
            list_from_its_top(&kit, &first, &format!("{at}, after"));
        }
    }
}

/// The neighbour: the list goes to its top once, when the banner comes — with the
/// banner on, the wheel still scrolls it and it stays where it was scrolled to.
#[test]
fn with_the_csv_banner_on_the_list_still_scrolls() {
    let (_turn, mut kit) = demo_app("activity", "en");
    kit.set_size(egui::vec2(1024.0, 480.0));
    kit.run_steps(3);
    csv_saved(&mut kit);
    let before = history_rows(&kit)
        .first()
        .map(|(_, r)| r.top())
        .expect("rows");
    wheel_down(&mut kit, 2);
    let after = history_rows(&kit)
        .first()
        .map(|(_, r)| r.top())
        .expect("rows");
    assert!(
        after < before - 100.0,
        "the wheel scrolled: {before} → {after}"
    );
    kit.run_steps(10);
    let later = history_rows(&kit)
        .first()
        .map(|(_, r)| r.top())
        .expect("rows");
    assert!(
        (later - after).abs() < 0.5,
        "it stays scrolled: {after} → {later}"
    );
}

/// The export question counts the lines the file will hold, the same number
/// `csv_export::lines` gives — a row not final yet is no line — and says why in plain words.
/// The demo cannot export: the dialog is opened as «Export CSV» opens it with filters on.
#[test]
fn the_export_question_counts_what_the_file_will_hold() {
    let (_turn, mut kit) = demo_app("activity", "en");
    show_wallet_edited(
        &mut kit,
        3,
        "the wallet edited",
        |wallet| {
            if !wallet.activity.iter().any(|a| a.id == NEW_PAYMENT) {
                let mut sending = wallet.activity[0].clone();
                sending.id = NEW_PAYMENT;
                sending.kind = ActivityKind::Sent {
                    to: "yNewPaymentAddress".into(),
                };
                sending.proof = Proof::Sending;
                sending.amount = -71_717_171;
                wallet.activity.insert(0, sending);
            }
        },
        |_| true,
    );
    let (total, lines) = {
        let wallet = kit
            .state()
            .snapshot
            .as_ref()
            .and_then(|s| s.wallet.as_ref())
            .expect("a wallet");
        let own = crate::csv_export::Own::of(wallet);
        (
            wallet.activity.len(),
            crate::csv_export::lines(&wallet.activity, &own),
        )
    };
    assert!(
        lines < total,
        "the demo's history has an operation that is no line"
    );
    kit.state_mut().history.export = Some(true);
    kit.run_steps(3);
    let lines = crate::format::count(lines as u64);
    assert!(
        has_text(&kit, &format!("Only the shown ones · {lines}")),
        "the shown ones counted as the file holds them"
    );
    assert!(
        has_text(&kit, &format!("The whole history · {lines}")),
        "the whole history counted as the file holds it"
    );
    assert!(
        has_text(&kit, crate::screens::activity::LEFT_OUT),
        "and it says why, in plain words"
    );
}

/// Under the export's answer the sentence appears only when the file holds fewer lines
/// than the operations asked for.
#[test]
fn the_csv_banner_says_why_lines_are_missing_only_when_some_are() {
    let (_turn, mut kit) = demo_app("activity", "en");
    csv_saved(&mut kit);
    assert!(
        !has_text(&kit, crate::screens::activity::LEFT_OUT),
        "none left out"
    );
    kit.ctx
        .data_mut(|d| d.insert_temp(egui::Id::new("csv-export").with("left-out"), true));
    kit.run_steps(3);
    assert!(
        has_text(&kit, crate::screens::activity::LEFT_OUT),
        "some left out"
    );
}

/// The Send form scrolled down first, as at 1024 × 768 the form must be to reach its
/// buttons, then the payment and the rail → History: History still opens at its top. Not
/// reproduced on the demo; a guard, with the two above.
#[test]
fn history_after_a_scrolled_send_form_opens_at_the_new_payment() {
    let (_turn, mut kit) = demo_app("send", "en");
    kit.set_size(egui::vec2(1024.0, 480.0));
    kit.run_steps(3);
    let before = button(&kit, "Check and send").rect().top();
    kit.hover_at(egui::pos2(500.0, 300.0));
    for _ in 0..3 {
        kit.event(egui::Event::MouseWheel {
            unit: egui::MouseWheelUnit::Point,
            delta: egui::vec2(0.0, -400.0),
            phase: egui::TouchPhase::Move,
            modifiers: Default::default(),
        });
        kit.run_steps(4);
    }
    let after = button(&kit, "Check and send").rect().top();
    assert!(
        after < before - 100.0,
        "the wheel scrolled the form: {before} → {after}"
    );
    with_new_payment(&mut kit);
    history_opens_on_the_new_payment(&mut kit);
}

/// A guard: an accessibility client (Windows UI Automation) asks to scroll the rail's
/// «History» into view as it clicks it. egui hands such a target to the next scroll area that
/// ends in the pass, here History's list; it must still open at the top.
#[test]
fn history_opens_at_the_top_when_the_rail_button_is_scrolled_into_view() {
    let (_turn, mut kit) = demo_app("send", "en");
    with_new_payment(&mut kit);
    let (target_node, target_tree) = kit
        .get_by_role_and_label(Role::Button, "History")
        .accesskit_node()
        .locate();
    kit.event(egui::Event::AccessKitActionRequest(
        egui::accesskit::ActionRequest {
            target_node,
            target_tree,
            action: egui::accesskit::Action::ScrollIntoView,
            data: None,
        },
    ));
    history_opens_on_the_new_payment(&mut kit);
    for _ in 0..3 {
        kit.event(egui::Event::AccessKitActionRequest(
            egui::accesskit::ActionRequest {
                target_node,
                target_tree,
                action: egui::accesskit::Action::ScrollIntoView,
                data: None,
            },
        ));
        kit.run_steps(2);
    }
    let header = button(&kit, "Export CSV").rect().bottom();
    let rows = history_rows(&kit);
    let (first, rect) = rows.first().expect("rows in History");
    assert!(
        rect.top() >= header,
        "after scroll-into-view on the open History: «{first}» {} < {header}",
        rect.top()
    );
}

/// The wheel turned over «Send», then «History» chosen at once while the pointer stays
/// where it was (as UI Automation clicks, or a quick hand): egui's smoothing goes on delivering
/// that scroll for a moment, and it must not land on History, which opens at the top.
#[test]
fn a_wheel_still_running_does_not_scroll_the_screen_just_opened() {
    let (_turn, mut kit) = demo_app("send", "en");
    kit.set_size(egui::vec2(1024.0, 480.0));
    with_new_payment(&mut kit);
    kit.hover_at(egui::pos2(600.0, 440.0));
    kit.event(egui::Event::MouseWheel {
        unit: egui::MouseWheelUnit::Point,
        delta: egui::vec2(0.0, -600.0),
        phase: egui::TouchPhase::Move,
        modifiers: Default::default(),
    });
    kit.get_by_role_and_label(Role::Button, "History")
        .click_accesskit();
    kit.run_steps(6);
    assert_eq!(kit.state().screen, Screen::Activity);
    let header = button(&kit, "Export CSV").rect().bottom();
    let rows = history_rows(&kit);
    let (first, rect) = rows.first().expect("rows in History");
    assert!(
        rect.top() >= header,
        "the top row «{first}» is above the list's top: {} < {header}",
        rect.top()
    );
}

/// The other side: a scroll the person starts on the screen just opened is theirs.
#[test]
fn a_wheel_turned_on_the_screen_just_opened_scrolls_it() {
    let (_turn, mut kit) = demo_app("send", "en");
    kit.set_size(egui::vec2(1024.0, 480.0));
    // A frame at the new size first: below 640 px high the menu's items move, and
    // a click at where «History» stood before would land on another item.
    kit.run_steps(2);
    kit.get_by_role_and_label(Role::Button, "History").click();
    kit.run_steps(4);
    let before = history_rows(&kit)
        .first()
        .map(|(_, r)| r.top())
        .expect("rows");
    kit.hover_at(egui::pos2(600.0, 400.0));
    kit.event(egui::Event::MouseWheel {
        unit: egui::MouseWheelUnit::Point,
        delta: egui::vec2(0.0, -300.0),
        phase: egui::TouchPhase::Move,
        modifiers: Default::default(),
    });
    kit.run_steps(6);
    let after = history_rows(&kit).first().map(|(_, r)| r.top());
    assert!(
        after.is_none_or(|top| top < before - 100.0),
        "the wheel scrolled the list at once: {before} → {after:?}"
    );
}

/// AC-T6 and the analyst's AC-A1–A4: the demo's History has a line of each spend on apps
/// and tokens, and `--screen activity-apps` shows them on «Apps» and «Identity»: a token's amount on
/// the second line in the language's number format, what an app spent as read.
#[test]
fn the_apps_spends_are_lines_of_history() {
    let (_turn, mut kit) = demo_app("activity-apps", "en");
    wait_for(&mut kit, "the apps' lines", |kit| {
        has_words(kit, "Signed out of Yappr · keys disabled")
    });
    assert!(has_words(&kit, "Signed in to Yappr · keys added"));
    assert!(has_words(&kit, "Signed in to Yappr · keys replaced"));
    assert!(has_words(&kit, "Token transfer to @alice"));
    // The token's amount on the right, never as DASH; the credits fee on the second line.
    assert!(has_words(&kit, "−12.34 Evo\u{a0}Coffee"));
    assert!(has_words(&kit, "fee 0."));
    assert!(has_words(&kit, "Yappr spent from its limit"));
    assert!(has_words(&kit, "as read at"));
}

/// AC-A7: «Hide amounts» hides a token's amount in its History line too.
#[test]
fn hidden_amounts_hide_a_token_sent() {
    let (_turn, mut kit) = demo_app("activity-apps", "en");
    wait_for(&mut kit, "the token's line", |kit| {
        has_words(kit, "Token transfer to @alice")
    });
    kit.state_mut().settings.flip_hide_amounts();
    kit.run_steps(3);
    assert!(!has_words(&kit, "12.34"), "the token's amount hidden");
    assert!(!has_words(&kit, "fee 0."), "the fee hidden");
    assert!(
        has_words(&kit, "Token transfer to @alice"),
        "the line stays"
    );
}

/// History on the «Tokens» layer, the demo's lines settled.
fn tokens_layer(kit: &mut Kit) {
    // Tall enough for every line of the demo's tokens, «Show earlier» and the note under them.
    kit.set_size(egui::vec2(1280.0, 1600.0));
    kit.state_mut().history.filters.layer = crate::screens::activity_filters::TOKENS_LAYER;
    // The layer's own frames: «Received …» shows on «All» as well.
    kit.run_steps(3);
    wait_for(kit, "the tokens' lines", |kit| {
        has_words(kit, "Received 120.00 Evo Coffee from")
    });
}

/// T-1.7 (R-17, the designer's H1): «Tokens» shows the tokens' lines only — a token
/// received with its amount on the right and no fee line, a token's balance changes with the
/// «from network data» chip and when it was read, the own send — then «Show earlier» and why
/// some tokens show no sender.
#[test]
fn the_tokens_layer_shows_the_tokens_lines() {
    let (_turn, mut kit) = demo_app("activity", "en");
    tokens_layer(&mut kit);
    assert!(
        has_words(&kit, "+120.00 Evo\u{a0}Coffee"),
        "the amount on the right"
    );
    assert!(has_words(&kit, "evoliteQA balance went up by 40.00"));
    assert!(has_words(&kit, "evoliteQA balance went down by 5.00"));
    assert!(has_words(&kit, "from network data"), "the neutral chip");
    assert!(has_words(&kit, "as of "), "when the balance was read");
    assert!(has_words(&kit, "Token transfer to @alice"), "the own send");
    assert!(!has_words(&kit, "Signed in to Yappr"), "no other line");
    assert!(has_words(&kit, "Show earlier"));
    assert!(has_words(&kit, "There are no tokens in the CSV"));
}

/// T-1.7, AC-A13: «Hide amounts» hides the tokens' amounts too.
#[test]
fn hidden_amounts_hide_the_tokens_received() {
    let (_turn, mut kit) = demo_app("activity", "en");
    tokens_layer(&mut kit);
    kit.state_mut().settings.flip_hide_amounts();
    kit.run_steps(3);
    assert!(!has_words(&kit, "+120.00"), "the amount hidden");
}

/// AC-A7: with «Hide amounts», the token quantities in History titles and the card title
/// read «••••» while token names and the words stay; «Show the amounts» brings them back.
#[test]
fn hidden_amounts_hide_the_token_quantities_in_titles() {
    let (_turn, mut kit) = demo_app("activity", "en");
    tokens_layer(&mut kit);
    kit.state_mut().settings.flip_hide_amounts();
    kit.run_steps(3);
    for words in [
        "Received •••• Evo Coffee from",
        "evoliteQA balance went up by ••••",
        "evoliteQA balance went down by ••••",
    ] {
        assert!(has_words(&kit, words), "«{words}»");
    }
    for number in ["120.00", "40.00", "5.00"] {
        assert!(!has_words(&kit, number), "«{number}» hidden");
    }
    crate::screens::open_card(&kit.ctx, 35);
    kit.run_steps(3);
    assert!(
        has_text(&kit, "evoliteQA balance went up by ••••"),
        "the card's title"
    );
    assert!(
        !has_text(&kit, "evoliteQA balance went up by 40.00"),
        "the card's title hidden"
    );
    kit.state_mut().settings.flip_hide_amounts();
    kit.run_steps(3);
    for words in [
        "Received 120.00 Evo Coffee from",
        "evoliteQA balance went up by 40.00",
        "evoliteQA balance went down by 5.00",
    ] {
        assert!(has_words(&kit, words), "«{words}» back");
    }
}

/// The designer's H1: «Token: …» shows one token's lines.
#[test]
fn a_token_chosen_shows_only_its_lines() {
    let (_turn, mut kit) = demo_app("activity", "en");
    tokens_layer(&mut kit);
    kit.state_mut().history.token = Some(("QA".into(), "evoliteQA".into()));
    kit.run_steps(3);
    assert!(has_words(&kit, "evoliteQA balance went up by 40.00"));
    assert!(
        !has_words(&kit, "Received 120.00 Evo Coffee"),
        "another token's line"
    );
}

/// T-1, AC-A13: «Token: all» and «Show earlier» are Tab stops with their names; Enter on
/// «Token: all» opens its list, and Escape closes it.
#[test]
fn the_tokens_layer_works_from_the_keyboard() {
    let (_turn, mut kit) = demo_app("activity-tokens", "en");
    kit.set_size(egui::vec2(1280.0, 1600.0));
    wait_for(&mut kit, "the tokens' lines", |kit| {
        has_words(kit, "Received 120.00 Evo Coffee from")
    });
    tab_to(&mut kit, "Token: all");
    assert_eq!(focused(&kit).as_deref(), Some("Token: all"));
    kit.key_press(egui::Key::Enter);
    kit.run_steps(2);
    assert!(kit.state().history.token_menu, "Enter opens the list");
    assert!(has_words(&kit, "Evo Coffee"), "the tokens in it");
    kit.key_press(egui::Key::Escape);
    kit.run_steps(2);
    assert!(!kit.state().history.token_menu, "Escape closes it");
    tab_to(&mut kit, "Show earlier");
    assert_eq!(focused(&kit).as_deref(), Some("Show earlier"));
}

/// AC-T2: a profile saved on another device — its line found on the network, what it cost
/// not known — reads «—» and «fee: no record», and its card «Fee: no record»; it is left out of
/// the CSV.
#[test]
fn a_write_whose_fee_is_not_known_says_so() {
    let (_turn, mut kit) = demo_app("activity-fee-unknown", "en");
    kit.set_size(egui::vec2(1280.0, 1600.0));
    wait_for(&mut kit, "the profile's line", |kit| {
        has_words(kit, "fee: no record")
    });
    let profile = kit
        .state()
        .snapshot
        .as_ref()
        .and_then(|s| s.wallet.as_ref())
        .and_then(|w| {
            w.activity
                .iter()
                .find(|a| a.kind == evolite_api::ActivityKind::ProfileSaved)
                .cloned()
        })
        .expect("the demo's profile line");
    assert_eq!(crate::text::row_amount(&profile), "—");
    assert!(
        !has_words(&kit, "fee: no record · 0.0000"),
        "no zero beside it"
    );
    crate::screens::open_card(&kit.ctx, profile.id);
    kit.run_steps(3);
    assert!(has_words(&kit, "Fee: no record"));
}

/// (The coordinator): the deletion still warns of DASH locked for an unfinished
/// identity or top-up while the sync has not read it — deleting cannot be undone, and its text
/// says to finish it first — though the other screens hold such plates back.
#[test]
fn deleting_warns_of_locked_dash_during_the_sync() {
    const WARNING: &str = "Some DASH are locked for an unfinished operation";
    let (_turn, mut kit) = demo_app("delete", "en");
    kit.run_steps(3);
    assert!(!has_words(&kit, WARNING), "nothing locked: no warning");
    show_edited(
        &mut kit,
        3,
        "the warning while syncing",
        |app| {
            if let Some(s) = app.snapshot.as_mut() {
                s.sync.stage = evolite_api::SyncStage::Filters;
                if let Some(w) = s.wallet.as_mut() {
                    w.unfinished_identity = Some(evolite_api::UnfinishedIdentity {
                        locked: Some(5_000),
                        name: None,
                        identity: None,
                    });
                }
            }
        },
        |kit| has_words(kit, WARNING),
    );
}

/// A top-up's line says what it added to the identity, measured — its amount and what
/// Platform did not take of the fee on top — so History's lines add up to the credits;
/// not said while not known. Mutant: the line without it → red.
#[test]
fn a_top_ups_line_says_the_credits_it_added() {
    use evolite_api::Credits;
    let (_turn, mut kit) = demo_app("activity", "en");
    with_the_demos_first_lines(&mut kit);
    // The demo's top-up of @satoshi: 0.4999 DASH added, measured.
    assert!(shows(
        &kit,
        &format!(" · credits +{}", crate::format::amount(49_990_000))
    ));
    kit.state_mut().history.filters.layer = 5;
    with_op(&mut kit, &lock(false, Credits::Added));
    assert!(shows(&kit, "Top-up of @werner555 · "));
    assert!(
        !kit.query_all_by(|n| n
            .label()
            .is_some_and(|l| l.contains("@werner555") && l.contains("credits +")))
            .any(|_| true),
        "not known: not said"
    );
}

/// AC-A7: with «Hide amounts», the credits a top-up added in its History line are masked
/// with the unit; «Show the amounts» brings the exact amount back.
#[test]
fn hidden_amounts_hide_the_credits_a_top_up_added() {
    let (_turn, mut kit) = demo_app("activity", "en");
    with_the_demos_first_lines(&mut kit);
    let shown = format!(" · credits +{}", crate::format::amount(49_990_000));
    assert!(shows(&kit, &shown));
    kit.state_mut().settings.flip_hide_amounts();
    kit.run_steps(3);
    assert!(shows(&kit, " · credits +•••• DASH"));
    assert!(!shows(&kit, &shown), "the added credits hidden");
    kit.state_mut().settings.flip_hide_amounts();
    kit.run_steps(3);
    assert!(shows(&kit, &shown), "the exact amount back");
}

/// AC-A7: with «Hide amounts», what moved between two of the wallet's identities is masked in
/// the row's second line, and «Show the amounts» brings the exact amount back.
#[test]
fn hidden_amounts_hide_the_moved_sum_of_an_identity_transfer() {
    let (_turn, mut kit) = demo_app("activity", "en");
    let op = platform_op(
        0x5858_0010,
        ActivityKind::IdentityTransfer {
            from: "@alice".into(),
            to: "@bob".into(),
            moved: 100_000_000,
        },
        -1_000_000,
    );
    show_wallet_edited(
        &mut kit,
        3,
        "one identity transfer",
        |wallet| wallet.activity = vec![op.clone()],
        |_| true,
    );
    let shown = format!(
        "from @alice to @bob · {}",
        crate::format::amount(100_000_000)
    );
    assert!(shows(&kit, "Transfer between your identities"));
    assert!(shows(&kit, &shown), "the moved sum, shown");
    kit.state_mut().settings.flip_hide_amounts();
    kit.run_steps(3);
    assert!(shows(&kit, "from @alice to @bob · •••• DASH"));
    assert!(!shows(&kit, &shown), "the moved sum hidden");
    kit.state_mut().settings.flip_hide_amounts();
    kit.run_steps(3);
    assert!(shows(&kit, &shown), "the exact sum back");
}

/// A change of keys made in another app, read from Platform, is a line of History —
/// «Keys changed in another app: added 8» — with no sum («—», never 0), in en and ru.
#[test]
fn a_change_of_keys_made_elsewhere_is_a_line_without_a_sum() {
    for (lang, words, noticed) in [
        ("en", "Keys changed in another app: added 8", "noticed "),
        (
            "ru",
            "Ключи изменены в другом приложении: добавлен 8",
            "замечено ",
        ),
    ] {
        let (_turn, mut kit) = demo_app("activity", lang);
        let op = Activity {
            id: 291,
            kind: ActivityKind::KeysChanged {
                added: vec![8],
                disabled: vec![],
                elsewhere: true,
            },
            chain: Chain::Platform,
            at: chrono::Utc::now().timestamp() - 60,
            amount: 0,
            proof: Proof::Proved,
            txid: None,
            fee: None,
            block: None,
            address: None,
            layers: evolite_api::layer::IDENTITY,
            flow: evolite_api::Flow::Out,
            key: "keys:ID:4".into(),
            detail: Some(Box::new(evolite_api::Detail {
                cost_unknown: true,
                ..Default::default()
            })),
            note: None,
            rate: None,
            tax_transfer: false,
        };
        with_op(&mut kit, &op);
        let row = kit
            .query_all_by_role(Role::Button)
            .filter_map(|n| n.accesskit_node().label().map(|l| l.to_string()))
            .find(|l| l.contains(words))
            .unwrap_or_else(|| panic!("{lang}: no line «{words}»"));
        assert!(row.contains('—'), "{lang}: no sum: {row}");
        assert!(
            !row.contains("0.0000") && !row.contains("0,0000"),
            "{lang}: not 0: {row}"
        );
        // (Should 1): its time in the card is the pass's — «noticed …».
        kit.query_all_by_role(Role::Button)
            .find(|n| {
                n.accesskit_node()
                    .label()
                    .is_some_and(|l| l.contains(words))
            })
            .expect("the line")
            .click();
        wait_for(&mut kit, "the card, noticed", |kit| has_words(kit, noticed));
    }
}

/// П7, A7.1, A7.3: no filter, no totals; «Core» — both; «Incoming» — only «in»;
/// «Tokens» — none; «Hide amounts» — dots, the count stays. In Russian the words are the
/// catalog's, whole («пришло», not «in»).
#[test]
fn the_totals_of_the_lines_shown() {
    let (_turn, mut kit) = demo_app("activity", "en");
    wait_for(&mut kit, "the list", |kit| {
        kit.state()
            .snapshot
            .as_ref()
            .and_then(|s| s.wallet.as_ref())
            .is_some_and(|w| !w.activity.is_empty())
    });
    kit.run_steps(2);
    assert!(!shows(&kit, "Shown "), "no filter: no line");
    assert!(!has_words(&kit, "in +"));
    kit.state_mut().history.filters.layer = 1;
    kit.run_steps(3);
    assert!(has_words(&kit, "in +"), "Core: in");
    // A fee not known among them — «out ≈ −».
    let out = |kit: &Kit| has_words(kit, "out −") || has_words(kit, "out ≈ −");
    assert!(out(&kit), "and out");
    kit.state_mut().history.filters.flow = Some(evolite_api::Flow::In);
    kit.run_steps(3);
    assert!(has_words(&kit, "in +"));
    assert!(!out(&kit), "Incoming: only in");
    kit.state_mut().history.filters.flow = None;
    kit.state_mut().history.filters.layer = crate::screens::activity_filters::TOKENS_LAYER;
    kit.run_steps(3);
    assert!(!has_words(&kit, "in +"), "tokens are not DASH");
}

/// П7 (R-7.2, R-7.4): the words — «in», «out», «without 1 pending» — in the language
/// on screen, dots under «Hide amounts».
#[test]
fn the_totals_words() {
    use crate::screens::activity_filters::Totals;
    let t = Totals {
        came: 579_784_947,
        went: 1_020_000,
        estimated: 0,
        went_estimated: 0,
        pending: 1,
        counted: 3,
    };
    let words = crate::screens::activity::totals_words;
    crate::i18n::set(crate::i18n::Lang::Ru);
    let w = words(t, None, false, false);
    assert!(w.sums.starts_with("пришло +5,"), "{}", w.sums);
    assert!(w.sums.contains(" · ушло −0,0102"), "{}", w.sums);
    assert_eq!(w.tail, " · без 1 ожидающей", "no estimate: no «с оценкой»");
    assert!(!w.sums.contains('≈'), "no estimate: no «≈»");
    let only_in = words(t, Some(evolite_api::Flow::In), false, false).sums;
    assert!(!only_in.contains("ушло"), "{only_in}");
    // The architect on R-7.1: an estimate in «came» — «≈» and «1 с оценкой», before «pending».
    let guess = Totals { estimated: 1, ..t };
    let w = words(guess, None, false, false);
    assert!(w.sums.starts_with("пришло ≈ +5,"), "{}", w.sums);
    assert_eq!(w.tail, " · 1 с оценкой · без 1 ожидающей");
    assert!(w.estimated);
    let w = words(guess, Some(evolite_api::Flow::Out), false, false);
    assert!(
        !w.sums.contains('≈') && !w.tail.contains("оценк"),
        "no «in»: no estimate said"
    );
    // «Went» holds what is not known — «ушло ≈» and counted with the estimates.
    let unknown = Totals {
        went_estimated: 2,
        ..t
    };
    let w = words(unknown, None, false, false);
    assert!(w.sums.contains(" · ушло ≈ −0,0102"), "{}", w.sums);
    assert!(!w.sums.contains("пришло ≈"), "{}", w.sums);
    assert_eq!(w.tail, " · 2 с оценкой · без 1 ожидающей");
    assert!(w.went_estimated);
    let both = Totals {
        estimated: 1,
        ..unknown
    };
    assert_eq!(
        words(both, None, false, false).tail,
        " · 3 с оценкой · без 1 ожидающей"
    );
    assert_eq!(
        words(unknown, Some(evolite_api::Flow::In), false, false).tail,
        " · без 1 ожидающей",
        "«in» only: the estimates of «out» not said"
    );
    // R-7.5, §8d: still loading, the Platform part not read — said after the rest.
    let w = words(t, None, true, true);
    assert_eq!(
        w.tail,
        " · без 1 ожидающей · пока по 3 операциям · Platform не прочитана"
    );
    crate::i18n::set(crate::i18n::Lang::En);
}

/// П7, A7.4: at 1024 and at 800 × 440 the totals are never cut — on the row when they
/// fit, else on their own row under it, every part inside the window.
#[test]
fn the_totals_stay_in_the_window_when_narrow() {
    for (w, h) in [(1024.0, 768.0), (800.0, 440.0)] {
        let (_turn, mut kit) = demo_app("activity", "de");
        kit.set_size(egui::vec2(w, h));
        wait_for(&mut kit, "the list", |kit| {
            kit.state()
                .snapshot
                .as_ref()
                .and_then(|s| s.wallet.as_ref())
                .is_some_and(|w| !w.activity.is_empty())
        });
        kit.run_steps(2);
        kit.state_mut().history.filters.layer = 1;
        kit.run_steps(4);

        let said = |word: &'static str| {
            kit.query_all_by(move |n| {
                n.label().is_some_and(|l| l.contains(word))
                    || n.value().is_some_and(|v| v.contains(word))
            })
            .map(|n| n.rect())
            .collect::<Vec<egui::Rect>>()
        };
        let (came, went) = (said("Eingang"), said("Ausgang"));
        assert!(!came.is_empty() && !went.is_empty(), "both totals at {w}");
        for r in came.iter().chain(&went) {
            assert!(r.left() >= 0.0 && r.right() <= w + 0.5, "cut at {w}: {r:?}");
        }
    }
}

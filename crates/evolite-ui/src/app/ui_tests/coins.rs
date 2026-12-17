//! «Coins» on Send and its dialog, on the demo core's coins
//! (`evolite_demo::demo::demo_coins`: 9 coins, one dust, one not confirmed, one held by a
//! payment on its way, one from @alice; and 3 of the mixing account not fully mixed).

use super::*;
use evolite_api::{Coin, CoreError, Event};

/// A test may hold one real ListCoins answer for this app. Other events retain their order.
pub(in crate::app) struct HeldCoinReply {
    ask: u64,
    reply: Option<Result<Vec<Coin>, CoreError>>,
    release: bool,
}

impl HeldCoinReply {
    pub(in crate::app) fn route(gate: &mut Option<Self>, mut events: Vec<Event>) -> Vec<Event> {
        if let Some(hold) = gate {
            if hold.release {
                events.insert(
                    0,
                    Event::Coins {
                        ask: hold.ask,
                        result: hold.reply.take().expect("release a captured coin reply"),
                    },
                );
                *gate = None;
            } else if hold.reply.is_none()
                && let Some(index) = events
                    .iter()
                    .position(|event| matches!(event, Event::Coins {ask, ..} if *ask == hold.ask))
            {
                let Event::Coins { result, .. } = events.remove(index) else {
                    unreachable!()
                };
                hold.reply = Some(result);
            }
        }
        events
    }
}

/// The demo's answer to the preset's `ListCoins` is in.
pub(super) fn coins_in(kit: &mut Kit) {
    wait_for(kit, "the preset's coin request", |k| {
        k.state().send.coins.ask > 0
    });
    let ask = kit.state().send.coins.ask;
    wait_for_frame(kit, &format!("send coin request {ask}"), |k| {
        current_coin_reply(k, ask)
    });
}

fn current_coin_reply(kit: &Kit, ask: u64) -> bool {
    let pick = &kit.state().send.coins;
    assert_eq!(pick.ask, ask, "send coin request was replaced");
    pick.answered_ask == Some(ask)
}

/// Pause the actual reply to a refresh before it reaches the form.
fn held_refresh(kit: &mut Kit) -> u64 {
    let app = kit.state_mut();
    assert!(app.held_coin_reply.is_none());
    let command = app.send.coins.ask_again();
    let ask = app.send.coins.ask;
    app.held_coin_reply = Some(HeldCoinReply {
        ask,
        reply: None,
        release: false,
    });
    app.core.send(command);
    wait_for(kit, &format!("capture coin reply {ask}"), |k| {
        k.state()
            .held_coin_reply
            .as_ref()
            .is_some_and(|gate| gate.reply.is_some())
    });
    assert!(
        !current_coin_reply(kit, ask),
        "a held reply must not satisfy the current request"
    );
    ask
}

#[test]
fn a_cached_coin_list_waits_for_the_current_reply_and_its_frame() {
    let (_turn, mut kit) = demo_app("coins-manual", "en");
    coins_in(&mut kit);
    let first = held_refresh(&mut kit);
    kit.state_mut().held_coin_reply.as_mut().unwrap().release = true;
    coins_in(&mut kit);
    assert!(current_coin_reply(&kit, first) && has_words(&kit, "Chosen 2 of 12"));
    let stale = held_refresh(&mut kit);
    assert!(
        has_words(&kit, "Chosen 2 of 12"),
        "the previous list is still on screen"
    );
    let command = kit.state_mut().send.coins.ask_again();
    kit.state().core.send(command);
    coins_in(&mut kit);
    let current = kit.state().send.coins.ask;
    assert_ne!(current, stale);
    // The superseded response differs visibly if the form erroneously accepts it.
    let hold = kit.state_mut().held_coin_reply.as_mut().unwrap();
    hold.reply = Some(Ok(Vec::new()));
    hold.release = true;
    kit.step();
    assert_eq!(kit.state().send.coins.answered_ask, Some(current));
    assert!(has_words(&kit, "Chosen 2 of 12"));

    // Empty and failed reads both finish. Verify each outcome independently of readiness.
    for result in [
        Ok(Vec::new()),
        Err(evolite_api::CoreError::NotAvailable("fixture".into())),
    ] {
        held_refresh(&mut kit);
        let hold = kit.state_mut().held_coin_reply.as_mut().unwrap();
        hold.reply = Some(result.clone());
        hold.release = true;
        coins_in(&mut kit);
        assert_eq!(kit.state().send.coins.coins.as_ref(), Some(&result));
        assert!(
            has_words(&kit, "Chosen 0 of 0"),
            "empty rows after the current reply"
        );
    }
}

/// F1, R-1, R-2: from Core the row says «automatic»; from another source there is none.
#[test]
fn the_coins_row_is_for_core_only_and_automatic_by_default() {
    let (_turn, mut kit) = demo_app("send-coins", "en");
    // The row waits for the wallet's snapshot; a loaded run takes more than 3 frames.
    wait_for(&mut kit, "«Coins: automatic»", |k| {
        has_words(k, "Coins: automatic")
    });
    kit.state_mut().send.pick(evolite_api::Source::Credits);
    kit.run_steps(2);
    assert!(!has_words(&kit, "Coins: automatic"), "credits: no row");
}

/// F3, R-1, AC-A6: to an @name the row is off, with the reason; a choice made goes (R-9).
#[test]
fn a_payment_to_a_name_lets_the_wallet_choose() {
    let (_turn, mut kit) = demo_app("send-coins-name", "en");
    kit.state_mut().send.coins.chosen = ["x:0".to_owned()].into();
    // The contact is the demo core's answer: waited for, not counted in frames — the
    // reason and the choice dropped, which comes a frame after it.
    wait_for(&mut kit, "the reason, the choice dropped", |k| {
        has_words(
            k,
            "The wallet chooses the coins for a payment to a contact.",
        ) && k.state().send.coins.chosen.is_empty()
    });
}

/// CC1, R-13: ticked coins and their sum; dust hidden and counted; «Apply» takes the ticks.
#[test]
fn ticked_coins_are_applied_and_dust_is_hidden() {
    let (_turn, mut kit) = demo_app("coins-manual", "en");
    coins_in(&mut kit);
    assert!(has_words(&kit, "Chosen 2 of 12"), "9 and 3 not fully mixed");
    assert!(has_words(&kit, "1 hidden"), "the 0.0005 coin");
    button(&kit, "Apply").click();
    kit.run_steps(3);
    let send = &kit.state().send;
    assert_eq!(send.coins.chosen.len(), 2);
    assert!(!send.coins.dialog);
}

/// CC3, R-5: too little for the amount and the fee — how much is short, «Apply» off.
#[test]
fn a_set_too_small_says_how_much_is_short() {
    let (_turn, mut kit) = demo_app("coins-not-enough", "en");
    coins_in(&mut kit);
    assert!(has_words(&kit, "short"));
    assert!(has_words(&kit, "Tick more coins or lower the amount."));
    assert!(button(&kit, "Apply").accesskit_node().is_disabled());
}

/// CC4, R-10: a ticked coin no longer spendable is said, and «Apply» waits.
#[test]
fn a_ticked_coin_gone_is_said_and_apply_waits() {
    let (_turn, mut kit) = demo_app("coins-spent", "en");
    coins_in(&mut kit);
    // Named by its address, as the rows are; the row is marked and shown first (the designer).
    assert!(has_words(
        &kit,
        // R-4: the address whole in a sentence.
        "The coin yMrDQWqicXKL8xdJg23oYVVqKNtm5AwvXQ is already spent, perhaps by a payment from another device"
    ));
    assert!(has_words(&kit, "already spent"));
    assert!(button(&kit, "Apply").accesskit_node().is_disabled());
}

/// The designer's review: the address count by the language's plural, the payment only with an
/// amount; the linked-address lines in the language on screen.
#[test]
fn the_counts_and_the_notes_are_in_the_language_on_screen() {
    let (_turn, mut kit) = demo_app("coins-manual", "de");
    coins_in(&mut kit);
    assert!(has_words(&kit, "2 Adressen · Zahlung"));
    kit.state_mut().send.coins.ticked = [format!("{}:1", "04".repeat(32))].into();
    kit.state_mut().send.amount.clear();
    kit.run_steps(3);
    assert!(has_words(&kit, "1 Adresse"));
    assert!(
        !has_words(&kit, "Adresse · Zahlung"),
        "no amount, no payment"
    );
    drop(kit);
    drop(_turn);
    let (_turn, mut kit) = demo_app("send-coins-confirm", "ru");
    coins_in(&mut kit);
    assert!(has_words(&kit, "Эти 2 адреса будут связаны в сети"));
    assert!(has_words(&kit, "Одна монета пришла от @alice"));
}

/// P1, R-8: the last look says «k of n», the coins taken and not, and the linked addresses.
#[test]
fn the_last_look_says_which_coins_go() {
    let (_turn, mut kit) = demo_app("send-coins-confirm", "en");
    coins_in(&mut kit);
    // 0.12 DASH from 0.1 (@alice), 0.0405 and 0.0005: the two largest.
    assert!(has_words(&kit, "Core · 2 of 3 coins"));
    assert!(has_words(&kit, "Inputs: 2 of 3"));
    assert!(has_words(&kit, "not needed, stays in the wallet"));
    assert!(has_words(&kit, "2 addresses will be linked on the network"));
    assert!(has_words(&kit, "One coin came from @alice"));
}

/// R-7: «Max» with chosen coins is their sum less the fee of spending them all.
#[test]
fn max_spends_the_chosen_coins_less_their_fee() {
    let (_turn, mut kit) = demo_app("send-coins-chosen", "en");
    coins_in(&mut kit);
    let fees = kit
        .state()
        .snapshot
        .as_ref()
        .and_then(|s| s.wallet.as_ref())
        .map(|w| w.fees.clone())
        .unwrap();
    let max = 10_000_000 + 4_050_000 + 50_000 - fees.core_fee_for_inputs(3);
    button(&kit, "Max").click();
    // «Max» fills the amount once the chosen coins are in the snapshot it reads: a
    // loaded run took more than the 3 frames this counted. Waited for, bounded by time; the
    // preset's own amount is there before, so the wait is for the sum itself.
    wait_for(&mut kit, "«Max»: the chosen coins less their fee", |k| {
        crate::format::parse_amount(&k.state().send.amount) == Some(max)
    });
    assert_eq!(
        crate::format::parse_amount(&kit.state().send.amount),
        Some(max)
    );
}

/// AC-D7: «Hide amounts» hides the coins' amounts in the list too.
#[test]
fn hidden_amounts_hide_the_coins() {
    let (_turn, mut kit) = demo_app("coins-manual", "en");
    kit.state_mut().settings.turn_on("hide-amounts");
    coins_in(&mut kit);
    assert!(has_words(&kit, "•••• DASH"));
    assert!(!has_words(&kit, "5.0000 DASH"));
}

/// The review's P3: a coin no account can sign for yet is listed as such and
/// cannot be ticked (the core would refuse it only when building).
#[test]
fn a_coin_not_to_sign_for_says_so_and_cannot_be_ticked() {
    let (_turn, mut kit) = demo_app("coins-manual", "en");
    coins_in(&mut kit);
    let first = {
        let pick = &mut kit.state_mut().send.coins;
        let Some(Ok(coins)) = pick.coins.as_mut() else {
            panic!("the demo's coins")
        };
        let coin = coins
            .iter_mut()
            .find(|c| {
                c.state == evolite_api::CoinState::Final && !pick.ticked.contains(&c.outpoint)
            })
            .expect("a final coin not ticked");
        coin.state = evolite_api::CoinState::Unsignable;
        (
            coin.outpoint.clone(),
            format!(
                "{} {} · {}",
                crate::format::number(coin.value, false),
                crate::format::unit_name(),
                crate::text::whole(&coin.address)
            ),
        )
    };
    let (first, name) = first;
    kit.run_steps(3);
    assert!(has_words(&kit, "can't be signed for yet"));
    let before = kit.state().send.coins.ticked.clone();
    // Its tick, named by its amount and address: off.
    let tick = kit
        .query_all_by_role(Role::CheckBox)
        .find(|n| n.accesskit_node().label().as_deref() == Some(name.as_str()))
        .expect("its tick");
    assert!(tick.accesskit_node().is_disabled(), "its tick off");
    tick.click();
    kit.run_steps(2);
    assert_eq!(kit.state().send.coins.ticked, before, "not ticked");
    assert!(!kit.state().send.coins.ticked.contains(&first));
}

pub(super) const DEMO_COLLATERAL: &str =
    "c0c0c0c0c0c0c0c0c0c0c0c0c0c0c0c0c0c0c0c0c0c0c0c0c0c0c0c0c0c0c0c0:1";
const LIKELY_COLLATERAL: &str =
    "c1c1c1c1c1c1c1c1c1c1c1c1c1c1c1c1c1c1c1c1c1c1c1c1c1c1c1c1c1c1c1c1:0";

/// The check box of the coin carrying `mark` in its name.
pub(super) fn marked_tick<'k>(kit: &'k Kit, mark: &str) -> egui_kittest::Node<'k> {
    kit.query_all_by_role(Role::CheckBox)
        .find(|n| n.accesskit_node().label().is_some_and(|l| l.contains(mark)))
        .unwrap_or_else(|| panic!("the tick marked {mark}"))
}

/// R-4: a known collateral is ticked only after the warning, and the payment asks for
/// the password; cancel keeps the choice and a successful answer clears it.
#[test]
fn a_known_collateral_is_chosen_only_after_the_warning_and_the_password() {
    let (_turn, mut kit) = demo_app("coins-collateral", "en");
    coins_in(&mut kit);
    assert!(has_words(&kit, "Masternode collateral"));
    assert!(has_words(&kit, "Looks like a collateral"));

    marked_tick(&kit, "Masternode collateral").click();
    kit.run_steps(3);
    assert!(has_words(&kit, "Choose collateral?"));
    assert!(has_words(
        &kit,
        "The node will stop working and receiving payouts, even if only part of the collateral goes into the payment."
    ));
    assert!(has_words(&kit, "203.0.113.24:19999"));
    assert!(has_words(&kit, "Confirmed collateral"));
    assert!(!kit.state().send.coins.ticked.contains(DEMO_COLLATERAL));

    button(&kit, "Back").click();
    kit.run_steps(3);
    assert!(!has_words(&kit, "Choose collateral?"));
    assert!(!kit.state().send.coins.ticked.contains(DEMO_COLLATERAL));
    assert!(!kit.state().send.coins.allowed.contains(DEMO_COLLATERAL));

    marked_tick(&kit, "Masternode collateral").click();
    kit.run_steps(2);
    button(&kit, "Choose collateral").click();
    kit.run_steps(3);
    assert!(kit.state().send.coins.ticked.contains(DEMO_COLLATERAL));
    assert!(kit.state().send.coins.confirmed.contains(DEMO_COLLATERAL));
    assert!(
        !kit.state().send.coins.allowed.contains(DEMO_COLLATERAL),
        "the choice is applied only with Apply"
    );

    // Unticking forgets the consent: ticking again asks again.
    marked_tick(&kit, "Masternode collateral").click();
    kit.run_steps(3);
    assert!(!kit.state().send.coins.ticked.contains(DEMO_COLLATERAL));
    assert!(!kit.state().send.coins.confirmed.contains(DEMO_COLLATERAL));
    marked_tick(&kit, "Masternode collateral").click();
    kit.run_steps(3);
    assert!(has_words(&kit, "Choose collateral?"));
    button(&kit, "Choose collateral").click();
    kit.run_steps(2);

    button(&kit, "Apply").click();
    kit.run_steps(3);
    let send = &kit.state().send;
    assert!(send.coins.chosen.contains(DEMO_COLLATERAL));
    assert!(send.coins.allowed.contains(DEMO_COLLATERAL));
    assert!(!send.coins.dialog);

    kit.state_mut().send.amount = "0,05".into();
    kit.state_mut().send.suggested = None;
    kit.run_steps(3);
    assert!(has_words(&kit, "Masternode collateral selected by hand"));

    wait_for(&mut kit, "«Check and send» ready", ready);
    press(&mut kit, "Check and send");
    wait_for(&mut kit, "«Check the payment»", |k| {
        has_words(k, "Check the payment")
    });
    let collateral = crate::format::amount(100_000_000_000);
    assert!(has_words(
        &kit,
        &format!(
            "You are spending a collateral of {collateral}. Masternode 203.0.113.24:19999 will stop working and receiving payouts."
        )
    ));
    assert!(has_words(&kit, "Wallet password"));
    assert!(
        button(&kit, "Sign and send").accesskit_node().is_disabled(),
        "the password is required for a collateral"
    );
    kit.query_all_by_role_and_label(Role::Button, "Cancel")
        .last()
        .expect("the dialog's «Cancel»")
        .click();
    kit.run_steps(3);
    assert!(kit.state().send.coins.chosen.contains(DEMO_COLLATERAL));
    assert!(kit.state().send.coins.allowed.contains(DEMO_COLLATERAL));

    let send = &mut kit.state_mut().send;
    send.last_payment = 1;
    send.waiting = 1;
    send.on_sent(
        1,
        &Ok(evolite_api::SentPayment {
            txid: "ab".into(),
            amount: 5_000_000,
            fee: 226,
            relayed: true,
        }),
    );
    assert!(send.coins.chosen.is_empty() && send.coins.allowed.is_empty());
}

/// R-4: a coin that only looks like a collateral is warned apart and confirmed by itself.
#[test]
fn a_coin_that_only_looks_like_a_collateral_is_warned_apart() {
    let (_turn, mut kit) = demo_app("coins-collateral", "en");
    coins_in(&mut kit);
    marked_tick(&kit, "Looks like a collateral").click();
    kit.run_steps(3);
    assert!(has_words(&kit, "The coin looks like a collateral"));
    assert!(has_words(
        &kit,
        "The amount matches a masternode collateral. The link to a node is not confirmed."
    ));
    assert!(has_words(
        &kit,
        "If this is a collateral, the node will stop working and receiving payouts after the payment."
    ));
    assert!(!kit.state().send.coins.ticked.contains(LIKELY_COLLATERAL));
    button(&kit, "Back").click();
    kit.run_steps(3);
    assert!(!kit.state().send.coins.ticked.contains(LIKELY_COLLATERAL));

    marked_tick(&kit, "Looks like a collateral").click();
    kit.run_steps(2);
    button(&kit, "Choose coin").click();
    kit.run_steps(3);
    assert!(kit.state().send.coins.ticked.contains(LIKELY_COLLATERAL));
    assert!(kit.state().send.coins.confirmed.contains(LIKELY_COLLATERAL));
    button(&kit, "Apply").click();
    kit.run_steps(3);
    assert!(kit.state().send.coins.allowed.contains(LIKELY_COLLATERAL));
    assert!(has_words(
        &kit,
        "A coin that looks like a collateral is selected."
    ));
}

/// R-4: automatic choice and «Max» leave the protected coins alone: no warning and no
/// password are asked for an ordinary payment from Core.
#[test]
fn automatic_and_max_leave_the_collateral_alone() {
    let (_turn, mut kit) = demo_app("send-collateral", "en");
    coins_in(&mut kit);
    assert!(kit.state().send.coins.chosen.is_empty());
    assert!(kit.state().send.coins.allowed.is_empty());
    assert!(has_words(
        &kit,
        "automatic selection do not use the collateral"
    ));

    let (core, fee, held) = {
        let w = kit
            .state()
            .snapshot
            .as_ref()
            .and_then(|s| s.wallet.as_ref())
            .expect("the demo wallet");
        (w.balances.core, w.fees.core_payment, w.fees.core_collateral)
    };
    button(&kit, "Max").click();
    wait_for(&mut kit, "Max leaves the protected coins out", |k| {
        crate::format::parse_amount(&k.state().send.amount) == Some(core - fee - held)
    });
    wait_for(&mut kit, "the hint under «Summary»", |k| {
        has_words(
            k,
            "are not included in the payment. The collateral and a similar coin are protected.",
        )
    });
    assert!(kit.state().send.coins.chosen.is_empty());

    wait_for(&mut kit, "«Check and send» ready", ready);
    press(&mut kit, "Check and send");
    wait_for(&mut kit, "«Check the payment»", |k| {
        has_words(k, "Check the payment")
    });
    assert!(!has_words(&kit, "Wallet password"));
    assert!(!has_words(&kit, "You are spending a collateral"));
    wait_for(&mut kit, "«Sign and send» enabled", |k| {
        !button(k, "Sign and send").accesskit_node().is_disabled()
    });
}

/// R-4: an ordinary coin picked by hand needs neither the collateral warning nor the password.
#[test]
fn an_ordinary_coin_needs_no_collateral_warning_or_password() {
    let (_turn, mut kit) = demo_app("coins-collateral", "en");
    coins_in(&mut kit);
    kit.query_all_by_role(Role::CheckBox)
        .find(|n| {
            n.accesskit_node()
                .label()
                .is_some_and(|l| l.contains("DASH") && !l.contains("collateral"))
        })
        .expect("an ordinary coin")
        .click();
    kit.run_steps(3);
    assert!(!has_words(&kit, "Choose collateral?"));
    assert!(!has_words(&kit, "The coin looks like a collateral"));
    button(&kit, "Apply").click();
    kit.run_steps(3);
    assert!(has_words(&kit, "An ordinary coin is selected."));
    assert!(kit.state().send.coins.allowed.is_empty());

    kit.state_mut().send.amount = "0,05".into();
    kit.state_mut().send.suggested = None;
    kit.run_steps(3);
    wait_for(&mut kit, "«Check and send» ready", ready);
    press(&mut kit, "Check and send");
    wait_for(&mut kit, "«Check the payment»", |k| {
        has_words(k, "Check the payment")
    });
    assert!(!has_words(&kit, "Wallet password"));
    assert!(!has_words(&kit, "You are spending a collateral"));
}

/// Should 1: a collateral chosen by hand is paid around when the ordinary coins cover the
/// payment: no warning and no password until the plan really takes the collateral.
#[test]
fn a_collateral_paid_around_asks_no_warning_or_password() {
    let (_turn, mut kit) = demo_app("coins-collateral", "en");
    coins_in(&mut kit);
    // Tick the ordinary 5 DASH coin, then the known collateral (with its warning).
    kit.query_all_by_role(Role::CheckBox)
        .find(|n| {
            n.accesskit_node()
                .label()
                .is_some_and(|l| l.contains("5.0000 DASH"))
        })
        .expect("the ordinary 5 DASH coin")
        .click();
    kit.run_steps(3);
    marked_tick(&kit, "Masternode collateral").click();
    kit.run_steps(3);
    button(&kit, "Choose collateral").click();
    kit.run_steps(3);
    button(&kit, "Apply").click();
    kit.run_steps(3);
    let send = &kit.state().send;
    assert!(
        send.coins.chosen.contains(DEMO_COLLATERAL) && send.coins.allowed.contains(DEMO_COLLATERAL)
    );
    assert!(send.coins.chosen.iter().any(|o| o != DEMO_COLLATERAL));

    // 1 DASH is covered by the 5 DASH ordinary coin: the collateral stays in the wallet.
    kit.state_mut().send.amount = "1".into();
    kit.state_mut().send.suggested = None;
    kit.run_steps(3);
    assert!(has_words(&kit, "An ordinary coin is selected."));
    assert!(!has_words(&kit, "Masternode collateral selected by hand"));
    wait_for(&mut kit, "Check and send ready", ready);
    press(&mut kit, "Check and send");
    wait_for(&mut kit, "Check the payment", |k| {
        has_words(k, "Check the payment")
    });
    assert!(!has_words(&kit, "Wallet password"));
    assert!(!has_words(&kit, "You are spending a collateral"));
    kit.query_all_by_role_and_label(Role::Button, "Cancel")
        .last()
        .expect("the dialog Cancel")
        .click();
    kit.run_steps(3);

    // 10 DASH falls short of the 5 DASH ordinary coin: the collateral now pays.
    kit.state_mut().send.amount = "10".into();
    kit.state_mut().send.suggested = None;
    kit.run_steps(3);
    assert!(has_words(&kit, "Masternode collateral selected by hand"));
    assert!(!has_words(&kit, "An ordinary coin is selected."));
    wait_for(&mut kit, "Check and send ready", ready);
    press(&mut kit, "Check and send");
    wait_for(&mut kit, "Check the payment", |k| {
        has_words(k, "Check the payment")
    });
    assert!(has_words(&kit, "You are spending a collateral"));
    assert!(has_words(&kit, "Wallet password"));
    assert!(button(&kit, "Sign and send").accesskit_node().is_disabled());
}

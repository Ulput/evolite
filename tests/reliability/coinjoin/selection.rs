//! Exercise the real selectors, including an independently priced positive
//! control. Unsigned builds without funding accounts never acquire SDK tokens.
use std::collections::{BTreeSet, HashMap};

use super::fixture::{self, COLLATERAL, DENOM, Funds, TIP, destination};
use crate::{
    chain::{self, Chain},
    coins, convert, mixed_lock, mixed_pay, registration,
};
use evolite_api::{CoinChoice, MasternodeKind};
use key_wallet::wallet::managed_wallet_info::{
    coin_selection::SelectionError, transaction_builder::BuilderError,
};

pub(super) fn check_core(funds: &Funds, guard: &convert::Collateral, free: &[usize]) {
    let inputs = convert::payable_coins(&funds.info, |_| false, guard);
    let sum = |slots: &[usize]| slots.iter().map(|&i| funds.values[i]).sum::<u64>();
    assert_eq!(convert::core_balance(&funds.info), sum(&[0, 1, 2]) as i64);
    assert_eq!(inputs.len(), free.len());
    assert_eq!(inputs.iter().map(|u| u.value()).sum::<u64>(), sum(free));
    let (held, immature) = convert::set_aside(&funds.info, guard);
    assert_eq!(immature, 0);
    assert_eq!(held as u64 + sum(free), sum(&[0, 1, 2]));
    for (i, point) in funds.points.iter().enumerate() {
        let name = coins::outpoint_text(point);
        let selected = coins::within_apart(inputs.clone(), vec![], std::slice::from_ref(&name));
        if !free.contains(&i) {
            assert!(matches!(selected, Err(coins::ChoiceError::Gone(missing)) if missing == name));
            continue;
        }
        let Ok((coins, false)) = selected else {
            panic!("free control missing")
        };
        let to = destination(4);
        let change = destination(5);
        let (tx, fee, owner) = chain::payment_builder(&to, 100_000, None)
            .set_current_height(TIP)
            .add_inputs(coins)
            .set_change_address(change.clone())
            .build_unsigned_reserved()
            .unwrap_or_else(|_| panic!("free input could not pay"));
        assert!(owner.is_none());
        assert!(matches!(tx.input.as_slice(), [item] if item.previous_output == *point));
        assert_eq!(tx.output.len(), 2);
        assert!(
            tx.output
                .iter()
                .any(|o| o.script_pubkey == to.script_pubkey() && o.value == 100_000)
        );
        assert!(
            tx.output
                .iter()
                .any(|o| o.script_pubkey == change.script_pubkey() && o.value > 0)
        );
        let outputs = tx.output.iter().map(|o| o.value).sum::<u64>();
        assert!(fee > 0);
        assert_eq!(funds.values[i].checked_sub(outputs), Some(fee));
    }
}

#[test]
fn explicit_collateral_choice_cannot_override_a_dao_hold() {
    let funds = Funds::new();
    let chain = Chain::default();
    let [a, _, node] = funds.points;
    let kind = MasternodeKind::Regular;
    let candidates =
        registration::owned_collateral_candidates(&funds.info, kind, TIP, &BTreeSet::new());
    assert_eq!(candidates.len(), 1);
    let prepared = candidates.get(&node).expect("free collateral");
    assert_eq!(prepared.amount(), COLLATERAL);
    assert!(prepared.confirmed_outpoint(&funds.info, TIP, &BTreeSet::new()) == Ok(node));
    chain.set_collateral_outpoints([node].into());
    let known = chain.collateral();
    assert!(
        registration::owned_collateral_candidates(&funds.info, kind, TIP, known.outpoints())
            .is_empty()
    );
    assert!(matches!(
        prepared.confirmed_outpoint(&funds.info, TIP, known.outpoints()),
        Err(registration::CollateralError::AlreadyClaimed)
    ));
    check_core(&funds, &known, &[0, 1]);
    let choice = CoinChoice::Within {
        coins: vec![node.to_string()],
        all: true,
        allowed: BTreeSet::from([node.to_string()]),
    };
    check_core(
        &funds,
        &convert::collateral_for(known, Some(&choice)),
        &[0, 1, 2],
    );
    // The node leaves the list. A different obligation still takes precedence
    // over the prior, explicit authorization to spend a collateral-sized coin.
    chain.set_collateral_outpoints(BTreeSet::new());
    assert!(chain.hold_proposal_inputs(&[a, node]));
    let guard = convert::collateral_for(chain.collateral(), Some(&choice));
    check_core(&funds, &guard, &[1]);
    assert!(
        guard
            .for_shared_signing(&[a, node].into())
            .guards_outpoint(&node, COLLATERAL)
    );
}

#[test]
fn four_round_input_is_separate_from_core_and_stays_frozen_until_last_user() {
    let mut funds = Funds::new();
    let history = fixture::mixed_history(&mut funds.info);
    let incomplete = convert::mixed_coins(&funds.info, &history[1..], |_| false);
    assert_eq!(incomplete.len(), 1);
    assert!(!incomplete[0].spendable);
    let mixed = convert::mixed_coins(&funds.info, &history, |_| false);
    assert_eq!(mixed.len(), 1);
    assert_eq!(mixed[0].rounds, evolite_coinjoin::Rounds::Mixed(4));
    assert!(mixed[0].spendable);
    assert_eq!(
        convert::mixed_balance(&mixed).unwrap().spendable,
        DENOM as i64
    );
    let point = mixed[0].utxo.outpoint;
    let chain = Chain::default();
    check_core(&funds, &chain.collateral(), &[0, 1]);
    let ordinary = convert::payable_coins(&funds.info, |_| false, &chain.collateral());
    let unfinished = convert::unfinished_coins(&funds.info, &history, |_| false);
    assert!(unfinished.is_empty());
    assert!(matches!(
        coins::within_apart(ordinary, vec![], &[point.to_string()]),
        Err(coins::ChoiceError::Gone(_))
    ));

    let recipient = destination(8);
    let amount = 999_000;
    let plan = mixed_pay::plan(&[mixed[0].utxo.clone()], amount).unwrap();
    let rate = mixed_pay::burning_rate(&recipient, amount, &plan).unwrap();
    let (payment, fee, owner) = mixed_pay::mixed_builder(&recipient, amount, &plan.coins, rate)
        .build_unsigned_reserved()
        .unwrap();
    assert!(owner.is_none());
    assert!(matches!(payment.input.as_slice(), [i] if i.previous_output == point));
    assert!(
        matches!(payment.output.as_slice(), [o] if o.script_pubkey == recipient.script_pubkey() && o.value == amount)
    );
    assert_eq!(fee, DENOM - amount);

    // Stress a protected outpoint on the mixing account. This is the guard
    // and freeze layer, not a claim that a DAO preview selects private coins.
    let credit = destination(9).script_pubkey();
    let lock = |funds: &Funds| {
        let current = convert::mixed_coins(&funds.info, &history, |_| false);
        assert_eq!(current.len(), 1);
        assert!(current[0].utxo.outpoint == point);
        mixed_lock::lock_builder(&[current[0].utxo.clone()], credit.clone())
            .build_unsigned_reserved()
    };
    let allowed = |funds: &Funds| {
        let (tx, fee, token) = lock(funds).unwrap();
        assert!(token.is_none() && fee > 0);
        assert!(matches!(tx.input.as_slice(), [i] if i.previous_output == point));
        assert!(
            matches!(tx.output.as_slice(), [burn] if burn.script_pubkey.is_op_return() && burn.value.checked_add(fee) == Some(DENOM))
        );
        let value = mixed_lock::check_lock(&tx, &plan.coins, &credit).unwrap();
        assert_eq!(value, DENOM - fee);
    };
    let blocked = |funds: &Funds| {
        assert!(matches!(
            lock(funds),
            Err(BuilderError::CoinSelection(
                SelectionError::NoUtxosAvailable
            ))
        ));
    };
    allowed(&funds);
    assert!(chain.hold_proposal_inputs(&[point]));
    assert!(chain.collateral().guards(&plan.coins[0]));
    let mut held = HashMap::new();
    let first = convert::freeze_unfinal(
        &mut funds.info,
        |_| false,
        false,
        &chain.collateral(),
        &mut held,
    );
    let second = convert::freeze_unfinal(
        &mut funds.info,
        |_| false,
        true,
        &chain.collateral(),
        &mut held,
    );
    assert_eq!(held.get(&point), Some(&2));
    blocked(&funds);
    convert::thaw(&mut funds.info, &first, &mut held);
    assert_eq!(held.get(&point), Some(&1));
    blocked(&funds);
    convert::thaw(&mut funds.info, &second, &mut held);
    assert!(held.is_empty());
    assert!(chain.collateral().guards(&plan.coins[0]));
    chain.refresh_proposal_reserve(Some(Default::default()));
    assert!(!chain.collateral().guards(&plan.coins[0]));
    allowed(&funds);
}

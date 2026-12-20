use super::corpus;
use crate::convert;
use evolite_api::{
    Fees, SendTo, Spend,
    coin_plan::{coin_plan, coin_plan_apart, max_of},
    confirm, lock_coins,
};

fn preview(values: &[i64]) -> Fees {
    let mut fees = convert::fees(values.len());
    fees.core_coins =
        convert::core_coins(values.iter().map(|&v| u64::try_from(v).unwrap()).collect());
    fees
}

// Normal tariff in duffs, with one change output reserved even for Max.
fn charge(count: usize, recipients: usize) -> i128 {
    10 + 148 * count as i128 + 34 * (recipients as i128 + 1)
}

// Exhaust all subsets. Minimize cardinality, then maximize face value.
// No product sort, prefix accumulation, fee quote or change calculation here.
fn best(values: &[i64], amount: i128, outputs: usize) -> Option<(usize, i128)> {
    assert!(values.len() <= 8);
    (1_u32..(1 << values.len()))
        .filter_map(|mask| {
            let n = mask.count_ones() as usize;
            let sum: i128 = values
                .iter()
                .enumerate()
                .filter(|(i, _)| mask & (1 << i) != 0)
                .map(|(_, v)| i128::from(*v))
                .sum();
            (sum - charge(n, outputs) >= amount).then_some((n, sum))
        })
        .min_by_key(|&(n, sum)| (n, std::cmp::Reverse(sum)))
}

fn check_fixed(values: &[i64], amount: i64, outputs: usize, label: &str) {
    let fees = preview(values);
    let extra = evolite_api::extra_outputs_fee(outputs - 1);
    let actual = coin_plan(values, amount, false, |n| {
        fees.core_fee_for_inputs(n) + extra
    });
    let expected = best(values, i128::from(amount), outputs);
    let count = expected.map_or(values.len(), |(n, _)| n);
    assert_eq!(
        fees.core_inputs_for(amount, outputs),
        count,
        "count {label}"
    );
    let tariff = charge(count.max(1), outputs);
    assert_eq!(
        i128::from(fees.core_payment_to(amount, outputs)),
        tariff,
        "fee preview {label}"
    );
    if outputs == 1 {
        assert_eq!(
            lock_coins::fewest_inputs(&fees.core_coins, amount),
            expected.map(|x| x.0),
            "{label}"
        );
    }
    let Some((n, held)) = expected else {
        let total: i128 = values.iter().copied().map(i128::from).sum();
        assert_eq!(
            actual.map_err(i128::from),
            Err(i128::from(amount) + tariff - total),
            "shortfall {label}"
        );
        return;
    };
    let plan = actual.unwrap_or_else(|_| panic!("funded set refused {label}"));
    assert_eq!(
        (plan.taken, i128::from(plan.inputs)),
        (n, held),
        "selection {label}"
    );
    assert_eq!(
        held,
        i128::from(amount) + i128::from(plan.fee) + i128::from(plan.change),
        "value lost {label}"
    );
    let residual = held - i128::from(amount) - tariff;
    assert_eq!(
        plan.dust_to_fee,
        (1..546).contains(&residual),
        "dust flag {label}"
    );
    assert_eq!(
        i128::from(plan.change),
        if residual >= 546 { residual } else { 0 },
        "change {label}"
    );
}

#[test]
fn generated_subsets_and_max_match_exact_debits_in_either_order() {
    for (id, case) in corpus() {
        // Raw identity duplicates are tested at the input boundary, not as two coins.
        if id.index == 11 {
            continue;
        }
        let mut values: Vec<_> = case
            .inputs
            .iter()
            .map(|i| (i.value % 1_000_000) as i64)
            .collect();
        let amount = (case.amount % 2_000_000) as i64;
        let label = id.to_string();
        for outputs in [1, 2, 50] {
            check_fixed(&values, amount, outputs, &label);
            values.reverse();
            check_fixed(&values, amount, outputs, &label);
        }
        let fees = preview(&values);
        let fee = |n| fees.core_fee_for_inputs(n);
        let total: i128 = values.iter().copied().map(i128::from).sum();
        let cost = if values.is_empty() {
            0
        } else {
            charge(values.len(), 1)
        };
        let available = total - cost;
        assert_eq!(
            i128::from(max_of(&values, fee)),
            available.max(0),
            "max {id}"
        );
        let result = coin_plan(&values, 0, true, fee);
        if available <= 0 {
            assert_eq!(
                result.map_err(i128::from),
                Err(1 - available),
                "max shortfall {id}"
            );
        } else {
            let plan = result.unwrap();
            assert_eq!(plan.taken, values.len(), "{id}");
            assert_eq!(i128::from(plan.inputs), total, "{id}");
            assert_eq!(
                i128::from(plan.fee) + available,
                total,
                "max conservation {id}"
            );
            assert_eq!((plan.change, plan.dust_to_fee), (0, false), "{id}");
        }
    }
}

#[test]
fn exact_funding_and_dust_are_separate_boundaries() {
    for (value, dust) in [
        (0, true),
        (1, true),
        (545, true),
        (546, false),
        (547, false),
    ] {
        assert_eq!(convert::is_dust(None, value), dust);
    }
    for delta in [-1, 0, 1, 545, 546, 547] {
        check_fixed(&[10_226 + delta], 10_000, 1, "dust boundary");
        check_fixed(&[6_000, 4_408 + delta], 10_000, 2, "second output");
    }
    check_fixed(&[], 0, 1, "empty");
    check_fixed(&[0], 0, 1, "zero");
}

#[test]
fn repeated_recipient_rows_each_contribute_amount_and_bytes() {
    let fees = preview(&[30_259, 20_000]);
    for rows in [2, 3] {
        let op = Spend::SendMany {
            id: 0,
            recipients: vec![
                SendTo {
                    to: "row".into(),
                    amount: 15_000,
                    all: false
                };
                rows
            ],
            note: None,
            rate: None,
            coins: None,
            fee_rate: None,
            fee_shown: None,
        };
        // One duff short with a single input for two equal rows.
        let expected = 15_000 * rows as i128 + charge(2, rows);
        assert_eq!(
            confirm::outgoing(&op, &fees).map(i128::from),
            Some(expected)
        );
    }
}

#[test]
fn opted_in_collateral_is_last_resort_only() {
    let case = super::Replay { seed: 0, index: 0 }.generate();
    let value = case.inputs[0].value as i64;
    let ordinary = [value];
    let collateral = [100_000_000_000];
    let fees = preview(&[value, collateral[0]]);
    for (amount, takes) in [(value - 226, false), (value - 225, true)] {
        let plan = coin_plan_apart((&ordinary, &collateral), amount, false, |n| {
            fees.core_fee_for_inputs(n)
        })
        .unwrap();
        assert_eq!(plan.takes_collateral, takes);
        assert_eq!(plan.inputs, if takes { collateral[0] } else { value });
        assert_eq!(plan.taken, 1);
        assert_eq!(plan.inputs, amount + plan.fee + plan.change);
    }
}

#[test]
fn fee_cannot_turn_a_shortfall_into_negative_change() {
    let limit = i64::MAX;
    let exact = coin_plan(&[limit], limit - 226, false, |_| 226).unwrap();
    assert_eq!((exact.change, exact.fee), (0, 226));
    assert_eq!(
        coin_plan(&[limit], limit, false, |_| 226),
        Err(226),
        "negative change accepted"
    );
}

#[test]
fn chosen_max_rejects_an_unrepresentable_input_sum() {
    let case = super::Replay { seed: 0, index: 13 }.generate();
    let limit = i64::try_from(case.amount).unwrap();
    assert_eq!(i128::from(limit) + 1, i128::from(i64::MAX) + 1);
    assert!(
        coin_plan(&[limit, 1], 0, true, |_| 374).is_err(),
        "overflowing inputs accepted"
    );
}

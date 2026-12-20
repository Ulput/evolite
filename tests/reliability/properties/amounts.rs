use super::corpus;
use crate::convert;
use evolite_api::{
    address_plan::{AddressMove::Transfer, AddressRefusal, address_plan, duffs_up},
    fee_choice, fiat,
    tokens::{AmountError, amount_text, parse_amount},
};
use key_wallet::wallet::managed_wallet_info::fee::FeeRate;

#[test]
fn decimal_units_round_trip_and_one_past_u64_is_rejected() {
    for (id, case) in corpus() {
        for places in [0, 1, 8, 18] {
            let scale = 10_u128.pow(places);
            let units = u128::from(case.amount);
            let text = if places == 0 {
                units.to_string()
            } else {
                format!(
                    "{}.{:0width$}",
                    units / scale,
                    units % scale,
                    width = places as usize
                )
            };
            assert_eq!(parse_amount(&text, places as u8), Ok(case.amount), "{id}");
            assert_eq!(amount_text(case.amount, places as u8), text, "{id}");
        }
    }
    for (text, places) in [("18446744073709551616", 0), ("184467440737.09551616", 8)] {
        assert_eq!(parse_amount(text, places), Err(AmountError::TooBig));
    }
    assert_eq!(
        parse_amount("0.000000001", 8),
        Err(AmountError::TooManyDecimals)
    );
}

#[test]
fn credit_rounding_and_core_money_bounds_hold_for_the_full_stream() {
    const LIMIT: u64 = 2_100_000_000_000_000;
    let check = |value: u64| {
        let rounded = i128::from(duffs_up(value));
        let excess = rounded * 1_000 - i128::from(value);
        assert!((0..1_000).contains(&excess), "credit rounding at {value}");
        let coins = convert::core_coins(vec![value]);
        if value > LIMIT {
            assert!(coins.is_empty(), "out-of-range coin counted at {value}");
        } else {
            assert_eq!(coins.len(), 1);
            assert_eq!(i128::from(coins[0].value), i128::from(value));
        }
    };
    for value in [
        0,
        1,
        999,
        1_000,
        1_001,
        LIMIT - 1,
        LIMIT,
        LIMIT + 1,
        1 << 63,
        u64::MAX - 1,
        u64::MAX,
    ] {
        check(value);
    }
    for (_, case) in corpus() {
        check(case.amount);
        for input in case.inputs {
            check(input.value);
        }
    }
}

#[test]
fn fiat_payment_floors_and_display_breaks_ties_away_from_zero() {
    for (id, case) in corpus() {
        // Price is in 10^-8 units. Bound the exact numerator to 10^16 * u64::MAX.
        let price = 1 + (case.amount % 9_000_000_000) as i64;
        for decimals in [0, 2, 8] {
            let minor = i128::from(case.amount);
            let numerator = minor * 10_i128.pow(16 - decimals);
            let actual = fiat::duffs_for(minor, decimals, price);
            assert_eq!(
                actual,
                i64::try_from(numerator / i128::from(price)).ok(),
                "{id}"
            );
        }
    }
    for (amount, expected) in [(499_999, 0), (500_000, 1), (500_001, 1), (1_500_000, 2)] {
        for sign in [-1, 1] {
            assert_eq!(
                fiat::cents_of(sign * amount, 100_000_000),
                Some(i128::from(sign) * expected)
            );
        }
    }
    for args in [(1, 0, 0), (-1, 2, 1), (1, 9, 1), (i128::MAX, 0, 1)] {
        assert_eq!(fiat::duffs_for(args.0, args.1, args.2), None);
    }
}

#[test]
fn transfer_max_preserves_credits_and_rejects_underfunding() {
    for (id, case) in corpus() {
        // Two independent balances, even when their face values coincide.
        let balances = [case.amount % 30_000_000, 12_000_000];
        let eligible: Vec<_> = balances
            .iter()
            .copied()
            .enumerate()
            .filter(|&(_, value)| value >= 100_000)
            .collect();
        let total: u128 = eligible.iter().map(|&(_, v)| u128::from(v)).sum();
        let plan = address_plan(Transfer, 0, true, &balances).expect("funded transfer");
        assert_eq!(plan.inputs, eligible, "{id}");
        assert_eq!(plan.fee_payer, None, "{id}");
        assert_eq!(
            plan.fee,
            9_500_000 + 1_000_000 * eligible.len() as u64,
            "{id}"
        );
        assert_eq!(u128::from(plan.spent()), total, "{id}");
        assert_eq!(
            u128::from(plan.receives) + u128::from(plan.fee),
            total,
            "{id}"
        );
    }
    assert_eq!(
        address_plan(Transfer, 0, false, &[u64::MAX]),
        Err(AddressRefusal::BelowLeast { least: 500_000 })
    );
    for (balance, most) in [
        (0, 0),
        (10_499_999, 0),
        (10_500_000, 0),
        (10_999_999, 499_999),
    ] {
        assert_eq!(
            address_plan(Transfer, 0, true, &[balance]),
            Err(AddressRefusal::NotEnough { most })
        );
    }
    let exact = address_plan(Transfer, 0, true, &[u64::MAX]).unwrap();
    assert_eq!(exact.receives, u64::MAX - 10_500_000);
    assert_eq!(exact.spent(), u64::MAX);
}

#[test]
fn transfer_max_refuses_an_unrepresentable_debit() {
    // Both balances meet the input minimum. Wrapping would yield a plausible payment.
    let max = super::Replay { seed: 0, index: 10 }.generate().inputs[0].value;
    let balances = [max, 20_000_000];
    assert!(u128::from(max) + 20_000_000 > u128::from(u64::MAX));
    assert!(
        address_plan(Transfer, 0, true, &balances).is_err(),
        "overflowing debit accepted"
    );
}

#[test]
fn custom_fee_preview_covers_fractional_duffs_at_the_builder_rate() {
    // One P2PKH input, one recipient and change. The builder charges whole duffs up.
    for rate in [1_000, 1_001, 1_499, 2_000, 999_999, 1_000_000] {
        assert!(!fee_choice::refused(rate));
        let builder = FeeRate::new(rate).calculate_fee(226);
        let due = 226 * i128::from(rate);
        assert!(
            (0..1_000).contains(&(i128::from(builder) * 1_000 - due)),
            "builder rounding at {rate}"
        );
        assert_eq!(
            i128::from(fee_choice::at_rate(226, rate)),
            i128::from(builder),
            "fee rounding at {rate}"
        );
    }
}

//! Private command guards called from the real core before signing.
use super::{excess_agreed, lock_quote, pick_denominations};
use crate::real::ops::{pool::stopped_shield_first, tokens::same_decimals};
use evolite_api::{CoreError, MixedLockQuote, tokens::parse_amount};

fn pool_quote(amount: i64) -> MixedLockQuote {
    // One fully mixed denomination, including its 100-duff tail.
    let values = [10_000_100];
    let choice = pick_denominations(amount.try_into().unwrap(), &values).unwrap();
    let quote = lock_quote(amount, &choice, &values);
    assert_eq!(quote.coins, 1);
    assert_eq!(quote.nominal, 10_000_000);
    assert_eq!(quote.excess, 10_000_000 - amount);
    quote
}

#[test]
fn pool_lock_requires_the_new_excess_after_a_one_duff_edit() {
    let shown = pool_quote(8_999_999);
    let current = pool_quote(8_999_998);
    assert!(shown.confirm && current.confirm);
    assert_eq!(excess_agreed(&shown, shown.excess), Ok(()));
    assert_eq!(
        excess_agreed(&current, shown.excess),
        Err(CoreError::MixedExcess {
            excess: 1_000_002,
            suggested: None
        })
    );
    assert_eq!(excess_agreed(&current, current.excess), Ok(()));
}

#[test]
fn pool_lock_does_not_reuse_explicit_consent_at_the_free_boundary() {
    let shown = pool_quote(8_999_999);
    let current = pool_quote(9_000_000);
    assert!(shown.confirm && !current.confirm);
    assert_eq!(excess_agreed(&shown, shown.excess), Ok(()));
    // A fresh request at the boundary needs no extra approval. A nonzero
    // approval from a different preview must not authorize the edited request.
    assert_eq!(excess_agreed(&current, 0), Ok(()));
    assert_eq!(
        excess_agreed(&current, shown.excess),
        Err(CoreError::MixedExcess {
            excess: 1_000_000,
            suggested: None
        }),
        "stale explicit pool approval survived a one-duff edit"
    );
}

#[test]
fn pending_pool_lock_rejects_both_directions_of_amount_drift() {
    let locked = Some(5_000_000);
    assert_eq!(stopped_shield_first(locked, 5_000_000), Ok(()));
    for requested in [4_999_999, 5_000_001] {
        assert!(matches!(
            stopped_shield_first(locked, requested),
            Err(CoreError::NotAvailable(_))
        ));
        assert_eq!(stopped_shield_first(None, requested), Ok(()));
    }
}

#[test]
fn token_units_require_the_precision_used_for_confirmation() {
    // The text remains valid on either contract. The same text now means
    // ten times as many units, or one tenth as many.
    for (kept, proved, old_units, new_units) in [(2, 3, 125, 1_250), (3, 2, 1_250, 125)] {
        assert_eq!(parse_amount("1.25", kept), Ok(old_units));
        assert_eq!(parse_amount("1.25", proved), Ok(new_units));
        assert_eq!(same_decimals(Some(kept), kept), Ok(()));
        assert!(matches!(
            same_decimals(Some(proved), kept),
            Err(CoreError::Failed(_))
        ));
        assert!(matches!(
            same_decimals(None, kept),
            Err(CoreError::Failed(_))
        ));
        assert_eq!(same_decimals(Some(proved), proved), Ok(()));
    }
}

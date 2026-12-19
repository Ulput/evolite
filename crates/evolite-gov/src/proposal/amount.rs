use crate::{COIN, Error, MAX_MONEY};

pub fn format_money(duffs: u64) -> String {
    let mut value = format!("{}.{:08}", duffs / COIN, duffs % COIN);
    while value.ends_with('0') && value.as_bytes()[value.len() - 3] != b'.' {
        value.pop();
    }
    value
}

/// Convert a validated positive JSON number to duffs without rounding. The
/// exponent is applied to decimal digits, never to a floating-point amount.
pub(super) fn exact_duffs(token: &str) -> Result<u64, Error> {
    let (mantissa, exponent) = match token.split_once(['e', 'E']) {
        Some((mantissa, exponent)) => (
            mantissa,
            exponent.parse::<i32>().map_err(|_| Error::InexactAmount)?,
        ),
        None => (token, 0),
    };
    let (whole, fraction) = mantissa.split_once('.').unwrap_or((mantissa, ""));
    let digits = format!("{whole}{fraction}");
    let significant = digits.trim_start_matches('0').trim_end_matches('0');
    if significant.is_empty() {
        return Ok(0);
    }
    let trailing = digits.len() - digits.trim_end_matches('0').len();
    let shift = i64::from(exponent) + 8 + trailing as i64 - fraction.len() as i64;
    if !(0..=19).contains(&shift) {
        return Err(Error::InexactAmount);
    }
    significant
        .parse::<u64>()
        .ok()
        .and_then(|n| n.checked_mul(10_u64.pow(shift as u32)))
        .ok_or(Error::InexactAmount)
}

/// Core governance/superblock.cpp ParsePaymentAmount applies extra eligibility
/// rules when allocating a superblock. These do not gate proposal validation.
pub fn parse_payment_amount(token: &str) -> Result<u64, Error> {
    if token.is_empty()
        || token.len() > 20
        || !token.bytes().all(|b| b.is_ascii_digit() || b == b'.')
        || serde_json::from_str::<&serde_json::value::RawValue>(token).is_err()
    {
        return Err(Error::PaymentAmount);
    }
    exact_duffs(token)
        .ok()
        .filter(|&n| n <= MAX_MONEY)
        .ok_or(Error::PaymentAmount)
}

//! Demo transactions grouped by local calendar day.
use chrono::{DateTime, Local, TimeZone};
use evolite_api::{Activity, ActivityKind, Duffs, Proof, Timestamp};

/// The designer's frames and the tests (`--screen activity-mixing*`, `overview-mixing`): a day
/// of mixing yesterday — a preparation, four rounds and a collateral paid — and a payment from
/// the mixed coins the same day, which stays a line of its own (A1).
pub fn example_day(now: DateTime<Local>, tip: u32) -> Vec<Activity> {
    use evolite_api::{Chain, Detail, Flow, layer};
    let yesterday = now.date_naive().pred_opt().unwrap_or(now.date_naive());
    let at = |h: u32, m: u32| {
        yesterday
            .and_hms_opt(h, m, 0)
            .and_then(|t| Local.from_local_datetime(&t).earliest())
            .map_or(0, |t| t.timestamp())
    };
    let line = |n: u64, kind: ActivityKind, at: Timestamp, amount: Duffs| {
        let (layers, flow) = match kind {
            ActivityKind::IntoMixing => (layer::CORE | layer::MIXED, Flow::Between),
            ActivityKind::Sent { .. } => (layer::MIXED, Flow::Out),
            _ => (layer::MIXED, Flow::Between),
        };
        let id = EXAMPLE_IDS + n;
        Activity {
            id,
            kind,
            chain: Chain::Core,
            at,
            amount,
            proof: Proof::ChainLock,
            txid: Some(format!("{id:016x}{}", "5c".repeat(24))),
            fee: (amount < 0).then_some(-amount),
            block: Some(tip.saturating_sub(8 - n as u32)),
            address: None,
            layers,
            flow,
            key: String::new(),
            detail: None,
            note: None,
            rate: None,
            tax_transfer: false,
        }
    };
    let coinjoin = |n: u32| format!("yMixD{n:02}q7Kp2Wm9Nq6Tv1Bx8Hd3Lc5Fs4Gj");
    let denominations = (1..=5)
        .map(|n| (coinjoin(n), 10_000_100))
        .collect::<Vec<_>>();
    let mut prep = line(1, ActivityKind::IntoMixing, at(10, 0), -374);
    prep.detail = Some(Box::new(Detail {
        own_from: vec!["yXk3Tq9mD8vJw2RfL6pN4sB7cH1eZ5aG9f".into()],
        own_to: denominations.clone(),
        ..Detail::default()
    }));
    let mut paid = line(
        8,
        ActivityKind::Sent {
            to: "yZr4Kp8Wm2Nq6Tv1Bx9Hd3Lc7Fs5Gj0Aa".into(),
        },
        at(12, 30),
        -10_002_200,
    );
    paid.fee = Some(2_200);
    paid.address = Some("yZr4Kp8Wm2Nq6Tv1Bx9Hd3Lc7Fs5Gj0Aa".into());
    let mut out = vec![
        paid,
        line(7, ActivityKind::Mixing { fee: 0 }, at(12, 5), 0),
        line(6, ActivityKind::Mixing { fee: 0 }, at(11, 40), 0),
        line(5, ActivityKind::Mixing { fee: 10_000 }, at(11, 10), -10_000),
        line(4, ActivityKind::Mixing { fee: 0 }, at(10, 45), 0),
        line(3, ActivityKind::Mixing { fee: 0 }, at(10, 20), 0),
        prep,
    ];
    for act in out
        .iter_mut()
        .filter(|a| matches!(a.kind, ActivityKind::Mixing { .. }))
    {
        act.fee = match act.kind {
            ActivityKind::Mixing { fee } if fee > 0 => Some(fee),
            _ => None,
        };
        act.detail = Some(Box::new(Detail {
            own_from: denominations.iter().map(|(a, _)| a.clone()).collect(),
            own_to: denominations.clone(),
            ..Detail::default()
        }));
    }
    out
}

/// The ids of [`example_day`]'s lines start after this.
pub const EXAMPLE_IDS: u64 = 0x0052_0000;

/// Puts [`example_day`] into a wallet's `activity` once, each line before the first older one —
/// the wallet's own lines keep their order.
pub fn with_example_day(activity: &mut Vec<Activity>, now: DateTime<Local>, tip: u32) {
    if activity
        .iter()
        .any(|a| a.id > EXAMPLE_IDS && a.id <= EXAMPLE_IDS + 8)
    {
        return;
    }
    for act in example_day(now, tip) {
        let at = activity
            .iter()
            .position(|old| old.at > 0 && old.at < act.at)
            .unwrap_or(activity.len());
        activity.insert(at, act);
    }
}

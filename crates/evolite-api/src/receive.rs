//! Previously used Core addresses reconstructed from wallet history.
use crate::{Activity, ActivityKind, Chain, Timestamp};

/// An address of ours that received before, from the history.
#[derive(Debug, PartialEq)]
pub struct PastAddress {
    pub address: String,
    pub received: i64,
    pub payments: u32,
    pub last: Timestamp,
}

/// Our Core addresses that received payments, newest first, without `current` (shown above).
/// A transfer between our own addresses counts for the address it came to.
/// Never an address of the CoinJoin account — one line saying so is enough.
pub fn past_addresses(history: &[Activity], current: &str) -> Vec<PastAddress> {
    let coinjoin: std::collections::HashSet<&str> = history
        .iter()
        .filter(|act| act.detail.as_ref().is_some_and(|d| d.coinjoin_address))
        .filter_map(|act| act.address.as_deref())
        .collect();
    let mut out: Vec<PastAddress> = Vec::new();
    for act in history {
        let (Chain::Core, Some(address)) = (act.chain, &act.address) else {
            continue;
        };
        if coinjoin.contains(address.as_str()) {
            continue;
        }
        let amount = match act.kind {
            ActivityKind::Received { .. } => act.amount,
            ActivityKind::SelfTransfer { moved } | ActivityKind::IdentityTransfer { moved, .. } => {
                moved
            }
            _ => continue,
        };
        if address == current || amount <= 0 {
            continue;
        }
        match out.iter_mut().find(|p| &p.address == address) {
            Some(p) => {
                p.received += amount;
                p.payments += 1;
                p.last = p.last.max(act.at);
            }
            None => out.push(PastAddress {
                address: address.clone(),
                received: amount,
                payments: 1,
                last: act.at,
            }),
        }
    }
    out.sort_by_key(|p| std::cmp::Reverse(p.last));
    out
}

//! Sends on Platform of this run — credits and the pool's — from "Sign" until the history has
//! them. Platform answers in seconds for credits and in tens of seconds for the pool
//! (the proof is built first); until then the history showed nothing, and a payment that is not
//! there gets made twice. A send shows as "being sent" at once and goes when its own line comes:
//! the journal's for credits, the pool's for the pool. Kept in memory: after a restart the
//! history shows what Platform took. The Core payments' counterpart is [`crate::real::outgoing`].

use crate::real::journal::What;
use evolite_api::{Activity, ActivityKind, Chain, Duffs, Proof, Timestamp};

/// How long a send Platform took may wait for its line before it goes anyway: the journal's
/// line comes with the answer, the pool's with the next read of the pool's store.
const LINE_WAIT: Timestamp = 5 * 60;

/// A send Platform has not answered, or whose line is not in the history yet.
struct Pending {
    key: u64,
    /// The line it shows as, and the line that takes its place has.
    kind: ActivityKind,
    amount: Duffs,
    at: Timestamp,
    /// When Platform took it; `None` while it has not answered.
    taken: Option<Timestamp>,
    // Allocated before a pool withdrawal starts. A different send cannot settle it.
    payout: Option<String>,
}

#[derive(Default)]
pub struct PlatformSending {
    next: u64,
    pending: Vec<Pending>,
    /// The lines that took a send's place: never another one's.
    used: std::collections::HashSet<u64>,
}

impl PlatformSending {
    /// A send of `amount` that the history will show as `kind` (`CreditTransfer`, `Withdrawal`
    /// or `PoolSent`) is being signed: it shows at once. The key is for [`Self::answered`].
    pub fn start(&mut self, kind: ActivityKind, amount: Duffs, at: Timestamp) -> u64 {
        self.next += 1;
        self.pending.push(Pending {
            key: self.next,
            kind,
            amount,
            at,
            taken: None,
            payout: None,
        });
        self.next
    }

    pub(super) fn set_payout(&mut self, key: u64, address: &str) {
        if let Some(p) = self.pending.iter_mut().find(|p| p.key == key) {
            p.payout = Some(address.to_owned());
        }
    }

    /// Platform answered: refused (`taken` false) — gone at once, nothing left the wallet; taken,
    /// or maybe taken — shown until its line arrives or the in-memory wait expires.
    pub fn answered(&mut self, key: u64, taken: bool, at: Timestamp) {
        if taken {
            if let Some(p) = self.pending.iter_mut().find(|p| p.key == key) {
                p.taken = Some(at);
            }
        } else {
            self.pending.retain(|p| p.key != key);
        }
    }

    /// The history with the sends it does not show yet added. A send is shown until a line of
    /// its kind made since it was signed is there (each line stands for one send, in this
    /// snapshot and every later one; the pool's store has its own "being sent" line once the
    /// proof is built), or — taken by Platform — [`LINE_WAIT`] after the answer with no such line.
    pub fn apply(&mut self, mut history: Vec<Activity>, now: Timestamp) -> Vec<Activity> {
        let used = &mut self.used;
        // A generic pool send can also appear as PoolToCore. Reserve each exact
        // withdrawal match before allowing a generic send to claim the same line.
        for withdrawals in [true, false] {
            self.pending.retain(|p| {
                if matches!(p.kind, ActivityKind::PoolToCore { .. }) != withdrawals {
                    return true;
                }
                let line = history.iter().find(|a| {
                    a.chain == Chain::Platform
                        && a.at >= p.at
                        && same_kind(&p.kind, &a.kind)
                        && (!withdrawals
                            || (p.payout.is_some()
                                && p.payout == a.address
                                && a.amount
                                    .checked_add(a.fee.unwrap_or(0))
                                    .and_then(i64::checked_neg)
                                    == Some(p.amount)))
                        && !used.contains(&a.id)
                });
                if let Some(line) = line {
                    used.insert(line.id);
                    return false;
                }
                p.taken.is_none_or(|t| now < t + LINE_WAIT)
            });
        }
        history.extend(self.pending.iter().map(|p| Activity {
            // Below this run's Core payments' ids (`u64::MAX - key`).
            id: u64::MAX - (1 << 32) - p.key,
            kind: p.kind.clone(),
            chain: Chain::Platform,
            at: p.at,
            // Platform's fee is known once it answers, with the line.
            amount: -p.amount,
            proof: Proof::Sending,
            txid: None,
            fee: None,
            block: None,
            address: None,
            layers: crate::layers::of(&p.kind, Chain::Platform).0,
            flow: crate::layers::of(&p.kind, Chain::Platform).1,
            key: String::new(),
            detail: None,
            note: None,
            rate: None,
            tax_transfer: false,
        }));
        history
    }
}

/// The line a send of credits becomes, as [`crate::real::journal::activity`] shows its entry.
pub fn credits_line(what: &What) -> ActivityKind {
    match what {
        // No status before Platform's document is read.
        What::Withdrawal { to, .. } => ActivityKind::Withdrawal {
            to: to.clone(),
            status: None,
        },
        What::Credits { to, .. } => ActivityKind::CreditTransfer { to: to.clone() },
        // From the Platform addresses: as the journal's line will show it.
        What::AddressSent { to } => ActivityKind::AddressSent { to: to.clone() },
        What::AddressWithdrawal { to } => ActivityKind::AddressWithdrawal {
            to: to.clone(),
            status: None,
        },
        What::AddressTopUp { identity } => ActivityKind::TopUp {
            identity: identity.clone(),
            creates: false,
            credits: evolite_api::Credits::Added,
        },
        // Not a send; never asked for.
        other => {
            debug_assert!(false, "not a send of credits: {other:?}");
            ActivityKind::CreditTransfer { to: String::new() }
        }
    }
}

/// Whether a history line has a compatible kind. Core withdrawals also check the payout
/// and amount. Credit lines can carry extra information such as a withdrawal's status.
fn same_kind(sent: &ActivityKind, line: &ActivityKind) -> bool {
    use ActivityKind as K;
    match (sent, line) {
        // A payment to an address of ours becomes «to your Core balance».
        (K::PoolSent, K::PoolSent | K::SelfTransfer { .. } | K::PoolToCore { .. }) => true,
        (K::PoolToCore { .. }, K::PoolToCore { .. } | K::PoolSent) => true,
        (K::CreditTransfer { to: a, .. }, K::CreditTransfer { to: b, .. }) => a == b,
        (K::Withdrawal { to: a, .. }, K::Withdrawal { to: b, .. }) => a == b,
        (K::AddressSent { to: a }, K::AddressSent { to: b }) => a == b,
        (K::AddressWithdrawal { to: a, .. }, K::AddressWithdrawal { to: b, .. }) => a == b,
        (K::TopUp { identity: a, .. }, K::TopUp { identity: b, .. }) => a == b,
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(id: u64, kind: ActivityKind, at: Timestamp) -> Activity {
        Activity {
            id,
            kind,
            chain: Chain::Platform,
            at,
            amount: -10_500,
            proof: Proof::Proved,
            txid: None,
            fee: Some(500),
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

    fn sending(shown: &[Activity]) -> Vec<&Activity> {
        shown.iter().filter(|a| a.proof == Proof::Sending).collect()
    }

    fn credits(to: &str) -> ActivityKind {
        ActivityKind::CreditTransfer { to: to.into() }
    }

    #[test]
    fn credits_show_at_once_and_until_the_journal_has_them() {
        let mut out = PlatformSending::default();
        let key = out.start(credits("@bob"), 10_000, 1_000);
        let shown = out.apply(Vec::new(), 1_000);
        assert_eq!(sending(&shown).len(), 1, "shown while Platform answers");
        assert_eq!(shown[0].kind, credits("@bob"));
        assert_eq!(
            (shown[0].amount, shown[0].chain),
            (-10_000, Chain::Platform)
        );

        // An older line to the same payee, and one to another: not this send.
        let old = vec![
            line(1, credits("@bob"), 999),
            line(2, credits("@eve"), 1_003),
        ];
        assert_eq!(sending(&out.apply(old.clone(), 1_003)).len(), 1);

        // Taken: still shown until the line is there (a snapshot between the two).
        out.answered(key, true, 1_004);
        assert_eq!(sending(&out.apply(old.clone(), 1_004)).len(), 1);
        let mut now = old;
        now.push(line(3, credits("@bob"), 1_004));
        let shown = out.apply(now.clone(), 1_004);
        assert!(sending(&shown).is_empty(), "the journal has it");
        assert_eq!(shown.len(), 3, "and only once");
        assert!(sending(&out.apply(now, 1_005)).is_empty(), "gone for good");
    }

    #[test]
    fn a_refused_send_is_gone_and_a_taken_one_without_a_line_goes_later() {
        let mut out = PlatformSending::default();
        let key = out.start(credits("yXaddress"), 10_000, 1_000);
        out.answered(key, false, 1_002);
        assert!(out.apply(Vec::new(), 1_002).is_empty());

        let key = out.start(ActivityKind::PoolSent, 10_000, 2_000);
        out.answered(key, true, 2_030);
        assert_eq!(
            sending(&out.apply(Vec::new(), 2_030 + LINE_WAIT - 1)).len(),
            1
        );
        assert!(out.apply(Vec::new(), 2_030 + LINE_WAIT).is_empty());
    }

    #[test]
    fn exact_payout_precedes_generic_pool_send_in_either_order() {
        let withdrawal = ActivityKind::PoolToCore { arrived: false };
        for withdrawal_first in [false, true] {
            for kind in [withdrawal.clone(), ActivityKind::PoolSent] {
                let mut out = PlatformSending::default();
                for (at, to_core) in [(100, withdrawal_first), (110, !withdrawal_first)] {
                    let key = if to_core {
                        let key = out.start(withdrawal.clone(), 10_000, at);
                        out.set_payout(key, "ours");
                        key
                    } else {
                        out.start(ActivityKind::PoolSent, 20_000, at)
                    };
                    out.answered(key, true, at + 1);
                }
                let mut payout = line(7, kind, 120);
                payout.address = Some("ours".into());
                for now in [120, 121] {
                    let shown = out.apply(vec![payout.clone()], now);
                    let pending = sending(&shown);
                    assert_eq!(pending.len(), 1);
                    assert_eq!(pending[0].kind, ActivityKind::PoolSent);
                    assert_eq!(pending[0].amount, -20_000);
                }
                let mut payment = line(8, ActivityKind::PoolSent, 122);
                payment.amount = -20_500;
                let shown = out.apply(vec![payout, payment], 122);
                assert_eq!(shown.len(), 2);
                assert!(sending(&shown).is_empty());
            }
        }
    }

    #[test]
    fn each_line_takes_the_place_of_one_send() {
        let mut out = PlatformSending::default();
        out.start(ActivityKind::PoolSent, 10_000, 1_000);
        out.start(ActivityKind::PoolSent, 20_000, 1_001);
        // The pool's store has the first one: its own "being sent" line, not two.
        let mut pool = line(7, ActivityKind::PoolSent, 1_020);
        pool.proof = Proof::Sending;
        let shown = out.apply(vec![pool.clone()], 1_020);
        assert_eq!(shown.len(), 2, "the store's line and the second send");
        assert_eq!(shown[1].amount, -20_000);
        pool.proof = Proof::Proved;
        let shown = out.apply(vec![pool], 1_040);
        assert_eq!(sending(&shown).len(), 1, "one line, one send");
        let own = line(8, ActivityKind::SelfTransfer { moved: 0 }, 1_041);
        assert!(sending(&out.apply(vec![own], 1_041)).is_empty());
    }
}

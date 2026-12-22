//! Registered inside governance::proposals::tests for the private Store API.
use super::{Network, Payment, SignedProposal, Store, StoreError, draft, rpc_accepted, signed};
use crate::reliability::state_model::{
    Root,
    facts::{self, Fee},
    recovery_child,
    table::{self, EMPTY, Event, Event::*, Reply, State},
    trace,
};
use key_wallet::dashcore::{Transaction, consensus::deserialize};
use std::collections::HashSet;

const CHILD: &str = "governance::proposals::tests::state_model::recover_child";
const SUBJECT: &str = "fixture";

#[test]
#[ignore = "only the recovery supervisor may start this child"]
fn recover_child() {
    recovery_child(|path, barrier| {
        let db = Store::open_existing(path, Network::Testnet)
            .expect("read journal")
            .expect("missing journal");
        let rows = db.own_proposals(SUBJECT).expect("read recovery candidates");
        let [row] = rows.as_slice() else {
            panic!("missing recovery candidate")
        };
        let hash = row.signed.object.hash();
        let Some(barrier) = barrier else { return };
        // Stop after authenticating the saved proposal, before committing
        // the new observation. Resuming instead would change the payment.
        barrier();
        drop(db);
        let db = Store::open(path, Network::Testnet).expect("reopen for write");
        db.record_payment(SUBJECT, hash, Payment::InMempool, Some(0), 680)
            .unwrap();
    });
}

#[derive(Default)]
struct Releases {
    calls: u32,
    changed: bool,
}

fn apply(
    db: &Store,
    fixture: &SignedProposal,
    releases: &mut Releases,
    event: Event,
    step: usize,
) -> std::result::Result<Reply, StoreError> {
    let hash = fixture.object.hash();
    let now = 700 + step as i64;
    let payment = |fact, depth, time| db.record_payment(SUBJECT, hash, fact, depth, time);
    match event {
        Draft => db.save_draft(SUBJECT, &draft(fixture.draft.clone()), 600)?,
        Cancel => {
            if !db.discard_draft(SUBJECT, "draft")? {
                return Ok(Reply::Absent);
            }
        }
        Save => db.save_signed(SUBJECT, fixture, 601)?,
        Begin | TooSoon | Retry => {
            let at = match event {
                Begin => 610,
                TooSoon => 669,
                _ => 670,
            };
            let bytes = db.begin_broadcast(SUBJECT, hash, at)?;
            releases.calls += 1;
            releases.changed |= bytes != fixture.fee_tx;
        }
        Refused => payment(Payment::NotSent, None, 671)?,
        Reopen | CrashInRecovery | InspectInChild => {} // Handled by the connection owner.
        AbortRecovery => {
            db.db
                .execute_batch(
                    "CREATE TEMP TRIGGER fail_recovery AFTER UPDATE OF facts ON own_proposals
                 BEGIN SELECT RAISE(ABORT,'controlled refusal'); END;",
                )
                .expect("install refusal");
            let result = payment(Payment::InMempool, Some(0), 680);
            db.db
                .execute_batch("DROP TRIGGER fail_recovery")
                .expect("remove refusal");
            result?;
        }
        Mempool => payment(Payment::InMempool, Some(0), 690)?,
        InvalidProof => payment(Payment::Paid, Some(5), 695)?,
        Six => payment(Payment::Paid, Some(6), now)?,
        Submit => db.record_submission(SUBJECT, hash, rpc_accepted(), now)?,
        Echo => db.record_echo(SUBJECT, hash, 2, true, now)?,
        ReorgToFive => payment(Payment::Confirming { confirmations: 5 }, Some(5), now)?,
    }
    Ok(Reply::Ok)
}

fn readable<T>(value: std::result::Result<T, StoreError>) -> std::result::Result<T, StoreError> {
    match value {
        Err(StoreError::Unavailable) => panic!("journal read unavailable"),
        result => result,
    }
}

fn compare(
    db: &Store,
    root: &Root,
    fixture: &SignedProposal,
    releases: &Releases,
    expected: State,
) -> Option<&'static str> {
    let rows = usize::from(expected.fee.is_some());
    if root.counts() != (usize::from(expected.draft), rows, rows) {
        return Some("durable draft, proposal or distinct fee count");
    }
    if releases.changed || releases.calls != expected.attempts {
        return Some("released fee identity or count");
    }
    let Ok(draft) = readable(db.draft(SUBJECT)) else {
        return Some("draft read");
    };
    if draft.is_some() != expected.draft || draft.is_some_and(|d| d.fields != fixture.draft) {
        return Some("draft content");
    }
    let Ok(held) = readable(db.held_inputs_all_wallets()) else {
        return Some("reservation read");
    };
    // Decode the original transaction inputs independently of SignedProposal::outpoints.
    let tx: Transaction = deserialize(&fixture.fee_tx).expect("synthetic fee encoding");
    let inputs: HashSet<_> = tx.input.iter().map(|i| i.previous_output).collect();
    assert!(!inputs.is_empty());
    let protect = expected.fee.is_some_and(|fee| fee != Fee::Paid);
    if (protect && held != inputs) || (!protect && !held.is_empty()) {
        return Some("reserved input set");
    }
    let Ok(row) = readable(db.proposal(SUBJECT, fixture.object.hash())) else {
        return Some("proposal read");
    };
    let Some(row) = row else {
        return expected.fee.is_some().then_some("lost fee");
    };
    if row.signed.fee_tx != fixture.fee_tx || row.signed.object != fixture.object {
        return Some("immutable fee or proposal");
    }
    if facts::observed(row.payment_fact, row.fee_confirmations) != expected.fee {
        return Some("payment evidence");
    }
    if row.fee_attempt_count != expected.attempts {
        return Some("durable attempt count");
    }
    if row.rpc_attempt_count != expected.submissions
        || row.submission_attempt_count != expected.submissions
        || row.rpc_submitted_at.is_some() != (expected.submissions > 0)
    {
        return Some("governance submissions");
    }
    if row.confirmed_at.is_some() != expected.public
        || row.in_budget_list != expected.public
        || row.echo_peers != if expected.public { 2 } else { 0 }
    {
        return Some("publication evidence");
    }
    None
}

fn replay(fixture: &SignedProposal, plan: &[(Event, State)]) -> Option<trace::Mismatch> {
    let mut root = Root::new();
    let mut db = Store::open(root.path(), Network::Testnet).expect("create journal");
    let mut releases = Releases::default();
    let mut mismatch = None;
    for (index, &(event, expected)) in plan.iter().enumerate() {
        if matches!(
            event,
            Reopen | CrashInRecovery | InspectInChild | AbortRecovery
        ) {
            drop(db);
            if matches!(event, CrashInRecovery | InspectInChild) {
                root.recover(CHILD, matches!(event, CrashInRecovery));
            }
            if !root
                .path()
                .join("governance-testnet.sqlite")
                .try_exists()
                .expect("journal path")
            {
                root.close();
                return Some((index, "lost journal"));
            }
            db = Store::open(root.path(), Network::Testnet).expect("reopen journal");
        }
        let reply =
            apply(&db, fixture, &mut releases, event, index).unwrap_or_else(|error| match error {
                StoreError::Cooldown => Reply::Cooldown,
                StoreError::Conflict => Reply::Conflict,
                StoreError::Invalid => Reply::Invalid,
                StoreError::Unavailable if matches!(event, AbortRecovery) => Reply::Unavailable,
                StoreError::SameNameInProgress { hash } if hash == fixture.object.hash() => {
                    Reply::Duplicate
                }
                StoreError::Unavailable => panic!("journal unavailable"),
                _ => Reply::Unexpected,
            });
        let difference = compare(&db, &root, fixture, &releases, expected)
            .or_else(|| (reply != expected.reply).then_some("transition result"));
        if let Some(reason) = difference {
            mismatch = Some((index, reason));
            break;
        }
    }
    drop(db);
    root.close();
    mismatch
}

async fn scenario(events: &[Event]) {
    let fixture = signed().await;
    trace::check(events, EMPTY, table::next, |plan| replay(&fixture, plan));
}

#[tokio::test]
async fn cancelled_draft_and_late_cancel_cannot_create_or_erase_a_fee() {
    scenario(&[
        Draft, Cancel, Reopen, Save, Draft, Save, Cancel, Save, Reopen,
    ])
    .await;
}

#[tokio::test]
async fn first_refusal_is_distinct_from_a_refused_retry() {
    scenario(&[Draft, Save, Begin, Refused, Reopen]).await;
    scenario(&[
        Draft, Save, Begin, Reopen, TooSoon, Retry, Refused, Reopen, Reopen,
    ])
    .await;
}

#[tokio::test]
async fn interrupted_and_refused_recovery_preserve_the_unknown_fee() {
    scenario(&[
        Draft,
        Save,
        Begin,
        CrashInRecovery,
        AbortRecovery,
        InspectInChild,
        InspectInChild,
        Mempool,
        Mempool,
        InvalidProof,
        Reopen,
    ])
    .await;
}

#[tokio::test]
async fn reorg_restores_protection_and_invalidates_old_echoes() {
    scenario(&[
        Draft,
        Save,
        Begin,
        Six,
        Submit,
        Echo,
        ReorgToFive,
        Reopen,
        Submit,
        Echo,
        Six,
        Reopen,
    ])
    .await;
}

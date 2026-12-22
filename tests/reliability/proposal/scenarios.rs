use super::evidence::Record;
use super::*;
use crate::governance::GovernanceService;
use crate::reliability::process::{Harness, Stop};
use crate::reliability::transport::{Counts, Fault, Receiver};
use serde_json::json;
use std::io;
use std::time::{Duration, Instant};

#[path = "../preview_signing/proposal.rs"]
mod preview_signing;

const CHILD: &str = "reliability::proposal::proposal_child";

struct Run {
    fee: Receiver,
    gov: Receiver,
    harness: Harness,
}

impl Run {
    fn new(fees: Vec<(u64, Fault)>, objects: Vec<(u64, Fault)>) -> io::Result<Self> {
        let mut harness = Harness::new()?;
        let root = harness.root();
        let fee = Receiver::start(&root.join(FEE), fees, evidence::payment)?;
        let gov = Receiver::start(&root.join(OBJECT), objects, evidence::object)?;
        fs::write(root.join("receiver.port"), fee.port().to_string())?;
        fs::write(root.join("object.port"), gov.port().to_string())?;
        write_blocks(root, HEIGHT, None);
        harness.run(CHILD, "fund", Stop::Finish)?;
        assert_eq!(fee.counts()?, Counts::default());
        assert_eq!(gov.counts()?, Counts::default());
        evidence::empty_journals(harness.root());
        evidence::unsigned(harness.root());
        Ok(Self { fee, gov, harness })
    }

    fn run(&mut self, phase: &str) -> io::Result<()> {
        if matches!(phase, "rpc" | "published_rpc") {
            assert!(
                fs::read(self.harness.root().join(RPC_TRACE))?.is_empty(),
                "stale RPC submit evidence"
            );
        }
        let receiver = if phase == "rpc" { &self.gov } else { &self.fee };
        let mut probe = || receiver.try_suppressed(1);
        let stop = match phase {
            "saved" | "begun" | "recovering" | "paid" => Stop::Crash,
            "lost" | "rpc" => Stop::Receiver(&mut probe),
            _ => Stop::Finish,
        };
        self.harness.run(CHILD, phase, stop)
    }

    fn audit(&self, sends: u64, objects: u64, rpc: bool, spent: bool) -> Record {
        evidence::check(
            self.harness.root(),
            &self.fee,
            &self.gov,
            sends,
            objects,
            rpc,
            spent,
        )
    }

    fn include(&self, depth: u32) -> io::Result<()> {
        let accepted = self.fee.accepted_bytes(1)?.expect("no committed deposit");
        write_blocks(self.harness.root(), HEIGHT + depth, Some(&accepted));
        Ok(())
    }

    fn close(self) -> io::Result<()> {
        self.fee.finish()?;
        self.gov.finish()?;
        self.harness.close()
    }

    fn initial(&mut self, phase: &str) -> io::Result<Record> {
        self.run(phase)?;
        let sent = !matches!(phase, "saved" | "begun" | "rejected");
        let row = self.audit(u64::from(sent), 0, false, false);
        let facts = &row.facts;
        let unsent = matches!(phase, "saved" | "rejected");
        assert!(facts["payment"] == if unsent { "NotSent" } else { "OutcomeUnknown" });
        assert!(facts["attempts"] == u32::from(phase != "saved"));
        assert!(facts["first_attempt"].is_null() == (phase == "saved"));
        assert!(facts["broadcast_ok"] == (phase == "sent"));
        assert!(facts["submission_attempts"] == 0 && facts["paid"].is_null());
        Ok(row)
    }

    fn retry(&mut self, previous: &Record) -> io::Result<()> {
        self.run("retry")?;
        let after = self.audit(1, 0, false, false);
        assert!(after.fee == previous.fee && after.object == previous.object);
        assert!(after.facts["payment"] == "OutcomeUnknown" && after.facts["broadcast_ok"] == true);
        assert!(after.facts["attempts"] == previous.facts["attempts"].as_u64().unwrap() + 1);
        Ok(())
    }

    // Crash during an actual reconciliation, after the verifier has found six
    // confirmations but before the client commits its local result. Even if
    // a previous receipt was lost, no new signing or deposit is authorized.
    fn finish_p2p(mut self, lost_rpc: bool, spent: bool) -> io::Result<()> {
        let before = self.audit(1, u64::from(lost_rpc), lost_rpc, spent);
        self.include(6)?;
        self.run("recovering")?;
        let interrupted = self.audit(1, u64::from(lost_rpc), lost_rpc, spent);
        assert!(interrupted.facts == before.facts);
        self.run("p2p")?;
        let count = 3 + u64::from(lost_rpc);
        let after = self.audit(1, count, lost_rpc, true);
        assert!(after.fee == before.fee && after.object == before.object);
        let facts = &after.facts;
        assert!(facts["attempts"] == before.facts["attempts"]);
        assert!(facts["payment"] == "Paid" && facts["confirmations"] == 6);
        assert!(facts["payment_height"] == HEIGHT + 1 && facts["transport"] == 1);
        assert!(facts["submitted"].is_i64() && facts["confirmed"].is_i64());
        assert!(facts["submission_attempts"] == 1 && facts["rpc_attempts"] == 0);
        assert!(facts["accepted"] == 3 && facts["echoes"] == 2);
        self.run("stable")?;
        let stable = self.audit(1, count, lost_rpc, true);
        assert!(stable.facts == after.facts && stable.object == after.object);
        assert!(stable.fee == after.fee);
        self.close()
    }
}

fn p2p_script() -> Vec<(u64, Fault)> {
    (2..=4).map(|id| (id, Fault::Reply)).collect()
}

#[test]
fn saved_signature_survives_before_first_attempt() -> io::Result<()> {
    let mut run = Run::new(vec![(1, Fault::Reply)], p2p_script())?;
    let saved = run.initial("saved")?;
    run.retry(&saved)?;
    run.finish_p2p(false, false)
}

#[test]
fn interrupted_begin_requires_reconciliation_before_send() -> io::Result<()> {
    let mut run = Run::new(vec![(1, Fault::Reply)], p2p_script())?;
    let begun = run.initial("begun")?;
    run.run("cooldown")?;
    assert!(run.audit(0, 0, false, false).facts == begun.facts);
    run.retry(&begun)?;
    run.finish_p2p(false, false)
}

#[test]
fn incomplete_header_history_blocks_retry_until_the_same_chain_is_restored() -> io::Result<()> {
    let mut run = Run::new(vec![(1, Fault::Reply)], p2p_script())?;
    let begun = run.initial("begun")?;
    let segment = run
        .harness
        .root()
        .join("spv/testnet/block_headers/segment_000000.dat");
    let intact = fs::read(&segment)?;
    let mut broken = intact.clone();
    let start = HISTORY_FLOOR as usize * HEADER_WIDTH;
    broken[start..start + HEADER_WIDTH].fill(0);
    assert!(broken != intact);
    fs::write(&segment, &broken)?;

    // The tip, clock, signed bytes and receiver script are identical on
    // both retries. Only the gap below the tip prevents the first send.
    run.run("retry")?;
    let blocked = run.audit(0, 0, false, false);
    assert!(blocked.facts == begun.facts);
    assert!(blocked.fee == begun.fee && blocked.object == begun.object);
    assert!(fs::read(&segment)? == broken);

    fs::write(&segment, &intact)?;
    run.retry(&begun)?;
    run.finish_p2p(false, false)
}

#[test]
fn lost_deposit_receipt_survives_refused_retry_and_late_proof() -> io::Result<()> {
    let mut run = Run::new(vec![(1, Fault::Suppress)], p2p_script())?;
    let lost = run.initial("lost")?;
    for phase in ["unavailable", "conflict", "duplicate"] {
        run.run(phase)?;
        assert!(run.audit(1, 0, false, false).facts == lost.facts);
    }
    run.run("refuse_retry")?;
    let refused = run.audit(1, 0, false, false);
    assert!(refused.facts["prior_unknown"] == true && refused.facts["attempts"] == 2);
    assert!(refused.facts["payment"] == "OutcomeUnknown");
    assert!(refused.facts["first_attempt"] == lost.facts["first_attempt"]);
    run.include(1)?;
    run.run("shallow")?;
    let shallow = run.audit(1, 0, false, false);
    assert!(shallow.facts["payment"] == json!({"Confirming":{"confirmations":1}}));
    run.finish_p2p(false, false)
}

#[test]
fn paid_deposit_resumes_before_governance_submission() -> io::Result<()> {
    let mut run = Run::new(vec![(1, Fault::Reply)], p2p_script())?;
    run.initial("sent")?;
    run.include(6)?;
    run.run("paid")?;
    let paid = run.audit(1, 0, false, true);
    assert!(paid.facts["payment"] == "Paid" && paid.facts["submission_attempts"] == 0);
    run.finish_p2p(false, true)
}

// A suppressed server reply alone cannot rule out a client-side timeout.
fn verify_rpc_crash(trace: &[u8], elapsed: Duration) -> io::Result<()> {
    match trace {
        b"entered\n" => {}
        b"entered\nreturned\n" => {
            return Err(io::Error::other("RPC submit returned before kill"));
        }
        _ => return Err(io::Error::other("missing or unexpected RPC submit trace")),
    }
    if elapsed >= GovernanceService::RPC_REQUEST_TIMEOUT {
        return Err(io::Error::new(
            io::ErrorKind::TimedOut,
            "RPC kill and wait reached the request deadline",
        ));
    }
    Ok(())
}

#[test]
fn lost_rpc_receipt_resumes_same_object_over_p2p() -> io::Result<()> {
    let mut objects = p2p_script();
    objects.insert(0, (1, Fault::Suppress));
    let mut run = Run::new(vec![(1, Fault::Reply)], objects)?;
    run.initial("sent")?;
    run.include(6)?;
    // Include process startup and preflight. Stop::Receiver returns success
    // only after the external commit, suppression signal and verified kill.
    let started = Instant::now();
    run.run("rpc")?;
    let elapsed = Instant::now()
        .checked_duration_since(started)
        .ok_or_else(|| io::Error::other("RPC monotonic clock moved backwards"))?;
    let trace = fs::read(run.harness.root().join(RPC_TRACE))?;
    verify_rpc_crash(&trace, elapsed)?;
    // Replay the same evidence at and beyond the deadline without waiting.
    let limit = GovernanceService::RPC_REQUEST_TIMEOUT;
    for late in [limit, limit + Duration::from_nanos(1)] {
        let error = verify_rpc_crash(&trace, late).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::TimedOut);
        assert_eq!(
            error.to_string(),
            "RPC kill and wait reached the request deadline"
        );
    }
    let lost = run.audit(1, 1, true, true);
    assert!(lost.facts["payment"] == "Paid" && lost.facts["rpc_submitted"].is_null());
    assert!(lost.facts["submitted"].is_null() && lost.facts["submission_attempts"] == 0);
    run.finish_p2p(true, true)
}

#[test]
fn clean_rpc_receipt_is_not_independent_publication() -> io::Result<()> {
    let mut run = Run::new(vec![(1, Fault::Reply)], vec![(1, Fault::Reply)])?;
    let saved = run.initial("sent")?;
    run.include(6)?;
    run.run("published_rpc")?;
    // Even an immediate kill could not validate a trace with a real return.
    let trace = fs::read(run.harness.root().join(RPC_TRACE))?;
    let error = verify_rpc_crash(&trace, Duration::ZERO).unwrap_err();
    assert_eq!(error.to_string(), "RPC submit returned before kill");
    let sent = run.audit(1, 1, true, true);
    assert!(sent.facts["payment"] == "Paid" && sent.facts["transport"] == 2);
    assert!(sent.facts["rpc_attempts"] == 1 && sent.facts["rpc_submitted"].is_i64());
    assert!(sent.facts["confirmed"].is_null() && sent.facts["echoes"] == 0);
    run.run("stable")?;
    assert!(run.audit(1, 1, true, true).facts == sent.facts);
    run.close()?;
    evidence::controls(&saved);
    Ok(())
}

#[test]
fn rejection_precedes_any_transmission() -> io::Result<()> {
    let mut run = Run::new(vec![(1, Fault::Reply)], p2p_script())?;
    let rejected = run.initial("rejected")?;
    run.retry(&rejected)?;
    run.finish_p2p(false, false)
}

#[test]
fn partial_reply_preserves_unknown_outcome() -> io::Result<()> {
    let mut run = Run::new(vec![(1, Fault::Partial)], p2p_script())?;
    let unknown = run.initial("unknown")?;
    run.run("unavailable")?;
    assert!(run.audit(1, 0, false, false).facts == unknown.facts);
    run.finish_p2p(false, false)
}

#[test]
fn cutoff_prevents_first_transmission_of_a_durable_fee() -> io::Result<()> {
    let mut run = Run::new(vec![], vec![])?;
    let saved = run.initial("begun")?;
    write_blocks(run.harness.root(), 4216, None);
    run.run("cutoff")?;
    assert!(run.audit(0, 0, false, false).facts == saved.facts);
    run.close()
}

#[test]
fn expired_unknown_deposit_can_be_found_but_never_published() -> io::Result<()> {
    let mut run = Run::new(vec![(1, Fault::Suppress)], vec![])?;
    run.initial("lost")?;
    run.run("expired")?;
    let expired = run.audit(1, 0, false, false);
    assert!(expired.facts["expired"] == true && expired.facts["payment"] == "OutcomeUnknown");
    run.include(6)?;
    run.run("late")?;
    let late = run.audit(1, 0, false, true);
    assert!(late.facts["expired"] == true && late.facts["payment"] == "Paid");
    assert!(late.facts["submission_attempts"] == 0);
    run.close()
}

#[test]
fn change_write_failure_and_changed_anchor_precede_signing() -> io::Result<()> {
    for phase in ["change_error", "fork"] {
        let mut run = Run::new(vec![], vec![])?;
        run.run(phase)?;
        evidence::unsigned(run.harness.root());
        assert_eq!(run.fee.counts()?, Counts::default());
        assert_eq!(run.gov.counts()?, Counts::default());
        run.close()?;
    }
    Ok(())
}

// Receiver self-check only. Use three independently reviewed and signed fees
// for the same object. The receiver must not deduplicate or reject a spend
// just because the name, burn script or a previous input is familiar.
#[test]
fn receiver_records_repeat_independent_payment_and_partial_conflicts() -> io::Result<()> {
    let mut run = Run::new(
        (1..=4).map(|id| (id, Fault::Reply)).collect(),
        vec![(1, Fault::Reply), (2, Fault::Reply)],
    )?;
    let original = run.initial("sent")?;
    let fee = SdkAdapter::new(run.fee.port());
    let object = SdkAdapter::new(run.gov.port());
    assert_eq!(fee.submit(2, &original.fee)?, Reply::Accepted);
    for id in 1..=2 {
        assert_eq!(object.submit(id, &original.object)?, Reply::Accepted);
    }
    assert_eq!(
        run.gov.counts()?,
        Counts {
            transmissions: 2,
            acceptances: 2,
            unique_objects: 1,
            accepted_objects: 1,
            ..Counts::default()
        }
    );
    for (phase, id) in [("independent", 3), ("overlap", 4)] {
        let mut control = Run::new(vec![(1, Fault::Reply)], vec![])?;
        control.run(phase)?;
        let raw = control.fee.accepted_bytes(1)?.unwrap();
        let tx: Transaction = deserialize(&raw).unwrap();
        let first: Transaction = deserialize(&original.fee).unwrap();
        assert!(tx.output[0] == first.output[0] && raw != original.fee);
        assert_eq!(fee.submit(id, &raw)?, Reply::Accepted);
        control.close()?;
    }
    assert_eq!(
        run.fee.counts()?,
        Counts {
            signer_entered: 1,
            signer_completed: 1,
            signed_object_ready: 1,
            ready_objects: 1,
            transmissions: 4,
            acceptances: 4,
            unique_objects: 3,
            accepted_objects: 3,
            conflicts: 2,
            effects: 2,
        }
    );
    run.close()
}

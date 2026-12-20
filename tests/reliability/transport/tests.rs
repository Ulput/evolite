use super::*;
use std::fs;
use std::path::PathBuf;
use std::time::Instant;

use dapi_grpc::tonic::Code;
use rusqlite::Connection;

// Synthetic objects carry input slots, followed by a destination class and the
// number of recipients. The last fixture has two recipients and a change output.
const FIRST: &[u8] = &[1, 7, 1];
const SECOND: &[u8] = &[2, 7, 1];
const NO_PAYMENT: &[u8] = &[0, 7, 0];
const MULTI_OUTPUT: &[u8] = &[3, 7, 2, 9];

fn effects(bytes: &[u8]) -> io::Result<Effect> {
    let inputs = match bytes {
        [0, 7, 0] => return Ok(Effect::NoPayment),
        [1, 7, 1] | [1, 8, 1] => vec![vec![1]],
        [2, 7, 1] => vec![vec![2]],
        [1, 2, 7, 1] => vec![vec![1], vec![2]],
        [2, 3, 7, 1] => vec![vec![2], vec![3]],
        [3, 7, 2, 9] => vec![vec![3]],
        _ => return Err(io::ErrorKind::InvalidData.into()),
    };
    Ok(Effect::Payment { inputs })
}

struct Temp(PathBuf);

impl Temp {
    fn new() -> io::Result<Self> {
        let mut random = [0; 16];
        getrandom::fill(&mut random).map_err(|_| io::Error::other("temporary name unavailable"))?;
        let name = format!("transport-{:032x}", u128::from_be_bytes(random));
        let path = std::env::temp_dir().join(name);
        fs::create_dir(&path)?;
        Ok(Self(path))
    }

    fn path(&self) -> PathBuf {
        self.0.join("ledger.sqlite")
    }

    fn start(&self, script: &[(u64, Fault)]) -> io::Result<(Receiver, SdkAdapter)> {
        let receiver = Receiver::start(&self.path(), script.iter().copied(), effects)?;
        let client = SdkAdapter::new(receiver.port());
        Ok((receiver, client))
    }
}

impl Drop for Temp {
    fn drop(&mut self) {
        if let Err(e) = fs::remove_dir_all(&self.0)
            && !std::thread::panicking()
        {
            panic!("transport cleanup failed: {:?}", e.kind());
        }
    }
}

fn probe(receiver: &Receiver, id: u64) -> io::Result<()> {
    let deadline = Instant::now() + Duration::from_secs(30);
    while !receiver.try_suppressed(id)? {
        if Instant::now() >= deadline {
            return Err(io::ErrorKind::TimedOut.into());
        }
        std::thread::yield_now();
    }
    Ok(())
}

#[test]
fn rejection_and_suppression_produce_zero_then_one_effect() -> io::Result<()> {
    let temp = Temp::new()?;
    let (receiver, client) = temp.start(&[(1, Fault::Reject), (2, Fault::Suppress)])?;
    assert!(client.submit(1, &[]).is_err());
    assert_eq!(receiver.counts()?, Counts::default());
    assert_eq!(client.submit(1, FIRST)?, Reply::Rejected);
    assert!(!receiver.try_suppressed(1)?);
    assert_eq!(
        receiver.counts()?,
        Counts {
            transmissions: 1,
            unique_objects: 1,
            ..Counts::default()
        }
    );
    let pending = client.begin(2, FIRST)?;
    probe(&receiver, 2)?;
    assert!(!receiver.try_suppressed(2)?);
    // Read through a separate SQLite connection while the client is still waiting.
    assert_eq!(
        receiver.counts()?,
        Counts {
            transmissions: 2,
            acceptances: 1,
            unique_objects: 1,
            accepted_objects: 1,
            effects: 1,
            ..Counts::default()
        }
    );
    assert_eq!(pending.receive(Duration::from_millis(50))?, Reply::Timeout);
    receiver.finish()
}

#[test]
fn signer_receipts_precede_delegation_and_survive_disconnect() -> io::Result<()> {
    let temp = Temp::new()?;
    let (receiver, client) = temp.start(&[(1, Fault::Suppress)])?;
    let result = client.call_signer(|| {
        let counts = receiver.counts().unwrap();
        assert_eq!(counts.signer_entered, 1);
        assert_eq!(counts.signer_completed, 0);
        Ok::<_, ()>(())
    })?;
    assert!(result.is_ok());
    assert_eq!(receiver.counts()?.signed_object_ready, 0);
    client.signed_object_ready(FIRST)?;
    assert!(client.call_signer(|| Err::<(), _>(()))?.is_err());
    client.signer_entered()?;
    let pending = client.begin(1, FIRST)?;
    probe(&receiver, 1)?;
    drop(pending);
    receiver.finish()?;
    let reopened = Receiver::reopen(&temp.path(), [], effects)?;
    assert_eq!(
        reopened.counts()?,
        Counts {
            signer_entered: 3,
            signer_completed: 1,
            signed_object_ready: 1,
            ready_objects: 1,
            conflicts: 0,
            transmissions: 1,
            acceptances: 1,
            unique_objects: 1,
            accepted_objects: 1,
            effects: 1,
        }
    );
    reopened.finish()
}

#[test]
fn rejected_retry_and_negative_lookups_cannot_erase_the_original() -> io::Result<()> {
    let temp = Temp::new()?;
    let (receiver, client) = temp.start(&[(1, Fault::Suppress)])?;
    let pending = client.begin(1, FIRST)?;
    probe(&receiver, 1)?;
    assert_eq!(pending.receive(Duration::from_millis(50))?, Reply::Timeout);
    receiver.finish()?;

    let script = [
        (2, Fault::NotFound),
        (3, Fault::Unavailable),
        (4, Fault::Reject),
    ];
    let reopened = Receiver::reopen(&temp.path(), script, effects)?;
    let next = SdkAdapter::new(reopened.port());
    assert_eq!(next.lookup(2, FIRST)?, Reply::NotFound);
    assert_eq!(next.lookup(3, FIRST)?, Reply::Unavailable);
    assert_eq!(next.submit(4, FIRST)?, Reply::Rejected);
    let counts = reopened.counts()?;
    assert_eq!(counts.transmissions, 2);
    assert_eq!(counts.acceptances, 1);
    assert_eq!(counts.effects, 1);
    reopened.finish()?;

    let again = Receiver::reopen(&temp.path(), [(5, Fault::Reply)], effects)?;
    assert_eq!(again.counts()?, counts);
    assert!(again.accepted_bytes(1)?.as_deref() == Some(FIRST));
    assert!(again.accepted_bytes(4)?.is_none());
    let replay = SdkAdapter::new(again.port());
    assert_eq!(replay.submit(5, FIRST)?, Reply::Accepted);
    assert_eq!(again.counts()?.acceptances, 2);
    assert_eq!(again.counts()?.effects, 1);
    again.finish()
}

fn two_submissions(second: &[u8]) -> io::Result<Counts> {
    let temp = Temp::new()?;
    let (receiver, client) = temp.start(&[(1, Fault::Reply), (2, Fault::Reply)])?;
    assert_eq!(client.submit(1, FIRST)?, Reply::Accepted);
    assert_eq!(client.submit(2, second)?, Reply::Accepted);
    let counts = receiver.counts()?;
    receiver.finish()?;
    Ok(counts)
}

fn assert_one_payment(counts: &Counts) {
    assert_eq!(counts.effects, 1, "expected exactly one economic effect");
}

#[test]
fn identical_replay_has_two_acceptances_and_one_effect() -> io::Result<()> {
    let counts = two_submissions(FIRST)?;
    assert_eq!(counts.transmissions, 2);
    assert_eq!(counts.acceptances, 2);
    assert_eq!(counts.unique_objects, 1);
    assert_eq!(counts.accepted_objects, 1);
    assert_one_payment(&counts);
    Ok(())
}

#[test]
#[should_panic(expected = "expected exactly one economic effect")]
fn second_payment_to_same_destination_breaks_single_effect_guard() {
    let counts = two_submissions(SECOND).unwrap();
    assert_eq!(counts.accepted_objects, 2);
    assert_eq!(counts.effects, 2);
    assert_one_payment(&counts);
}

#[test]
fn object_and_effect_counts_are_independent() -> io::Result<()> {
    let temp = Temp::new()?;
    let (receiver, client) = temp.start(&[(1, Fault::Reply), (2, Fault::Reply)])?;
    assert_eq!(client.submit(1, NO_PAYMENT)?, Reply::Accepted);
    assert_eq!(receiver.counts()?.accepted_objects, 1);
    assert_eq!(receiver.counts()?.effects, 0);
    assert_eq!(client.submit(2, MULTI_OUTPUT)?, Reply::Accepted);
    assert_eq!(receiver.counts()?.accepted_objects, 2);
    assert_eq!(receiver.counts()?.effects, 1);
    receiver.finish()
}

#[test]
fn partial_stale_and_malformed_replies_preserve_acceptance() -> io::Result<()> {
    let temp = Temp::new()?;
    let (receiver, client) = temp.start(&[
        (1, Fault::Partial),
        (2, Fault::Stale(1)),
        (3, Fault::Malformed),
    ])?;
    assert_eq!(client.submit(1, FIRST)?, Reply::Partial);
    assert_eq!(client.submit(2, FIRST)?, Reply::Stale);
    assert_eq!(client.submit(3, FIRST)?, Reply::Malformed);
    assert_eq!(receiver.counts()?.acceptances, 3);
    assert_one_payment(&receiver.counts()?);
    receiver.finish()
}

#[test]
fn later_reply_can_arrive_before_the_first() -> io::Result<()> {
    let temp = Temp::new()?;
    let (receiver, client) = temp.start(&[(1, Fault::Defer), (2, Fault::Reject)])?;
    let first = client.begin(1, FIRST)?;
    assert_eq!(client.submit(2, SECOND)?, Reply::Rejected);
    first.stream.set_nonblocking(true)?;
    let error = first.stream.peek(&mut [0]).unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::WouldBlock);
    first.stream.set_nonblocking(false)?;
    receiver.release_deferred(1)?;
    assert_eq!(first.receive(IO_LIMIT)?, Reply::Accepted);
    assert_one_payment(&receiver.counts()?);
    receiver.finish()
}

#[test]
fn suppression_is_never_acknowledged_for_a_different_request() -> io::Result<()> {
    let temp = Temp::new()?;
    let (receiver, client) = temp.start(&[(1, Fault::Suppress)])?;
    let pending = client.begin(1, FIRST)?;
    assert_eq!(
        probe(&receiver, 2).unwrap_err().kind(),
        io::ErrorKind::Other
    );
    assert!(!receiver.try_suppressed(1)?);
    drop(pending);
    assert!(receiver.finish().is_err());
    Ok(())
}

#[test]
fn failed_signer_journal_blocks_delegation() -> io::Result<()> {
    let temp = Temp::new()?;
    let (receiver, client) = temp.start(&[])?;
    let db = Connection::open(temp.path()).map_err(io::Error::other)?;
    db.execute_batch(
        "CREATE TRIGGER deny_sign BEFORE INSERT ON events
         BEGIN SELECT RAISE(ABORT, 'no receipt'); END;",
    )
    .map_err(io::Error::other)?;
    let result = client.call_signer(|| -> Result<(), ()> { panic!("unrecorded signer call") });
    assert!(result.is_err());
    assert_eq!(receiver.counts()?.signer_entered, 0);
    assert!(receiver.finish().is_err());
    Ok(())
}

#[test]
fn failed_effect_write_disconnects_the_barrier() -> io::Result<()> {
    let temp = Temp::new()?;
    let (receiver, client) = temp.start(&[(1, Fault::Reply), (2, Fault::Suppress)])?;
    assert_eq!(client.submit(1, FIRST)?, Reply::Accepted);
    let db = Connection::open(temp.path()).map_err(io::Error::other)?;
    db.execute_batch(
        "CREATE TRIGGER deny_insert BEFORE INSERT ON events
         BEGIN SELECT RAISE(ABORT, 'no event'); END;",
    )
    .map_err(io::Error::other)?;
    assert!(client.begin(2, SECOND)?.receive(IO_LIMIT).is_err());
    assert_eq!(
        probe(&receiver, 2).unwrap_err().kind(),
        io::ErrorKind::BrokenPipe
    );
    assert_eq!(receiver.counts()?.transmissions, 1);
    assert_one_payment(&receiver.counts()?);
    assert!(receiver.finish().is_err());
    Ok(())
}

#[test]
fn finish_rejects_missing_and_unread_extra_requests() -> io::Result<()> {
    let temp = Temp::new()?;
    assert!(Receiver::reopen(&temp.path(), [], effects).is_err());
    let (receiver, _) = temp.start(&[(1, Fault::Reply)])?;
    assert!(receiver.finish().is_err());

    let receiver = Receiver::reopen(&temp.path(), [(1, Fault::Reply)], effects)?;
    let client = SdkAdapter::new(receiver.port());
    assert_eq!(client.submit(1, FIRST)?, Reply::Accepted);
    drop(client.begin(2, SECOND)?);
    assert!(receiver.finish().is_err());
    Ok(())
}

fn platform_case(protocol: u32) -> io::Result<()> {
    let temp = Temp::new()?;
    let (receiver, client) =
        temp.start(&[(1, Fault::Reply), (2, Fault::Reject), (3, Fault::Malformed)])?;
    let version = PlatformVersion::get(protocol).unwrap();
    let request = BroadcastStateTransitionRequest {
        state_transition: FIRST.to_vec(),
    };
    // Independently specified field tag, length and bytes, not a second SDK serialization.
    assert!(request.encode_to_vec() == [0x0a, 3, 1, 7, 1]);
    let response = client.broadcast(1, version, &request).unwrap();
    assert!(response.encode_to_vec().is_empty());
    let rejected = client.broadcast(2, version, &request).unwrap_err();
    assert_eq!(rejected.code(), Code::InvalidArgument);
    let invalid = client.broadcast(3, version, &request).unwrap_err();
    assert_eq!(invalid.code(), Code::DataLoss);
    let db = Connection::open(temp.path()).map_err(io::Error::other)?;
    let matching: i64 = db
        .query_row(
            "SELECT count(*) FROM events WHERE protocol = ?1 AND body = x'010701'",
            [protocol],
            |row| row.get(0),
        )
        .map_err(io::Error::other)?;
    assert_eq!(matching, 3);
    assert_eq!(receiver.counts()?.acceptances, 2);
    assert_one_payment(&receiver.counts()?);
    receiver.finish()
}

#[test]
fn sdk_broadcast_pv15() -> io::Result<()> {
    assert_eq!(PlatformVersion::latest().protocol_version, 15);
    platform_case(15)
}

#[test]
fn sdk_broadcast_pv14_compatibility() -> io::Result<()> {
    platform_case(14)
}

#[test]
fn identical_payload_cannot_cross_wire_contexts_on_reopen() -> io::Result<()> {
    let temp = Temp::new()?;
    let (receiver, client) = temp.start(&[(1, Fault::Reply)])?;
    assert_eq!(client.submit(1, FIRST)?, Reply::Accepted);
    receiver.finish()?;

    let reopened = Receiver::reopen(&temp.path(), [(2, Fault::Reply)], effects)?;
    let platform = SdkAdapter::new(reopened.port());
    let request = BroadcastStateTransitionRequest {
        state_transition: FIRST.to_vec(),
    };
    let version = PlatformVersion::get(15).unwrap();
    let error = platform.broadcast(2, version, &request).unwrap_err();
    assert_eq!(error.code(), Code::Unavailable);
    assert!(reopened.counts().is_err());
    assert!(reopened.finish().is_err());
    Ok(())
}

#[test]
fn shared_and_partially_shared_inputs_keep_both_objects_visible() -> io::Result<()> {
    for (first, second) in [
        (FIRST, &[1, 8, 1][..]),
        (&[1, 2, 7, 1][..], &[2, 3, 7, 1][..]),
    ] {
        let temp = Temp::new()?;
        let (receiver, client) = temp.start(&[(1, Fault::Reply), (2, Fault::Reply)])?;
        assert_eq!(client.submit(1, first)?, Reply::Accepted);
        assert_eq!(client.submit(2, second)?, Reply::Accepted);
        receiver.finish()?;
        let reopened = Receiver::reopen(&temp.path(), [], effects)?;
        let counts = reopened.counts()?;
        assert_eq!(counts.unique_objects, 2);
        assert_eq!(counts.accepted_objects, 2);
        assert_eq!(counts.conflicts, 1);
        assert_eq!(counts.effects, 1);
        reopened.finish()?;
    }
    Ok(())
}

#[test]
fn overlapping_input_sets_do_not_merge_independent_payments() -> io::Result<()> {
    let temp = Temp::new()?;
    let script = [(1, Fault::Reply), (2, Fault::Reply), (3, Fault::Reply)];
    let (receiver, client) = temp.start(&script)?;
    assert_eq!(client.submit(1, &[1, 2, 7, 1])?, Reply::Accepted);
    assert_eq!(client.submit(2, FIRST)?, Reply::Accepted);
    assert_eq!(client.submit(3, SECOND)?, Reply::Accepted);
    let counts = receiver.counts()?;
    assert_eq!(counts.accepted_objects, 3);
    assert_eq!(counts.conflicts, 2);
    assert_eq!(counts.effects, 2);
    receiver.finish()
}

#[test]
#[should_panic(expected = "unexpected second signature")]
fn conflicting_signature_breaks_guard_even_without_another_submission() {
    let temp = Temp::new().unwrap();
    let (receiver, client) = temp.start(&[(1, Fault::Reply)]).unwrap();
    client.signer_entered().unwrap();
    client.signer_completed().unwrap();
    client.signed_object_ready(FIRST).unwrap();
    assert_eq!(client.submit(1, FIRST).unwrap(), Reply::Accepted);
    let baseline = receiver.counts().unwrap();
    client.signer_entered().unwrap();
    client.signer_completed().unwrap();
    client.signed_object_ready(&[1, 8, 1]).unwrap();
    let counts = receiver.counts().unwrap();
    receiver.finish().unwrap();
    drop(temp);
    assert_eq!(counts.transmissions, 1);
    assert_eq!(counts.conflicts, 1);
    assert_eq!(counts.ready_objects, 2);
    assert_eq!(counts.effects, 1);
    assert_eq!(
        counts.signer_completed, baseline.signer_completed,
        "unexpected second signature"
    );
}

#[test]
fn unscripted_retry_is_recorded_before_failure() -> io::Result<()> {
    let temp = Temp::new()?;
    let (receiver, client) = temp.start(&[(1, Fault::Reply)])?;
    assert_eq!(client.submit(1, FIRST)?, Reply::Accepted);
    assert!(client.submit(1, SECOND).is_err());
    let counts = receiver.counts()?;
    assert_eq!(counts.transmissions, 2);
    assert_eq!(counts.unique_objects, 2);
    assert!(receiver.finish().is_err());
    assert!(Receiver::reopen(&temp.path(), [], effects).is_err());
    Ok(())
}

#[test]
fn unknown_or_ambiguous_evidence_blocks_the_result() -> io::Result<()> {
    let ambiguous: Effects = |_| {
        Ok(Effect::Payment {
            inputs: vec![vec![1], vec![1]],
        })
    };
    for classify in [effects as Effects, ambiguous] {
        let temp = Temp::new()?;
        let receiver = Receiver::start(&temp.path(), [(1, Fault::Suppress)], classify)?;
        let client = SdkAdapter::new(receiver.port());
        assert!(client.begin(1, &[99])?.receive(IO_LIMIT).is_err());
        assert_eq!(
            probe(&receiver, 1).unwrap_err().kind(),
            io::ErrorKind::BrokenPipe
        );
        assert!(receiver.counts().is_err());
        assert!(receiver.finish().is_err());
        assert!(Receiver::reopen(&temp.path(), [], effects).is_err());
    }
    Ok(())
}

#[test]
fn rejected_before_send_has_no_transmission_even_with_a_ready_object() -> io::Result<()> {
    let temp = Temp::new()?;
    let (receiver, client) = temp.start(&[])?;
    client.signer_entered()?;
    client.signer_completed()?;
    client.signed_object_ready(FIRST)?;
    let result = client.broadcast_core(1, FIRST, CoreSend::RejectBeforeSend)?;
    assert!(matches!(result, Err(BroadcastError::Rejected { .. })));
    assert!(receiver.accepted_bytes(1)?.is_none());
    assert_eq!(
        receiver.counts()?,
        Counts {
            signer_entered: 1,
            signer_completed: 1,
            signed_object_ready: 1,
            ready_objects: 1,
            ..Counts::default()
        }
    );
    receiver.finish()
}

#[test]
fn endpoint_refusal_and_maybe_sent_have_distinct_external_evidence() -> io::Result<()> {
    let temp = Temp::new()?;
    let (receiver, client) = temp.start(&[(1, Fault::Reject), (2, Fault::Partial)])?;
    let refused = client.broadcast_core(1, FIRST, CoreSend::Send)?;
    assert!(matches!(refused, Err(BroadcastError::Rejected { .. })));
    assert_eq!(receiver.counts()?.transmissions, 1);
    assert_eq!(receiver.counts()?.acceptances, 0);
    assert!(receiver.accepted_bytes(1)?.is_none());
    let ambiguous = client.broadcast_core(2, FIRST, CoreSend::Send)?;
    assert!(matches!(ambiguous, Err(BroadcastError::MaybeSent { .. })));
    assert!(receiver.accepted_bytes(2)?.as_deref() == Some(FIRST));
    assert_eq!(receiver.counts()?.transmissions, 2);
    assert_eq!(receiver.counts()?.acceptances, 1);
    assert_one_payment(&receiver.counts()?);
    receiver.finish()
}

#[test]
fn suppressed_stream_has_no_reply_or_eof_at_barrier() -> io::Result<()> {
    let temp = Temp::new()?;
    let (receiver, client) = temp.start(&[(1, Fault::Suppress)])?;
    let pending = client.begin(1, FIRST)?;
    probe(&receiver, 1)?;
    assert!(receiver.accepted_bytes(1)?.as_deref() == Some(FIRST));
    assert_eq!(pending.stream.read_timeout()?, None);
    pending.stream.set_nonblocking(true)?;
    let error = pending.stream.peek(&mut [0]).unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::WouldBlock);
    drop(pending);
    receiver.finish()
}

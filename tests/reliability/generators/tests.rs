use std::io::ErrorKind;

use super::Outcome::{Failed, Inapplicable, Passed};
use super::Step::*;
use super::*;

const FIRST: Replay = Replay { seed: 0, index: 0 };

#[test]
fn replay_encoding_is_canonical_and_versioned() {
    for (text, expected) in [
        ("g1:0000000000000000:00000000", FIRST),
        (
            "g1:ffffffffffffffff:ffffffff",
            Replay {
                seed: u64::MAX,
                index: u32::MAX,
            },
        ),
    ] {
        assert_eq!(text.parse::<Replay>(), Ok(expected));
        assert_eq!(expected.to_string(), text);
    }
    for text in [
        "g2:0000000000000000:00000000",
        "g1:0000000000000000:0",
        "g1:000000000000000A:00000000",
        "g1:+000000000000000:00000000",
        "g1:10000000000000000:00000000",
        "g1:0000000000000000:100000000",
        "g1:0000000000000000:00000000\n",
        "g1:0000000000000000:00000000:0",
    ] {
        assert!(text.parse::<Replay>().is_err());
    }
}

#[test]
fn fixed_vectors_pin_draws_and_traversal() {
    let first = FIRST.generate();
    assert_eq!(first.amount, 152_655);
    assert_eq!(first.inputs[0].value, 305_310);
    assert_eq!(
        first.steps,
        [
            SuppressReply,
            Reopen,
            Unavailable,
            TryReuse,
            Stale,
            NotFound,
            Observed,
            Reopen
        ]
    );

    // This offset starts one draw into the zero-seeded SplitMix64 sequence.
    let replay: Replay = "g1:8af5257b971b82c5:00000010".parse().unwrap();
    assert_eq!(
        replay.generate(),
        Case {
            amount: 0x1b39_896a_51a8_749b,
            inputs: vec![Input {
                slot: 0,
                value: 0xf88b_b8a8_724c_81ec,
            }],
            state: State::Signed,
            steps: vec![Observed, Reorg],
        }
    );

    let at = |index| {
        Replay {
            seed: u64::MAX,
            index,
        }
        .generate()
    };
    let forward: Vec<_> = (0..64).map(at).collect();
    for index in (0..64).rev() {
        assert_eq!(forward[index as usize], at(index));
    }
    assert_ne!(forward[0], first);
}

fn fixture(index: u32) -> Case {
    Replay { index, ..FIRST }.generate()
}

#[test]
fn payment_inputs_and_delivery_outcomes_are_distinct() {
    let pair = fixture(0).inputs;
    assert_eq!(pair.len(), 2);
    assert_eq!((pair[0].slot, pair[1].slot), (0, 1));
    assert_eq!(pair[0].value, pair[1].value);
    assert!(pair[0].value > fixture(0).amount);
    assert_eq!(fixture(1).steps, [RejectBeforeSend, Reopen, Retry]);
    assert_eq!(
        fixture(2).steps,
        [MaybeSent, Reopen, NotFound, Retry, Observed]
    );
}

#[test]
fn corpus_covers_amount_and_input_boundaries() {
    let empty = fixture(3);
    assert_eq!(empty.amount, 0);
    assert!(empty.inputs.is_empty() && empty.steps.is_empty());
    assert_eq!((fixture(4).amount, fixture(4).inputs[0].value), (1, 0));
    assert_eq!((fixture(5).amount, fixture(5).inputs[0].value), (1, 1));
    for (index, delta) in [(6, -1), (7, 0), (8, 1)] {
        let case = fixture(index);
        assert_eq!(
            i128::from(case.inputs[0].value) - i128::from(case.amount),
            delta
        );
    }
    assert_eq!(fixture(9).amount, u64::MAX);
    assert_eq!(fixture(9).inputs[0].value, u64::MAX);
    let overflow = fixture(10).inputs;
    assert_eq!(overflow[0].value.checked_add(overflow[1].value), None);
    let duplicate = fixture(11).inputs;
    assert_eq!(duplicate[0], duplicate[1]);
    let split = fixture(12);
    assert_eq!((split.inputs[0].slot, split.inputs[1].slot), (u32::MAX, 0));
    assert_eq!(split.inputs[0].value + split.inputs[1].value, split.amount);
    assert_eq!(fixture(13).amount, (1_u64 << 63) - 1);
    assert_eq!(fixture(14).amount, 1_u64 << 63);
}

// Synthetic predicate only. Removing a required step changes the class;
// dropping the second coin changes only the reason.
type Violation = Failure<&'static str, &'static str>;
type Evaluation = Result<Outcome<&'static str, &'static str>, ErrorKind>;
type Trace = Record<&'static str, &'static str>;
const TARGET: Violation = Failure {
    class: "selection",
    reason: "second slot reused",
};

fn violation(case: &Case) -> Evaluation {
    if !case.steps.contains(&SuppressReply) || !case.steps.contains(&TryReuse) {
        return Ok(Failed(Failure {
            class: "delivery",
            ..TARGET
        }));
    }
    let Some(input) = case.inputs.iter().find(|input| input.slot == 1) else {
        return Ok(Failed(Failure {
            reason: "missing second slot",
            ..TARGET
        }));
    };
    if case.amount >= 37 && input.value >= 50 {
        Ok(Failed(TARGET))
    } else {
        Ok(Passed)
    }
}

fn baseline() -> Trace {
    minimize(FIRST, violation).unwrap()
}

#[test]
fn reduction_preserves_class_reason_and_slot_identity() {
    let record = baseline();
    assert_eq!(record.failure, TARGET);
    assert_eq!(
        record.minimal,
        Case {
            amount: 37,
            inputs: vec![Input { slot: 1, value: 50 }],
            state: State::Fresh,
            steps: vec![SuppressReply, TryReuse],
        }
    );
    let replay = record.replay.to_string().parse().unwrap();
    assert_eq!(minimize(replay, violation).unwrap(), record);
    assert_eq!(verify(&record, violation), Ok(()));
}

#[test]
fn replay_rejects_reordered_steps_and_inputs() {
    let mut record = baseline();
    record.original.steps.swap(0, 1);
    assert_eq!(verify(&record, violation), Err(ReplayError::OrderChanged));
    record.original.steps.swap(0, 1);
    record.original.inputs.reverse();
    assert_eq!(verify(&record, violation), Err(ReplayError::OrderChanged));
    record.original.inputs.reverse();
    assert_eq!(verify(&record, violation), Ok(()));
}

#[test]
fn replay_enforces_probe_order_and_multiplicity() {
    let mut record = baseline();
    let mut first_edit = record.original.clone();
    assert_eq!(first_edit.steps.pop(), Some(Reopen));
    assert_eq!(record.probes[1].0, first_edit);
    assert_eq!(record.probes[1].1, record.probes[2].1);
    record.probes.swap(1, 2);
    assert_eq!(verify(&record, violation), Err(ReplayError::OrderChanged));
    record.probes.swap(1, 2);
    assert_eq!(verify(&record, violation), Ok(()));
    assert!(record.probes.pop().is_some());
    assert_eq!(verify(&record, violation), Err(ReplayError::OrderChanged));
}

#[test]
fn replay_detects_changed_rejected_probe_even_with_same_minimum() {
    let record = baseline();
    let changed = |case: &Case| -> Evaluation {
        let mut outcome = violation(case)?;
        if let Failed(failure) = &mut outcome
            && failure.class == "delivery"
        {
            failure.reason = "different observation";
        }
        Ok(outcome)
    };
    assert_eq!(minimize(FIRST, changed).unwrap().minimal, record.minimal);
    assert_eq!(verify(&record, changed), Err(ReplayError::OutcomeChanged));
    assert_eq!(
        verify(&record, |_| Ok::<_, ErrorKind>(Passed)),
        Err(ReplayError::OutcomeChanged)
    );
    assert_eq!(verify(&record, violation), Ok(()));
}

#[test]
#[should_panic(expected = "generator replay rejected: MinimumChanged")]
fn replay_rejects_unreduced_example() {
    let mut record = baseline();
    record.minimal = record.original.clone();
    verify(&record, violation).expect("generator replay rejected");
}

#[test]
fn passing_or_unstable_cases_cannot_be_reported_as_failures() {
    let empty = Replay { index: 3, ..FIRST };
    assert_eq!(
        minimize(empty, |_| -> Evaluation { Ok(Passed) }),
        Err(ReplayError::NoFailure)
    );
    assert_eq!(
        minimize(empty, |_| -> Evaluation { Ok(Inapplicable) }),
        Err(ReplayError::Inapplicable)
    );
    let mut initial = true;
    let unstable = minimize(empty, |_| -> Evaluation {
        if std::mem::take(&mut initial) {
            Ok(Failed(TARGET))
        } else {
            Ok(Passed)
        }
    });
    assert_eq!(unstable, Err(ReplayError::UnstableFailure));
}

#[test]
fn probe_limit_does_not_return_a_partial_minimum() {
    // Coupled values can fall by at most two units per field per pass.
    let result = minimize(Replay { index: 8, ..FIRST }, |case| -> Evaluation {
        match case.inputs.first() {
            None => Ok(Inapplicable),
            Some(input) if input.value.abs_diff(case.amount) <= 1 => Ok(Failed(TARGET)),
            Some(_) => Ok(Passed),
        }
    });
    assert_eq!(result.err(), Some(ReplayError::ProbeLimit));
}

#[test]
fn replay_distinguishes_inapplicable_from_passed_with_same_minimum() {
    let record = baseline();
    let skip = |case: &Case| -> Evaluation {
        match violation(case)? {
            Passed => Ok(Inapplicable),
            outcome => Ok(outcome),
        }
    };
    let skipped = minimize(FIRST, skip).unwrap();
    assert_eq!(skipped.minimal, record.minimal);
    assert_eq!(verify(&record, skip), Err(ReplayError::OutcomeChanged));
    assert_eq!(
        verify(&skipped, violation),
        Err(ReplayError::OutcomeChanged)
    );
    assert_eq!(verify(&skipped, skip), Ok(()));
    assert_eq!(verify(&record, violation), Ok(()));
}

// Include a passing candidate where swallowing an error could hide the fault.
fn fault_positions(record: &Trace) -> [usize; 5] {
    let rejected = record
        .probes
        .iter()
        .position(|(_, outcome)| outcome != &Failed(TARGET))
        .unwrap();
    let passed = record
        .probes
        .iter()
        .position(|(_, outcome)| outcome == &Passed)
        .unwrap();
    [0, 1, rejected, passed, record.probes.len() - 1]
}

fn fail_once(at: usize, calls: &mut usize) -> impl FnMut(&Case) -> Evaluation + '_ {
    move |case| {
        let index = *calls;
        *calls += 1;
        if index == at {
            Err(ErrorKind::TimedOut)
        } else {
            violation(case)
        }
    }
}

#[test]
fn minimization_aborts_on_execution_error_without_a_record() {
    let record = baseline();
    for at in fault_positions(&record) {
        let mut calls = 0;
        let result = minimize(FIRST, fail_once(at, &mut calls));
        assert_eq!(result, Err(ReplayError::Execution(ErrorKind::TimedOut)));
        assert_eq!(calls, at + 1);
    }
    assert_eq!(baseline(), record);
}

#[test]
fn verification_aborts_on_execution_error_before_comparing_outcomes() {
    let record = baseline();
    for at in fault_positions(&record) {
        let mut calls = 0;
        let result = verify(&record, fail_once(at, &mut calls));
        assert_eq!(result, Err(ReplayError::Execution(ErrorKind::TimedOut)));
        assert_eq!(calls, at + 1);
    }
    assert_eq!(verify(&record, violation), Ok(()));
}

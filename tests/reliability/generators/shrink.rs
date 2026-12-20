use super::{Case, Replay, State};

// A limit is a harness error. Never report a partially reduced case as minimal.
const MAX_PROBES: usize = 4096;

/// Use stable codes for both fields. The reason must identify the exact invariant.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct Failure<C, R> {
    pub(crate) class: C,
    pub(crate) reason: R,
}

/// Only completed evaluations enter the replay trace.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum Outcome<C, R> {
    Passed,
    Inapplicable,
    Failed(Failure<C, R>),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ReplayError<E> {
    Execution(E),
    NoFailure,
    Inapplicable,
    UnstableFailure,
    ProbeLimit,
    OrderChanged,
    OutcomeChanged,
    MinimumChanged,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct Record<C, R> {
    pub(crate) replay: Replay,
    pub(crate) original: Case,
    pub(crate) failure: Failure<C, R>,
    pub(crate) minimal: Case,
    // Keep rejected candidates too. Equal minima can hide different executions.
    pub(super) probes: Vec<(Case, Outcome<C, R>)>,
}

/// Find a local minimum under single deletions, a reset to Fresh and subtraction
/// of powers of two. Start each evaluation from a fresh fixture. Return Err
/// for execution failures, using a safe error code without private context.
pub(crate) fn minimize<C: Clone + Eq, R: Clone + Eq, E>(
    replay: Replay,
    mut evaluate: impl FnMut(&Case) -> Result<Outcome<C, R>, E>,
) -> Result<Record<C, R>, ReplayError<E>> {
    let original = replay.generate();
    let mut probes = Vec::new();
    let (minimal, failure) = reduce(original.clone(), |case| {
        if probes.len() == MAX_PROBES {
            return Err(ReplayError::ProbeLimit);
        }
        let outcome = evaluate(case).map_err(ReplayError::Execution)?;
        probes.push((case.clone(), outcome.clone()));
        Ok(outcome)
    })?;
    Ok(Record {
        replay,
        original,
        failure,
        minimal,
        probes,
    })
}

/// Regenerate and reduce independently, checking the input before each call
/// and its exact outcome before the reducer can take a different branch.
pub(crate) fn verify<C: Eq, R: Eq, E>(
    record: &Record<C, R>,
    mut evaluate: impl FnMut(&Case) -> Result<Outcome<C, R>, E>,
) -> Result<(), ReplayError<E>> {
    let original = record.replay.generate();
    if original != record.original {
        return Err(ReplayError::OrderChanged);
    }
    let mut probes = record.probes.iter();
    let (minimal, failure) = reduce(original, |case| {
        let (expected, outcome) = probes.next().ok_or(ReplayError::OrderChanged)?;
        if case != expected {
            return Err(ReplayError::OrderChanged);
        }
        let actual = evaluate(case).map_err(ReplayError::Execution)?;
        if &actual != outcome {
            return Err(ReplayError::OutcomeChanged);
        }
        Ok(actual)
    })?;
    if probes.next().is_some() {
        return Err(ReplayError::OrderChanged);
    }
    if failure != record.failure {
        return Err(ReplayError::OutcomeChanged);
    }
    if minimal != record.minimal {
        return Err(ReplayError::MinimumChanged);
    }
    Ok(())
}

fn reduce<C: Eq, R: Eq, E>(
    mut case: Case,
    mut probe: impl FnMut(&Case) -> Result<Outcome<C, R>, ReplayError<E>>,
) -> Result<(Case, Failure<C, R>), ReplayError<E>> {
    let failure = match probe(&case)? {
        Outcome::Passed => return Err(ReplayError::NoFailure),
        Outcome::Inapplicable => return Err(ReplayError::Inapplicable),
        Outcome::Failed(failure) => failure,
    };
    let mut accept = |current: &mut Case, candidate: Case| -> Result<bool, ReplayError<E>> {
        if matches!(probe(&candidate)?, Outcome::Failed(found) if found == failure) {
            *current = candidate;
            Ok(true)
        } else {
            Ok(false)
        }
    };

    'shrink: loop {
        // Preserve relative order and slot identities, including duplicate slots.
        for index in (0..case.steps.len()).rev() {
            let mut candidate = case.clone();
            candidate.steps.remove(index);
            if accept(&mut case, candidate)? {
                continue 'shrink;
            }
        }
        for index in (0..case.inputs.len()).rev() {
            let mut candidate = case.clone();
            candidate.inputs.remove(index);
            if accept(&mut case, candidate)? {
                continue 'shrink;
            }
        }
        if case.state != State::Fresh {
            let mut candidate = case.clone();
            candidate.state = State::Fresh;
            if accept(&mut case, candidate)? {
                continue;
            }
        }

        // Try the payment first, then input values in their existing order.
        // Repeat structural edits after a numeric change unlocks a deletion.
        let mut changed = false;
        for field in 0..=case.inputs.len() {
            for bit in (0..64).rev() {
                let mut candidate = case.clone();
                let value = if field == 0 {
                    &mut candidate.amount
                } else {
                    &mut candidate.inputs[field - 1].value
                };
                if let Some(smaller) = value.checked_sub(1_u64 << bit) {
                    *value = smaller;
                    changed |= accept(&mut case, candidate)?;
                }
            }
        }
        if !changed {
            break;
        }
    }
    if !matches!(probe(&case)?, Outcome::Failed(found) if found == failure) {
        return Err(ReplayError::UnstableFailure);
    }
    Ok((case, failure))
}

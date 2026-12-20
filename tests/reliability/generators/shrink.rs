use super::{Case, Replay, State};

// A limit is a harness error. Never report a partially reduced case as minimal.
const MAX_PROBES: usize = 4096;

/// Use stable codes for both fields. The reason must identify the exact invariant.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct Failure<C, R> {
    pub(crate) class: C,
    pub(crate) reason: R,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ReplayError {
    NoFailure,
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
    pub(super) probes: Vec<(Case, Option<Failure<C, R>>)>,
}

/// Find a local minimum under single deletions, a reset to Fresh and subtraction
/// of powers of two. Start each evaluation from a fresh fixture. Return None for a passing or
/// inapplicable case. Infrastructure errors must abort the test independently.
pub(crate) fn minimize<C: Clone + Eq, R: Clone + Eq>(
    replay: Replay,
    mut evaluate: impl FnMut(&Case) -> Option<Failure<C, R>>,
) -> Result<Record<C, R>, ReplayError> {
    let original = replay.generate();
    let mut probes = Vec::new();
    let (minimal, failure) = reduce(original.clone(), |case| {
        if probes.len() == MAX_PROBES {
            return Err(ReplayError::ProbeLimit);
        }
        let outcome = evaluate(case);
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
pub(crate) fn verify<C: Eq, R: Eq>(
    record: &Record<C, R>,
    mut evaluate: impl FnMut(&Case) -> Option<Failure<C, R>>,
) -> Result<(), ReplayError> {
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
        let actual = evaluate(case);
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

fn reduce<C: Eq, R: Eq>(
    mut case: Case,
    mut probe: impl FnMut(&Case) -> Result<Option<Failure<C, R>>, ReplayError>,
) -> Result<(Case, Failure<C, R>), ReplayError> {
    let failure = probe(&case)?.ok_or(ReplayError::NoFailure)?;
    let mut accept = |current: &mut Case, candidate: Case| -> Result<bool, ReplayError> {
        if probe(&candidate)?.as_ref() == Some(&failure) {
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
    if probe(&case)?.as_ref() != Some(&failure) {
        return Err(ReplayError::UnstableFailure);
    }
    Ok((case, failure))
}

//! Exhaustive reduction of short, named scenarios. A probe always starts over.
//! Only event names and invariant labels can enter the failure log.
use std::fmt::Debug;
use std::time::{Duration, Instant};

pub(crate) type Mismatch = (usize, &'static str);

pub(crate) fn check<E, S>(
    events: &[E],
    initial: S,
    next: fn(S, E) -> Option<S>,
    run: impl Fn(&[(E, S)]) -> Option<Mismatch>,
) where
    E: Copy + Debug,
    S: Copy,
{
    assert!((1..=12).contains(&events.len()));
    let start = Instant::now();
    let evaluate = |input: &[E]| {
        assert!(start.elapsed() < Duration::from_secs(120), "probe deadline");
        let mut state = initial;
        let mut plan = Vec::new();
        for &event in input {
            state = next(state, event)?;
            plan.push((event, state));
        }
        let result = run(&plan);
        assert!(start.elapsed() < Duration::from_secs(120), "probe deadline");
        Some(result)
    };
    let Some((index, reason)) = evaluate(events).expect("invalid scenario") else {
        return;
    };
    let prefix = &events[..=index];
    let minimal = shortest(prefix, |candidate| {
        evaluate(candidate) == Some(Some((candidate.len() - 1, reason)))
    });
    assert_eq!(
        evaluate(&minimal),
        Some(Some((minimal.len() - 1, reason))),
        "unstable counterexample"
    );
    panic!(
        "state mismatch: {reason}, step={}, minimal={minimal:?}",
        index + 1
    );
}

// Keep the failing event. Enumerating by cardinality also detects reductions
// that require removing two mutually dependent steps at once.
pub(super) fn shortest<E: Copy>(prefix: &[E], reproduces: impl Fn(&[E]) -> bool) -> Vec<E> {
    let (last, earlier) = prefix.split_last().expect("missing mismatch");
    for size in 0..=earlier.len() {
        for mask in 0usize..(1 << earlier.len()) {
            if mask.count_ones() as usize != size {
                continue;
            }
            let mut probe = Vec::with_capacity(size + 1);
            for (i, &event) in earlier.iter().enumerate() {
                if mask & (1 << i) != 0 {
                    probe.push(event);
                }
            }
            probe.push(*last);
            if reproduces(&probe) {
                return probe;
            }
        }
    }
    panic!("original mismatch did not replay")
}

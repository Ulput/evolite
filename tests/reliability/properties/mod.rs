//! Offline checks of the public planners and the chain's input guards.
//! No signing, wallet creation, persistence or network access.
#![cfg(test)]

mod amounts;
mod protection;
mod selection;

use super::generators::{Case, Replay, Step};

const SEEDS: [u64; 3] = [0, 0x20_0125, u64::MAX];

fn corpus() -> impl Iterator<Item = (Replay, Case)> {
    SEEDS.into_iter().flat_map(|seed| {
        (0..64).map(move |index| {
            let replay = Replay { seed, index };
            (replay, replay.generate())
        })
    })
}

#[test]
fn replay_pins_seed_slots_and_event_order() {
    let first = Replay { seed: 0, index: 0 };
    let case = first.generate();
    assert_eq!(case.amount, 152_655);
    assert_eq!(
        case.inputs
            .iter()
            .map(|i| (i.slot, i.value))
            .collect::<Vec<_>>(),
        [(0, 305_310), (1, 305_310)]
    );
    assert_eq!(
        case.steps,
        [
            Step::SuppressReply,
            Step::Reopen,
            Step::Unavailable,
            Step::TryReuse,
            Step::Stale,
            Step::NotFound,
            Step::Observed,
            Step::Reopen
        ]
    );
    for (id, original) in corpus() {
        let replay = id.to_string().parse::<Replay>().unwrap();
        assert_eq!(replay.generate(), original, "{id}");
    }
    assert_ne!(case, Replay { seed: 1, ..first }.generate());
    let mut reordered = case.clone();
    reordered.inputs.swap(0, 1);
    assert_ne!(case, reordered);
    reordered = case.clone();
    reordered.steps.swap(2, 3);
    assert_ne!(case, reordered);
}

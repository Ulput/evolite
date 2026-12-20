use super::{Replay, Step};
use crate::{coins, convert::Collateral};
use evolite_api::coin_plan::coin_plan;
use key_wallet::dashcore::OutPoint;

// Only the synthetic slot varies. No wallet or transaction data is loaded or logged.
fn point(slot: u32) -> OutPoint {
    OutPoint {
        vout: slot,
        ..OutPoint::null()
    }
}

#[test]
fn shared_and_proposal_holds_survive_explicit_choice_and_retry_probes() {
    for seed in super::SEEDS {
        let case = Replay { seed, index: 0 }.generate();
        for held in [0, 1] {
            let reserved = point(case.inputs[held].slot);
            let free = point(case.inputs[1 - held].slot);
            let shared = Collateral::default().with_reserve(Some([reserved].into()));
            let proposal = Collateral::default().with_proposal_reserve(Some([reserved].into()));
            for guard in [shared, proposal] {
                // Recheck the hold under four different explicit choices. No recovery is simulated.
                let mut probes = 0;
                for step in &case.steps {
                    let policy = match step {
                        Step::Unavailable => guard.clone(),
                        Step::TryReuse => guard.clone().allowing([reserved]),
                        Step::Stale => guard.clone().allowing([free]),
                        Step::NotFound => guard.clone().allowing([reserved, free]),
                        _ => continue,
                    };
                    let available: Vec<_> = case
                        .inputs
                        .iter()
                        .filter(|i| !policy.guards_outpoint(&point(i.slot), i.value))
                        .collect();
                    assert_eq!(
                        available.iter().map(|i| i.slot).collect::<Vec<_>>(),
                        [free.vout],
                        "protected input or missing free peer at {step:?}"
                    );
                    let values: Vec<_> = available.iter().map(|i| i.value as i64).collect();
                    assert!(coin_plan(&values, case.amount as i64, false, |_| 226).is_ok());
                    assert_eq!(coin_plan(&values, values[0], false, |_| 226), Err(226));
                    probes += 1;
                }
                assert_eq!(probes, 4);
            }
        }
    }
}

#[test]
fn unreadable_holds_close_both_paths_and_collateral_requires_consent() {
    let coin = point(0);
    for unavailable in [
        Collateral::default()
            .with_reserve(None)
            .with_proposal_reserve(Some(Default::default())),
        Collateral::default()
            .with_proposal_reserve(None)
            .with_reserve(Some(Default::default())),
    ] {
        assert!(unavailable.allowing([coin]).guards_outpoint(&coin, 1_000));
    }
    let known = Collateral::new([coin].into());
    assert!(known.guards_outpoint(&coin, 1_000));
    assert!(!known.guards_outpoint(&point(1), 1_000));
    for value in [100_000_000_000, 400_000_000_000] {
        let policy = Collateral::default();
        assert!(policy.guards_outpoint(&coin, value));
        assert!(!policy.guards_outpoint(&coin, value - 1));
        assert!(!policy.allowing([coin]).guards_outpoint(&coin, value));
    }
}

#[test]
fn duplicate_cannot_replace_the_other_chosen_input() {
    let pair = Replay { seed: 0, index: 0 }.generate();
    let distinct = pair
        .inputs
        .iter()
        .map(|i| point(i.slot))
        .collect::<Vec<_>>();
    let chosen: Vec<_> = distinct.iter().map(coins::outpoint_text).collect();
    assert!(coins::inputs_kept(&distinct, &chosen, true));
    let repeated = Replay { seed: 0, index: 11 }.generate();
    let duplicate = repeated
        .inputs
        .iter()
        .map(|i| point(i.slot))
        .collect::<Vec<_>>();
    assert_eq!(duplicate.len(), 2);
    assert_eq!(duplicate[0].vout, duplicate[1].vout);
    assert!(!coins::inputs_kept(&duplicate, &chosen, true));
}

#[test]
fn repeated_use_of_one_chosen_input_is_refused() {
    let repeated = Replay { seed: 0, index: 11 }.generate();
    let duplicate = repeated
        .inputs
        .iter()
        .map(|i| point(i.slot))
        .collect::<Vec<_>>();
    let chosen = [coins::outpoint_text(&duplicate[0])];
    assert!(coins::inputs_kept(&duplicate[..1], &chosen, true));
    assert!(
        !coins::inputs_kept(&duplicate, &chosen, true),
        "same input accepted twice"
    );
}

//! Offline governance recovery. The private vote-service driver lives under
//! its existing test module so the production API stays unchanged.
mod evidence;

use super::process::{self, Harness, Stop};
use crate::governance::GovernanceService;
use dashcore::Network;
use evidence::inspect;
use std::io;

const CHILD: &str = "reliability::voting::scenario_child";

#[test]
#[ignore = "only the process supervisor can supply a scenario"]
fn scenario_child() {
    process::child(|ctx| {
        let root = ctx.root();
        if !matches!(ctx.phase(), "partial" | "interrupt") {
            assert!(root.join("governance-testnet.sqlite").is_file());
        }
        let mut service = GovernanceService::open(root, Network::Testnet, "fixture").unwrap();
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(service.exercise_vote_phase(root, ctx.phase(), || ctx.barrier()));
    });
}

#[test]
fn partial_echo_survives_restarts_and_only_the_missing_vote_is_queried() -> io::Result<()> {
    let mut harness = Harness::new()?;
    let root = harness.root().to_owned();
    for phase in ["partial", "offline", "changed_tip", "bad_echo"] {
        harness.run(CHILD, phase, Stop::Finish)?;
        inspect(&root, [1, 1], [1, 0])?;
    }
    harness.run(CHILD, "recover_one", Stop::Crash)?;
    inspect(&root, [1, 1], [1, 1])?;
    for _ in 0..2 {
        harness.run(CHILD, "settled_one", Stop::Finish)?;
        inspect(&root, [1, 1], [1, 1])?;
    }
    harness.close()?;
    assert!(!root.try_exists()?);
    Ok(())
}

#[test]
fn interruption_after_both_bodies_keeps_both_pending_until_exact_echoes() -> io::Result<()> {
    let mut harness = Harness::new()?;
    let root = harness.root().to_owned();
    harness.run(CHILD, "interrupt", Stop::Crash)?;
    inspect(&root, [0, 0], [0, 0])?;
    for _ in 0..2 {
        harness.run(CHILD, "unknown", Stop::Finish)?;
        inspect(&root, [0, 0], [0, 0])?;
    }
    for phase in ["recover_both", "settled_both", "settled_both"] {
        harness.run(CHILD, phase, Stop::Finish)?;
        inspect(&root, [0, 0], [1, 1])?;
    }
    harness.close()?;
    assert!(!root.try_exists()?);
    Ok(())
}

#[test]
fn inactive_second_member_blocks_the_entire_signed_batch() {
    GovernanceService::exercise_membership_change();
}

#[tokio::test]
async fn replacement_preserves_the_previous_choice_until_its_own_echo() {
    GovernanceService::exercise_vote_change().await;
}

#[test]
fn deadline_is_exclusive_for_both_clocks_and_the_durable_batch() {
    GovernanceService::exercise_vote_deadline();
}

#[test]
fn cooldown_on_the_second_item_rolls_back_the_first() {
    GovernanceService::exercise_batch_refusal();
}

#[tokio::test]
async fn elapsed_cooldown_does_not_authorize_an_unresolved_vote_again() {
    GovernanceService::exercise_unresolved_selection().await;
}

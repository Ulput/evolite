//! TECH-bug-prevention (г), TEAM.md §8d-3 (a hard case: the sync ends after the form opened),
//! the class of BUG-266 for the paid forms. A payment the core refused with «wait for the sync to
//! finish» (`CoreError::NotSynced`) while the wallet was syncing is not sent again by itself — it
//! is a payment — but once the sync ends the refusal is not left on screen as if it still held:
//! its words go, and the form is as before the press (pressing again sends).

use super::*;
use evolite_api::{CoreError, SyncStage};

/// The snapshot's sync at `stage`, set again every frame through [`draw_edited`]: a demo
/// snapshot coming meanwhile would take it back (TECH-kittest-snapshot-guard).
fn at_stage(stage: SyncStage) -> impl Fn(&mut App) {
    move |app| {
        if let Some(s) = app.snapshot.as_mut() {
            s.sync.stage = stage;
        }
    }
}

/// The form of `preset`, refused «not synced» while the wallet syncs (the words shown), then the
/// sync ends: the words go and the refusal is not held.
fn refused_then_synced(
    preset: &str,
    refuse: impl FnOnce(&mut App),
    words: &str,
    held: impl Fn(&App) -> bool,
) {
    let (_turn, mut kit) = demo_app(preset, "en");
    kit.run_steps(3);
    draw_edited(&mut kit, 2, at_stage(SyncStage::Filters));
    refuse(kit.state_mut());
    draw_edited(&mut kit, 3, at_stage(SyncStage::Filters));
    assert!(has_words(&kit, words), "{preset}: «{words}» while it syncs");
    // The sync ends; nothing typed or pressed.
    draw_edited(&mut kit, 3, at_stage(SyncStage::Done));
    assert!(
        !has_words(&kit, words),
        "{preset}: «{words}» left on screen after the sync ended"
    );
    assert!(!held(kit.state()), "{preset}: the refusal still held");
}

#[test]
fn send_forgets_not_synced_once_synced() {
    refused_then_synced(
        "send",
        |app| app.send.result = Some(Err(CoreError::NotSynced)),
        "Wait for the sync to finish: the wallet does not know all its coins yet.",
        |app| matches!(app.send.result, Some(Err(CoreError::NotSynced))),
    );
}

#[test]
fn top_up_forgets_not_synced_once_synced() {
    refused_then_synced(
        "top-up",
        |app| app.identity.top_up_result = Some((1_000_000, Err(CoreError::NotSynced))),
        "Wait for the sync to finish: all the wallet's coins and the masternode lists are needed.",
        |app| {
            matches!(
                app.identity.top_up_result,
                Some((_, Err(CoreError::NotSynced)))
            )
        },
    );
}

#[test]
fn create_identity_forgets_not_synced_once_synced() {
    refused_then_synced(
        "create-identity",
        |app| app.create_identity.result = Some(Err(CoreError::NotSynced)),
        "Wait for the sync to finish: all the wallet's coins and the masternode lists are needed.",
        |app| matches!(app.create_identity.result, Some(Err(CoreError::NotSynced))),
    );
}

#[test]
fn add_name_forgets_not_synced_once_synced() {
    refused_then_synced(
        "add-name",
        |app| {
            if let Some(form) = app.identity.adding_name.as_mut() {
                form.result = Some(Err(CoreError::NotSynced));
            }
        },
        "Wait for the sync to finish: the masternode lists are needed.",
        |app| {
            app.identity
                .adding_name
                .as_ref()
                .is_some_and(|f| matches!(f.result, Some(Err(CoreError::NotSynced))))
        },
    );
}

/// BUG-351 r1 Should: a window that shows its answer from its flow (here the Platform address's
/// top-up on the Overview) — the flow lets go of it.
#[test]
fn fund_address_forgets_not_synced_once_synced() {
    refused_then_synced(
        "overview",
        |app| {
            app.fund_address
                .flow
                .set_stage(crate::components::spend_flow::Stage::Answered {
                    signed: 1_000_000,
                    result: Err(CoreError::NotSynced),
                })
        },
        "The Platform address was not topped up: wait for the sync to finish.",
        |app| app.fund_address.result().is_some(),
    );
}

/// BUG-351 r1 Should: a contact request (DashPay), whose window keeps the answer out of its flow.
#[test]
fn a_contact_request_forgets_not_synced_once_synced() {
    refused_then_synced(
        "add-contact",
        |app| app.contacts.result = Some(Err(CoreError::NotSynced)),
        "Wait for the sync: the masternode lists and the identity are needed.",
        |app| matches!(app.contacts.result, Some(Err(CoreError::NotSynced))),
    );
}

#[test]
fn shield_forgets_not_synced_once_synced() {
    refused_then_synced(
        "shield",
        |app| {
            app.pool.progress = None;
            app.pool.result = Some((
                crate::screens::shielded::PoolMove::Shield,
                Err(CoreError::NotSynced),
            ));
        },
        "Not shielded: wait for the sync to finish.",
        |app| matches!(app.pool.result, Some((_, Err(CoreError::NotSynced)))),
    );
}

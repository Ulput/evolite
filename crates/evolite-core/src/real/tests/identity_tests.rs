use super::*;

#[test]
fn identity_failures_read_as_the_interface_expects() {
    // Registration goes through core_failure, top-up through identity_failure.
    for classify in [core_failure, identity_failure] {
        assert_eq!(
            classify(chain::ASSET_LOCK_PROOF_MISMATCH.into()),
            CoreError::NotAvailable("Asset lock on Core: could not check".into())
        );
        let network = "Platform rejected the asset lock proof";
        assert_eq!(classify(network.into()), CoreError::Failed(network.into()));
    }
    assert!(sent::refused_before(chain::ASSET_LOCK_PROOF_MISMATCH));
    assert_eq!(
        identity_failure("Insufficient funds: need 100000".into()),
        CoreError::NotEnough
    );
    assert_eq!(
        identity_failure(tr!("The wallet has no identity").into()),
        CoreError::NotAvailable(tr!("Make an identity first").into())
    );
    assert_eq!(
        identity_failure("timeout".into()),
        CoreError::Failed("timeout".into())
    );
    // A lock taken on an earlier attempt is done, said as is (not "failed").
    assert_eq!(
        identity_failure(chain::top_up_settled_text().into()),
        CoreError::NotAvailable(chain::top_up_settled_text().into())
    );
}

/// A complete pass is done; one with slots or names missing shows what it found
/// and searches on; a failed one is told only while nothing was found.
#[test]
fn an_identity_search_is_done_only_when_complete() {
    let pass = |complete: bool| {
        Ok(chain::Discovery {
            found: 1,
            complete,
            slots_complete: complete,
            missing: (!complete).then(|| "slots".to_string()),
        })
    };
    let step = |status, found, again| DiscoveryStep {
        status,
        found,
        again,
    };
    // Complete.
    assert_eq!(
        discovery_step(pass(true), false),
        step(IdentitySearch::Done, true, false)
    );
    // Unanswered slots, or names not read: found, still searching, looking again.
    assert_eq!(
        discovery_step(pass(false), false),
        step(IdentitySearch::Searching, true, true)
    );
    assert_eq!(
        discovery_step(pass(false), true),
        step(IdentitySearch::Searching, true, true)
    );
    // Failed with nothing found yet: why; after a pass that found some: no error beside them.
    assert_eq!(
        discovery_step(Err("timeout".into()), false),
        step(IdentitySearch::Failed("timeout".into()), false, true)
    );
    assert_eq!(
        discovery_step(Err("timeout".into()), true),
        step(IdentitySearch::Searching, true, true)
    );
}

/// A lookup that is no longer current stops: locking bumps the number.
#[tokio::test]
async fn locking_ends_the_identity_lookup() {
    let mut core = core_with_vault("lookup", "pw");
    let before = core.discovery_run.load(Ordering::Relaxed);
    core.lock().await.unwrap();
    assert_ne!(core.discovery_run.load(Ordering::Relaxed), before);
    // Not unlocked: nothing to look for, the state stays as it was.
    core.discover_identities();
    assert_eq!(
        *core.identity_search.lock().unwrap(),
        IdentitySearch::Searching
    );
}

/// What was read of the wallet's store — its history, its own scripts, the
/// locks it consumed — goes with the lock; a switch locks first.
#[tokio::test]
async fn locking_forgets_what_was_read_of_the_store() {
    let mut core = core_with_vault("store-read", "pw");
    core.stored_own.insert(
        vec![1, 2, 3],
        key_wallet::managed_account::transaction_record::OutputRole::Change,
    );
    core.consumed_locks.insert("lock".into());
    core.history_read = Some((1, tokio::time::Instant::now()));
    core.lock().await.unwrap();
    assert!(core.stored_own.is_empty());
    assert!(core.consumed_locks.is_empty());
    assert!(core.stored_history.is_empty());
    assert!(core.history_read.is_none());
}

/// «Close for good» without its second confirmation sends
/// nothing — refused before anything else; with it, it goes on (here: no keys to sign). Mutant:
/// the step's check gone → red.
#[tokio::test]
async fn closing_a_name_for_good_takes_its_second_confirmation() {
    let core = opened("give-up-twice", "pw");
    let give_up = |confirmed| {
        core.give_up_name(
            "alice".into(),
            "F5teLR3Vq4JjzQA7jgdGjZQvJbKpMubbu5dsC4MJd1Eh".into(),
            true,
            confirmed,
        )
    };
    assert_eq!(
        give_up(false).await,
        Err(super::super::ops::name_give_up::close_not_confirmed())
    );
    assert_ne!(
        give_up(true).await,
        Err(super::super::ops::name_give_up::close_not_confirmed())
    );
    // Freeing a name has no such step.
    assert_ne!(
        core.give_up_name("alice".into(), "x".into(), false, false)
            .await,
        Err(super::super::ops::name_give_up::close_not_confirmed())
    );
}

/// a name's preorder is charged only when the credits can also carry the domain. The
/// balance is in credits (1000 a duff), what a name needs in duffs.
#[test]
fn a_name_is_judged_by_the_credits_and_said_as_the_interface_expects() {
    const NEED: Duffs = 165_000;
    let credits = |duffs: u64| Some(duffs * 1000);
    assert_eq!(chain::name_credits_gate(credits(180_406), NEED), Ok(()));
    assert_eq!(chain::name_credits_gate(credits(165_000), NEED), Ok(()));
    let short = chain::name_credits_gate(Some(164_999_999), NEED).unwrap_err();
    assert_eq!(identity_failure(short.clone()), CoreError::NotEnough);
    assert_eq!(core_failure(short), CoreError::NotEnough);
    // The attempts of that were charged and refused.
    assert!(chain::name_credits_gate(credits(95_285), NEED).is_err());
    assert!(chain::name_credits_gate(credits(102_105), NEED).is_err());
    // Not read: the same as not enough, nothing is sent, and it says so as it is.
    let unknown = chain::name_credits_gate(None, NEED).unwrap_err();
    assert_eq!(unknown, chain::name_credits_unknown_text());
    let reads = CoreError::NotAvailable(chain::name_credits_unknown_text().into());
    assert_eq!(identity_failure(unknown.clone()), reads);
    assert_eq!(core_failure(unknown), reads);
}

/// The must: nothing is broadcast when the credits cannot finish the name.
#[tokio::test]
async fn a_name_the_credits_cannot_finish_is_not_broadcast() {
    use std::sync::atomic::{AtomicBool, Ordering};
    let sent = AtomicBool::new(false);
    let write = || async {
        sent.store(true, Ordering::Relaxed);
        Ok::<(), String>(())
    };
    let refused = chain::gated_write(Some(102_105_000), 165_000, write());
    assert!(refused.await.is_err());
    assert!(!sent.load(Ordering::Relaxed), "a refused name is not sent");
    let unknown = chain::gated_write(None, 165_000, write());
    assert!(unknown.await.is_err());
    assert!(
        !sent.load(Ordering::Relaxed),
        "unknown credits are not sent"
    );
    let ok = chain::gated_write(Some(165_000_000), 165_000, write());
    assert!(ok.await.is_ok());
    assert!(sent.load(Ordering::Relaxed), "enough credits are sent");
}

/// One way to a DPNS write, the gated one: a new call of the SDK next to it would pay
/// a preorder without the check.
#[test]
fn every_name_goes_through_the_credits_check() {
    // Each file of the chain module on its own, read while the test runs: a new file is
    // covered without being listed, and a test mark in one file cuts only that file.
    let dir = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../evolite-chain/src/spv/chain"
    );
    let (mut sdk_calls, mut gated_calls) = (0, 0);
    for entry in std::fs::read_dir(dir).expect("the chain module's folder") {
        let path = entry.expect("a file of the chain module").path();
        let is_code = path.extension().and_then(|e| e.to_str()) == Some("rs")
            && path.file_name().and_then(|n| n.to_str()) != Some("tests.rs");
        if !is_code {
            continue;
        }
        let source = std::fs::read_to_string(&path).expect("the file reads");
        let code = source.split("\n#[cfg(test)]").next().unwrap_or(&source);
        sdk_calls += code.matches("register_name_with_external_signer(").count();
        gated_calls += code.matches("gated_write(").count();
    }
    assert_eq!(
        sdk_calls, 1,
        "one call of the SDK's name registration, inside `write_name`"
    );
    assert_eq!(gated_calls, 1, "its one call");
}

/// Platform's refusals for a key or its signature read as keys changed elsewhere,
/// by each failure mapper; the identities are read again after such an answer, not after others.
#[test]
fn a_refusal_for_a_key_says_the_keys_changed() {
    for refused in [
        "consensus error: Identity key 3 is disabled",
        "StateTransition(InvalidStateTransitionSignatureError(..))",
        "Invalid State Transition signature",
        "Public key 7 doesn't exist",
        "Identity 6yGS… has invalid revision. The current revision is 9",
        "Invalid public key security level HIGH. The state transition requires one of CRITICAL",
    ] {
        assert_eq!(
            dashpay_failure(refused.into()),
            CoreError::KeysChanged,
            "{refused}"
        );
        assert_eq!(
            identity_failure(refused.into()),
            CoreError::KeysChanged,
            "{refused}"
        );
    }
    for other in [
        "timeout",
        "Insufficient identity balance",
        "the name is taken",
        "document doesn't exist",
    ] {
        assert_ne!(
            dashpay_failure(other.into()),
            CoreError::KeysChanged,
            "{other}"
        );
    }
    let done = |result| Event::Done {
        what: DoneWhat::SendToken,
        result,
        ask: None,
    };
    assert!(refused_for_keys(&done(Err(CoreError::KeysChanged))));
    assert!(!refused_for_keys(&done(Err(CoreError::NotEnough))));
    assert!(!refused_for_keys(&done(Ok(()))));
}

/// A link write takes the identity lock first. While another write
/// holds it, the next is refused before anything is read or sent (the network's identityVerify
/// indices are not unique: two at once would both create, and pay twice). A write that cannot
/// start lets the lock go.
#[tokio::test]
async fn a_link_write_waits_for_the_one_running() {
    let core = core_with_vault("name-link-busy", "pw");

    let running = core.identity_busy.take().expect("free");
    let busy = core
        .set_name_link("sam".into(), Some("https://example.com/me".into()))
        .await;
    assert!(
        matches!(&busy, Err(CoreError::NotAvailable(why)) if why.contains("The identity is busy")),
        "{busy:?}"
    );
    assert!(core.identity_busy.is_busy(), "the running one keeps it");

    drop(running);
    let locked = core.set_name_link("sam".into(), None).await;
    assert!(
        matches!(&locked, Err(CoreError::NotAvailable(why)) if why.contains("locked")),
        "{locked:?}"
    );
    assert!(!core.identity_busy.is_busy(), "let go when it cannot start");
}

/// FEAT-0069 R-5: a question whose 0.5 DASH are not marked as understood sends nothing, and one
/// outside the contract's limits neither — refused before anything else; within them and
/// understood it goes on (here: no keys to sign). Mutant: the fund's check gone → red.
#[tokio::test]
async fn a_question_takes_its_fund_understood_and_its_limits() {
    let core = opened("question-fund", "pw");
    let question = |pass| evolite_api::proposals::Question {
        title: "Raise the evonode count?".into(),
        description: "More load for the beta.".into(),
        url: None,
        pass_percent: pass,
        min_turnout_percent: 20,
        ends_in_days: 14,
    };
    let refused = |r: &Result<(), CoreError>, text: &str| matches!(r, Err(CoreError::NotAvailable(why)) if why == text);
    let fund = "Confirm that the 0.5 DASH are not returned";
    let limits = "The question does not fit the network's limits";
    assert!(refused(
        &core.create_proposal(question(60), false, None).await,
        fund
    ));
    assert!(refused(
        &core.create_proposal(question(90), true, None).await,
        limits
    ));
    let goes = core.create_proposal(question(60), true, None).await;
    assert!(!refused(&goes, fund) && !refused(&goes, limits), "{goes:?}");
}

#[tokio::test]
async fn question_reservation_survives_wallet_lock_and_reopen() {
    let mut core = opened("question-lock", "pw");
    let path = core.journal.stores().0.path().to_path_buf();
    assert!(
        core.journal
            .reserve_proposal("owner", [7; 32], "Same", 1, "sealed".into())
    );
    assert!(core.journal.begin_proposal("owner", [7; 32], false));
    core.lock().await.unwrap();
    let reopened = journal::Journal::new(path);
    assert_eq!(
        reopened.pending_proposals(),
        vec![("owner".into(), [7; 32])]
    );
    assert!(!reopened.reserve_proposal("owner", [8; 32], "Same", 100000, "sealed".into()));
    assert!(reopened.finish_proposal("owner", [7; 32], true, 17));
    assert_eq!(reopened.finished_entries().len(), 1);
}

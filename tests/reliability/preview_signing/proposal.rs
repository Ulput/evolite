//! The parent observes the signer and the persisted result independently of
//! the command's return value. Each case starts with a new funded store.
use super::{Counts, Run, Stop, evidence};
use crate::governance::proposal_fee;
use std::io;

const CHILD: &str = "reliability::proposal::client::preview_signing::review_child";

fn exercise(field: &str) -> io::Result<()> {
    let mut run = Run::new(vec![], vec![])?;
    let root = run.harness.root().to_owned();
    let result = run.harness.run(CHILD, field, Stop::Finish);
    if field == "unchanged" {
        result?;
        let saved = run.audit(0, 0, false, false);
        assert!(saved.facts["payment"] == "NotSent");
        assert!(saved.facts["attempts"] == 0);
    } else {
        // Check these even when an unexpected success failed the child.
        assert_eq!(
            run.fee.counts()?,
            Counts::default(),
            "{field}: signer or deposit activity"
        );
        assert_eq!(
            run.gov.counts()?,
            Counts::default(),
            "{field}: governance activity"
        );
        evidence::empty_journals(&root);
        evidence::unsigned(&root);
        let (inputs, change) = proposal_fee::saved_reserve(&root).expect("readable reserve");
        assert!(
            inputs.is_empty() && change.is_empty(),
            "{field}: leaked reserve"
        );
        result?;
    }
    run.close()?;
    assert!(!root.try_exists()?);
    Ok(())
}

#[test]
fn unchanged_review_signs_once_and_rejects_replay() -> io::Result<()> {
    exercise("unchanged")
}

#[test]
fn changed_recipient_cannot_reuse_review() -> io::Result<()> {
    exercise("recipient")
}

#[test]
fn changed_amount_cannot_reuse_review() -> io::Result<()> {
    exercise("amount")
}

#[test]
fn changed_fee_with_original_nonce_cannot_authorize() -> io::Result<()> {
    exercise("fee")
}

#[test]
fn reserved_change_cannot_be_substituted() -> io::Result<()> {
    exercise("change")
}

#[test]
fn another_spendable_input_cannot_replace_the_selection() -> io::Result<()> {
    exercise("source")
}

#[test]
fn same_height_fork_cannot_reuse_review() -> io::Result<()> {
    exercise("anchor")
}

#[test]
fn replacement_review_rejects_late_confirmation() -> io::Result<()> {
    exercise("late")
}

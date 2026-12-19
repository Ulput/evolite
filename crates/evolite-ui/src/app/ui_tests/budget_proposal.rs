//! Exercise the proposal wizard with deterministic demo snapshots and no transport.
use super::*;
use crate::screens::Screen;

fn open_proposal(preset: &str, lang: &str) -> (std::sync::MutexGuard<'static, ()>, Kit) {
    open_with_theme(preset, lang, "dark")
}

fn open_with_theme(
    preset: &str,
    lang: &str,
    theme: &str,
) -> (std::sync::MutexGuard<'static, ()>, Kit) {
    let (turn, mut kit) =
        demo_app_with_args(preset, lang, &["--network", "testnet", "--theme", theme]);
    wait_for(&mut kit, "the demo budget", |kit| {
        kit.state()
            .snapshot
            .as_ref()
            .is_some_and(|s| s.wallet.is_some() && s.core_budget.proposal_creation.enabled)
    });
    kit.run_steps(4);
    assert_eq!(kit.state().screen, Screen::Budget);
    (turn, kit)
}

fn proposal_button_enabled(kit: &Kit, key: &str) -> Option<bool> {
    let label = crate::i18n::spoken(key);
    kit.query_all_by_role_and_label(Role::Button, label.as_str())
        .next()
        .map(|node| !node.accesskit_node().is_disabled())
}

fn click(kit: &mut Kit, key: &str) {
    let label = crate::i18n::spoken(key);
    kit.get_by_role_and_label(Role::Button, label.as_str())
        .click();
    kit.run_steps(4);
}

#[test]
fn read_only_rpc_demo_has_no_submission_or_connection_path() {
    let (_turn, mut kit) = open_proposal("budget-proposal-rpc-readonly", "en");
    kit.set_size(egui::vec2(1280.0, 1200.0));
    kit.run_steps(4);
    assert!(
        kit.query_by_label("This node is read-only and cannot submit the proposal.")
            .is_some()
    );
    assert_eq!(
        proposal_button_enabled(&kit, "Test connection"),
        Some(false)
    );
    assert_eq!(proposal_button_enabled(&kit, "Save"), Some(false));
    assert_eq!(proposal_button_enabled(&kit, "Sign and send"), None);
    assert_eq!(kit.query_all_by_role(Role::PasswordInput).count(), 0);
    click(&mut kit, "Cancel");
    assert_eq!(proposal_button_enabled(&kit, "Save"), None);
    assert!(
        kit.state().snapshot.as_ref().is_some_and(|s| s
            .core_budget
            .proposal_creation
            .my_proposals
            .is_empty())
    );
}

#[test]
fn invalid_or_underfunded_drafts_cannot_reach_the_password() {
    for preset in ["budget-proposal-invalid", "budget-proposal-no-funds"] {
        let (_turn, kit) = open_proposal(preset, "en");
        assert_eq!(proposal_button_enabled(&kit, "Continue"), Some(false));
        assert_eq!(kit.query_all_by_role(Role::PasswordInput).count(), 0);
        assert!(
            kit.state()
                .snapshot
                .as_ref()
                .is_some_and(|s| { s.core_budget.proposal_creation.my_proposals.is_empty() })
        );
    }
}

#[test]
fn proposal_actions_survive_compact_and_mirrored_layouts() {
    for (lang, width, height) in [
        ("ru", 800.0, 440.0),
        ("ar", 1024.0, 768.0),
        ("en", 1280.0, 800.0),
    ] {
        let (_turn, mut kit) = open_proposal("budget-proposal-form", lang);
        kit.set_size(egui::vec2(width, height));
        kit.run_steps(4);
        assert_eq!(proposal_button_enabled(&kit, "Cancel"), Some(true));
        assert_eq!(proposal_button_enabled(&kit, "Continue"), Some(true));
        click(&mut kit, "Cancel");
        assert_eq!(proposal_button_enabled(&kit, "Continue"), None);
    }
}

#[test]
fn proposal_form_and_review_keep_their_actions_in_view_in_every_language() {
    use super::budget::{budget_display, check_budget_footer};
    use crate::i18n::{Lang, spoken};

    for (index, lang) in Lang::ALL.into_iter().enumerate() {
        let (size, theme, expected) = budget_display(index);
        let (_turn, mut kit) = open_with_theme("budget-proposal-form", lang.code(), theme);
        let case = format!("{} {theme} {size:?}", lang.code());
        kit.set_size(size);
        kit.run_steps(4);
        assert!(kit.state().settings.theme == expected, "{case}");
        assert_eq!(crate::i18n::current().code(), lang.code(), "{case}");
        let cancel = spoken("Cancel");
        let proceed = spoken("Continue");
        check_budget_footer(&kit, size, &cancel, &proceed);
        assert_eq!(
            proposal_button_enabled(&kit, "Continue"),
            Some(true),
            "{case}: form"
        );
        click(&mut kit, "Continue");
        wait_for(&mut kit, &format!("{case}: the proposal review"), |kit| {
            proposal_button_enabled(kit, "Sign and send").is_some()
        });
        kit.run_steps(3);
        check_budget_footer(&kit, size, &spoken("Back"), &spoken("Sign and send"));
        if size.y == 440.0 {
            assert!(
                has_text(&kit, &spoken("More below")),
                "{case}: missing scroll hint"
            );
            assert_eq!(
                proposal_button_enabled(&kit, "Sign and send"),
                Some(false),
                "{case}: unread review"
            );
        }
        assert!(
            kit.query_by_role(Role::PasswordInput).is_none(),
            "{case}: review"
        );
        click(&mut kit, "Back");
        check_budget_footer(&kit, size, &cancel, &proceed);
        assert_eq!(
            proposal_button_enabled(&kit, "Continue"),
            Some(true),
            "{case}: after Back"
        );
        click(&mut kit, "Cancel");
        assert_eq!(
            proposal_button_enabled(&kit, "Continue"),
            None,
            "{case}: after Cancel"
        );
        assert!(
            kit.state().snapshot.as_ref().is_some_and(|s| s
                .core_budget
                .proposal_creation
                .my_proposals
                .is_empty()),
            "{case}: no deposit after Cancel"
        );
    }
}

#[test]
fn backing_out_of_signing_never_creates_a_deposit() {
    let (_turn, mut kit) = open_proposal("budget-proposal-review", "en");
    kit.set_size(egui::vec2(1280.0, 1200.0));
    kit.run_steps(4);
    assert_eq!(proposal_button_enabled(&kit, "Sign and send"), Some(true));
    click(&mut kit, "Sign and send");
    assert_eq!(kit.query_all_by_role(Role::PasswordInput).count(), 1);
    assert_eq!(proposal_button_enabled(&kit, "Sign and send"), Some(false));
    click(&mut kit, "Back");
    assert_eq!(kit.query_all_by_role(Role::PasswordInput).count(), 0);
    assert!(
        kit.state()
            .snapshot
            .as_ref()
            .is_some_and(|s| { s.core_budget.proposal_creation.my_proposals.is_empty() })
    );
}

#[test]
fn unknown_submission_stays_in_recovery_without_signing() {
    let (_turn, kit) = open_proposal("budget-proposal-unconfirmed", "en");
    assert_eq!(proposal_button_enabled(&kit, "Check status"), Some(true));
    assert_eq!(proposal_button_enabled(&kit, "Sign and send"), None);
    assert_eq!(kit.query_all_by_role(Role::PasswordInput).count(), 0);
    assert!(
        kit.state()
            .snapshot
            .as_ref()
            .is_some_and(|s| { s.core_budget.proposal_creation.my_proposals.len() == 1 })
    );
}

#[test]
fn historic_failure_with_a_verified_payment_is_read_only() {
    let (_turn, mut kit) = open_proposal("budget-proposal-conflict", "en");
    kit.set_size(egui::vec2(1280.0, 1300.0));
    kit.run_steps(4);
    for pass in 0..2 {
        assert_eq!(proposal_button_enabled(&kit, "Check status"), Some(true));
        assert_eq!(
            proposal_button_enabled(&kit, "Create new proposal"),
            Some(true)
        );
        for label in [
            "Deposit: conflicting facts",
            "Previous failure",
            "Current payment status",
            "The 1 DASH proposal deposit is confirmed and cannot be refunded.",
        ] {
            assert!(kit.query_by_label(label).is_some());
        }
        for forbidden in ["Sign and send", "Retry sending", "Try again"] {
            assert_eq!(proposal_button_enabled(&kit, forbidden), None);
        }
        assert_eq!(kit.query_all_by_role(Role::PasswordInput).count(), 0);
        let snap = kit.state().snapshot.as_ref().expect("demo snapshot");
        let items = &snap.core_budget.proposal_creation.my_proposals;
        assert_eq!(items.len(), 1);
        let item = &items[0];
        let previous = item.historical_failure.expect("original failure");
        let conflict = item
            .reconciliation_conflict
            .expect("payment observed after failure");
        assert!(
            matches!(item.state, evolite_api::BudgetProposalState::FeeFailed { reason } if reason == previous.reason)
        );
        assert!(!item.can_retry && !item.in_budget_list);
        assert!(previous == conflict.historical);
        assert!(conflict.current_payment_fact == item.payment_fact);
        assert!(matches!(
            item.payment_fact,
            evolite_api::BudgetProposalPaymentFact::Paid
                | evolite_api::BudgetProposalPaymentFact::Confirming { .. }
                | evolite_api::BudgetProposalPaymentFact::InMempool
        ));
        if pass == 0 {
            click(&mut kit, "Check status");
        }
    }
    click(&mut kit, "Create new proposal");
    assert_eq!(kit.query_all_by_role(Role::PasswordInput).count(), 0);
    assert!(
        kit.query_by_label("New proposal with a new 1 DASH deposit")
            .is_some()
    );
    click(&mut kit, "Cancel");
    assert_eq!(proposal_button_enabled(&kit, "Check status"), Some(true));
    assert_eq!(
        kit.state()
            .snapshot
            .as_ref()
            .expect("demo snapshot")
            .core_budget
            .proposal_creation
            .my_proposals
            .len(),
        1
    );
}

#[test]
fn discard_requires_confirmation_and_never_opens_the_password() {
    let (_turn, mut kit) = open_proposal("budget-proposal-form", "en");
    kit.set_size(egui::vec2(1280.0, 1400.0));
    kit.run_steps(4);
    click(&mut kit, "Discard");
    assert_eq!(kit.query_all_by_role(Role::PasswordInput).count(), 0);
    click(&mut kit, "Cancel");
    assert!(
        kit.state().snapshot.as_ref().is_some_and(|s| s
            .core_budget
            .proposal_creation
            .draft
            .is_some())
    );
    click(&mut kit, "Discard");
    click(&mut kit, "Discard");
    wait_for(&mut kit, "unsigned draft removal", |kit| {
        kit.state()
            .snapshot
            .as_ref()
            .is_some_and(|s| s.core_budget.proposal_creation.draft.is_none())
    });
    assert_eq!(proposal_button_enabled(&kit, "Continue"), Some(false));
    assert_eq!(kit.query_all_by_role(Role::PasswordInput).count(), 0);
}

#[test]
fn invalid_form_fields_still_explain_the_manual_selection_shortfall() {
    let (_turn, mut kit) = open_proposal("budget-proposal-invalid", "en");
    kit.set_size(egui::vec2(1280.0, 1400.0));
    kit.run_steps(4);
    assert_eq!(proposal_button_enabled(&kit, "Continue"), Some(false));
    click(&mut kit, "Select coins manually");
    let selected = format!("{} DASH", crate::format::dash_field_text(42_000_000));
    kit.get_by_role_and_label(Role::CheckBox, &selected).click();
    kit.run_steps(2);
    wait_for(&mut kit, "the shortfall explanation", |kit| {
        has_words(kit, "Insufficient selected funds")
            && kit.state().snapshot.as_ref().is_some_and(|snapshot| {
                snapshot
                    .core_budget
                    .proposal_creation
                    .draft
                    .as_ref()
                    .and_then(|draft| draft.preview_state.as_ref())
                    .is_some_and(|plan| plan.selection_error.is_some())
            })
    });
    assert!(has_words(&kit, "1 DASH deposit + network fee"));
    assert!(has_words(
        &kit,
        &format!("Selected: {selected}. Select more inputs.")
    ));
    assert!(has_words(
        &kit,
        "Your selection is saved in the draft. No automatic substitution."
    ));
    assert_eq!(proposal_button_enabled(&kit, "Apply"), Some(false));
    assert_eq!(kit.query_all_by_role(Role::PasswordInput).count(), 0);

    let snapshot = kit.state().snapshot.as_ref().expect("demo snapshot");
    let creation = &snapshot.core_budget.proposal_creation;
    let draft = creation.draft.as_ref().expect("draft");
    assert_eq!(
        draft.fields.coin_selection,
        evolite_api::ProposalCoinSelection::Manual {
            outpoints: vec![creation.eligible_coins[0].outpoint.clone()],
        }
    );
    let plan = draft.preview_state.as_ref().expect("preview");
    assert_eq!(
        plan.field_errors,
        vec![evolite_api::BudgetProposalFieldError::Name]
    );
    assert_eq!(
        plan.selection_error,
        Some(
            evolite_api::BudgetProposalSelectionError::InsufficientSelectedFunds {
                need: 100_000_452,
                have: 42_000_000,
            }
        )
    );
    assert!(!plan.ready && plan.ticket.is_none() && plan.object_hash.is_none());
}

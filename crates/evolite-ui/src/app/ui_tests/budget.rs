//! Budget navigation and the real approval UI driven by the offline demo core.

use super::*;
use crate::screens::Screen;
use crate::screens::settings::ThemeChoice;
use evolite_api::budget::{BudgetVoteStatus, CoreBudget, CoreBudgetStatus};

fn open_budget(preset: &str, language: &str, size: egui::Vec2) -> (MutexGuard<'static, ()>, Kit) {
    let (turn, mut kit) = demo_app_with_args(preset, language, &["--network", "testnet"]);
    show_budget(&mut kit, size);
    (turn, kit)
}

fn show_budget(kit: &mut Kit, size: egui::Vec2) {
    kit.set_size(size);
    wait_for(kit, "the Core budget", |kit| {
        kit.state().screen == Screen::Budget
            && kit
                .state()
                .snapshot
                .as_ref()
                .is_some_and(|s| s.core_budget.status != CoreBudgetStatus::Disabled)
    });
    kit.run_steps(4);
}

fn snapshot(kit: &Kit) -> &CoreBudget {
    &kit.state()
        .snapshot
        .as_ref()
        .expect("budget snapshot")
        .core_budget
}

fn check_choice(kit: &mut Kit) {
    assert!(
        button(kit, "Check your choice")
            .accesskit_node()
            .is_disabled()
    );
    kit.get_by_role_and_label(Role::RadioButton, "Yes").click();
    kit.run_steps(3);
    button(kit, "Check your choice").click();
    wait_for(kit, "a verified vote plan", |k| {
        k.query_by_role(Role::PasswordInput).is_some()
    });
    assert!(button(kit, "Sign and send").accesskit_node().is_disabled());
}

fn sign_password(kit: &mut Kit, input: &str) {
    kit.get_by_role(Role::PasswordInput).click();
    kit.run_steps(2);
    kit.get_by_role(Role::PasswordInput).type_text(input);
    kit.run_steps(3);
    assert!(!button(kit, "Sign and send").accesskit_node().is_disabled());
    button(kit, "Sign and send").click();
}

#[test]
fn budget_demo_vote_changes_the_tally_only_after_confirmation() {
    let (_turn, mut kit) = open_budget("budget-vote", "en", egui::vec2(1280.0, 800.0));
    let before = snapshot(&kit).proposals[0].tally;
    let weight: u32 = snapshot(&kit)
        .my_nodes
        .iter()
        .filter(|n| n.eligible())
        .filter_map(|n| n.weight)
        .sum();
    assert!(weight > 0);
    check_choice(&mut kit);
    sign_password(&mut kit, "demo");
    wait_for(&mut kit, "a confirmed budget vote", |k| {
        let view = snapshot(k);
        !view.my_votes.is_empty()
            && view
                .my_votes
                .iter()
                .all(|v| v.status == BudgetVoteStatus::Confirmed)
    });
    let after = snapshot(&kit).proposals[0].tally;
    assert_eq!(after.yes, before.yes + weight);
    assert_eq!(after.no, before.no);
    assert_eq!(after.abstain, before.abstain);
    assert!(kit.query_by_role(Role::PasswordInput).is_none());
    button(&kit, "Back to budget").click();
    kit.run_steps(4);
    assert!(has_words(&kit, &format!("Yes: {} votes", after.yes)));
}

#[test]
fn wrong_password_and_back_keep_the_choice_without_casting_a_vote() {
    let (_turn, mut kit) = open_budget("budget-vote", "en", egui::vec2(1280.0, 800.0));
    check_choice(&mut kit);
    sign_password(&mut kit, evolite_core::DEMO_WRONG_PASSWORD);
    wait_for(&mut kit, "a refused password", |k| {
        has_words(k, "Wrong password")
    });
    assert!(snapshot(&kit).my_votes.is_empty());
    assert!(button(&kit, "Sign and send").accesskit_node().is_disabled());
    button(&kit, "Back").click();
    kit.run_steps(3);
    assert!(
        !button(&kit, "Check your choice")
            .accesskit_node()
            .is_disabled()
    );
    assert!(kit.query_by_role(Role::PasswordInput).is_none());
    assert!(snapshot(&kit).my_votes.is_empty());
}

#[test]
fn unverified_read_only_and_limited_views_cannot_offer_a_signature() {
    for preset in [
        "budget-unverified",
        "budget-readonly",
        "budget-limited",
        "budget-syncing",
        "budget-error",
    ] {
        let (_turn, kit) = open_budget(preset, "en", egui::vec2(1024.0, 768.0));
        assert!(kit.query_by_role(Role::PasswordInput).is_none());
        assert_eq!(buttons(&kit, "Sign and send"), 0);
        match preset {
            "budget-unverified" => {
                assert_eq!(buttons(&kit, "Open website"), 0);
                assert_eq!(buttons(&kit, "Cast vote"), 0);
                assert_eq!(buttons(&kit, "Check again"), 1);
            }
            "budget-readonly" => {
                assert!(snapshot(&kit).my_nodes.is_empty());
                assert_eq!(buttons(&kit, "Create proposal"), 1);
                assert!(has_words(&kit, "Next: add a voting key for your node"));
                assert!(!has_words(&kit, "Vote with"));
            }
            "budget-limited" => assert!(
                button(&kit, "Check your choice")
                    .accesskit_node()
                    .is_disabled()
            ),
            "budget-error" | "budget-syncing" => {
                assert_eq!(buttons(&kit, "Retry"), 1);
                assert_eq!(
                    has_words(&kit, "Next: check your connection"),
                    preset == "budget-error"
                );
            }
            _ => unreachable!(),
        }
    }
}

#[test]
fn compact_creation_gate_keeps_the_exit_to_voting_in_view() {
    for language in ["en", "ar"] {
        let (_turn, mut kit) = open_budget("budget", language, egui::vec2(800.0, 440.0));
        let disable = |app: &mut App| {
            let creation = &mut app
                .snapshot
                .as_mut()
                .expect("budget")
                .core_budget
                .proposal_creation;
            creation.enabled = false;
            creation.disabled_reason = Some(evolite_api::BudgetProposalBlock::FeatureOff);
        };
        draw_edited(&mut kit, 3, disable);
        let create = crate::i18n::spoken("Create proposal");
        let window = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(800.0, 440.0));
        assert!(
            window.contains_rect(button(&kit, &create).rect()),
            "{language}: creation action outside the window"
        );
        button(&kit, &create).click();
        draw_edited(&mut kit, 3, disable);
        assert!(
            has_text(&kit, &crate::i18n::spoken("Creating proposals is disabled")),
            "{language}: missing the creation gate heading"
        );
        let next = crate::i18n::spoken("Next: read and vote — creating proposals is off for now.");
        assert!(has_text(&kit, &next), "{language}: missing the next step");
        let diagnostic = "FeatureOff · Feature::BudgetProposal = false";
        assert!(!has_words(&kit, diagnostic));
        let technical = crate::i18n::spoken("Technical details");
        button(&kit, &technical).click();
        draw_edited(&mut kit, 3, disable);
        assert!(has_words(&kit, diagnostic));
        assert!(painted_has(&kit, "Feature::BudgetProposal = false"));
        let back = crate::i18n::spoken("Back to budget");
        let exit = button(&kit, &back);
        assert!(exit.rect().bottom() <= 440.0);
        exit.click();
        draw_edited(&mut kit, 3, disable);
        assert_eq!(buttons(&kit, &create), 1);
        button(&kit, &create).click();
        draw_edited(&mut kit, 3, disable);
        assert!(!has_words(&kit, diagnostic));
        assert!(kit.query_by_role(Role::PasswordInput).is_none());
    }
}

#[test]
fn proposal_gate_reports_budget_readiness_not_wallet_sync() {
    for syncing in [false, true] {
        let (_turn, mut kit) = open_budget("budget", "en", egui::vec2(1024.0, 768.0));
        let edit = |app: &mut App| {
            let snapshot = app.snapshot.as_mut().expect("budget");
            snapshot.core_budget.status = if syncing {
                CoreBudgetStatus::Syncing
            } else {
                CoreBudgetStatus::Ready
            };
            let creation = &mut snapshot.core_budget.proposal_creation;
            creation.enabled = false;
            creation.disabled_reason = if syncing {
                Some(evolite_api::BudgetProposalBlock::ReadUnavailable)
            } else {
                None
            };
        };
        draw_edited(&mut kit, 3, edit);
        assert_eq!(
            kit.state().core.proof_retry_dispatches.get(),
            0,
            "{syncing}: an automatic proof retry was sent before any action"
        );
        button(&kit, "Create proposal").click();
        draw_edited(&mut kit, 3, edit);
        assert!(!has_words(&kit, "Wallet is not synced"));
        assert_eq!(
            kit.state().core.proof_retry_dispatches.get(),
            0,
            "{syncing}: an automatic proof retry followed the gate"
        );
        if syncing {
            assert!(has_text(
                &kit,
                &crate::i18n::spoken("Checking the masternode list…")
            ));
            assert_eq!(buttons(&kit, "Try again"), 0);
        } else {
            assert!(has_text(
                &kit,
                &crate::i18n::spoken("Could not read the Core budget")
            ));
            assert_eq!(buttons(&kit, "Try again"), 1);
            button(&kit, "Try again").click();
            draw_edited(&mut kit, 4, edit);
            assert_eq!(kit.state().core.proof_retry_dispatches.get(), 1);
            draw_edited(&mut kit, 4, edit);
            assert_eq!(
                kit.state().core.proof_retry_dispatches.get(),
                1,
                "a proof retry repeated without another press"
            );
        }
    }
}

#[test]
fn disabled_budget_and_missing_nodes_offer_different_next_steps() {
    let (_turn, mut kit) = open_budget("budget-vote", "en", egui::vec2(1024.0, 768.0));
    draw_edited(&mut kit, 3, |app| {
        app.snapshot
            .as_mut()
            .expect("budget")
            .core_budget
            .my_nodes
            .clear();
    });
    assert!(has_words(
        &kit,
        "Next: check that your masternode or evonode is active"
    ));
    assert!(kit.query_by_role(Role::PasswordInput).is_none());
    draw_edited(&mut kit, 3, |app| {
        let snapshot = app.snapshot.as_mut().expect("budget");
        snapshot.network = evolite_api::Network::Mainnet;
        snapshot.core_budget.status = CoreBudgetStatus::Disabled;
    });
    assert!(has_words(&kit, "Next: switch to testnet"));
    assert_eq!(buttons(&kit, "Create proposal"), 0);
    assert_eq!(buttons(&kit, "Sign and send"), 0);
}

#[test]
fn demo_details_cannot_launch_an_external_link_even_with_verified_collateral() {
    let (_turn, mut kit) = open_budget("budget", "en", egui::vec2(1024.0, 768.0));
    let proposal = &snapshot(&kit).proposals[0];
    assert!(proposal.verified);
    button(&kit, &proposal.name).click();
    kit.run_steps(3);
    assert!(has_text(&kit, "Check proposal"));
    assert_eq!(buttons(&kit, "Open website"), 0);
    assert_eq!(buttons(&kit, "Open in browser"), 0);
    button(&kit, "Back").click();
    kit.run_steps(3);
    assert_eq!(buttons(&kit, "Create proposal"), 1);
}

#[test]
fn compact_and_rtl_selection_keep_the_exit_and_check_controls() {
    for lang in ["ru", "ar"] {
        let (_turn, mut kit) = open_budget("budget-vote", lang, egui::vec2(800.0, 440.0));
        assert_eq!(kit.query_all_by_role(Role::RadioButton).count(), 3);
        let label = crate::i18n::spoken("Back to budget");
        button(&kit, &label).click();
        kit.run_steps(3);
        assert!(kit.query_by_role(Role::PasswordInput).is_none());
        assert!(snapshot(&kit).my_votes.is_empty());
        assert!(has_text(&kit, &crate::i18n::spoken("Create proposal")));
    }
}

pub(super) fn budget_display(index: usize) -> (egui::Vec2, &'static str, ThemeChoice) {
    let size = match index % 3 {
        0 => egui::vec2(800.0, 440.0),
        1 => egui::vec2(1024.0, 768.0),
        _ => egui::vec2(1280.0, 800.0),
    };
    if index.is_multiple_of(2) {
        (size, "dark", ThemeChoice::Dark)
    } else {
        (size, "light", ThemeChoice::Light)
    }
}

pub(super) fn check_budget_footer(kit: &Kit, size: egui::Vec2, exit: &str, action: &str) {
    let window = egui::Rect::from_min_size(egui::Pos2::ZERO, size);
    let back = button(kit, exit).rect();
    let next = button(kit, action).rect();
    let lang = crate::i18n::current().code();
    for (label, rect) in [(exit, back), (action, next)] {
        assert!(
            rect.is_positive() && window.contains_rect(rect),
            "{lang} {size:?}: {label} outside the window at {rect:?}"
        );
    }
    assert!(
        !back.intersects(next),
        "{lang} {size:?}: overlapping actions"
    );
}

#[test]
fn vote_selection_and_review_keep_both_actions_in_view_in_every_language() {
    use crate::i18n::{Lang, spoken};

    for (index, lang) in Lang::ALL.into_iter().enumerate() {
        let (size, theme, want) = budget_display(index);
        let (_turn, mut kit) = demo_app_with_args(
            "budget-vote",
            lang.code(),
            &["--network", "testnet", "--theme", theme],
        );
        show_budget(&mut kit, size);
        assert!(
            kit.state().settings.theme == want,
            "{} {theme}",
            lang.code()
        );
        assert_eq!(crate::i18n::current().code(), lang.code());
        let exit = spoken("Back to budget");
        let check = spoken("Check your choice");
        let back = spoken("Back");
        let send = spoken("Sign and send");
        check_budget_footer(&kit, size, &exit, &check);
        assert!(button(&kit, &check).accesskit_node().is_disabled());
        kit.get_by_role_and_label(Role::RadioButton, &spoken("Yes"))
            .click();
        kit.run_steps(3);
        assert!(!button(&kit, &check).accesskit_node().is_disabled());
        button(&kit, &check).click();
        wait_for(&mut kit, "the vote review", |k| buttons(k, &send) == 1);
        kit.run_steps(3);
        check_budget_footer(&kit, size, &back, &send);
        assert!(button(&kit, &send).accesskit_node().is_disabled());
        button(&kit, &back).click();
        kit.run_steps(3);
        check_budget_footer(&kit, size, &exit, &check);
        assert!(!button(&kit, &check).accesskit_node().is_disabled());
        assert!(kit.query_by_role(Role::PasswordInput).is_none());
        button(&kit, &exit).click();
        kit.run_steps(3);
        let create = spoken("Create proposal");
        assert!(has_text(&kit, &create));
        let window = egui::Rect::from_min_size(egui::Pos2::ZERO, size);
        assert!(
            window.contains_rect(button(&kit, &create).rect()),
            "{} {size:?}: creation action outside the window",
            lang.code()
        );
        assert!(snapshot(&kit).my_votes.is_empty());
    }
}

#[test]
fn losing_the_verified_deposit_or_a_node_invalidates_the_visible_plan() {
    for remove_deposit in [true, false] {
        let (_turn, mut kit) = open_budget("budget-vote", "en", egui::vec2(1280.0, 800.0));
        check_choice(&mut kit);
        kit.get_by_role(Role::PasswordInput).click();
        kit.run_steps(2);
        kit.get_by_role(Role::PasswordInput).type_text("demo");
        kit.run_steps(2);
        show_edited(
            &mut kit,
            3,
            "a stale budget plan",
            |app| {
                let view = &mut app.snapshot.as_mut().expect("budget").core_budget;
                if remove_deposit {
                    view.proposals[0].collateral = evolite_api::CollateralProofView::Pending {
                        reason: evolite_api::CollateralReason::Reorg,
                        confirmations: Some(5),
                    };
                } else {
                    view.my_nodes[0].active = false;
                }
            },
            |k| k.query_by_role(Role::PasswordInput).is_none(),
        );
        assert_eq!(buttons(&kit, "Sign and send"), 0);
        assert!(snapshot(&kit).my_votes.is_empty());
    }
}

#[test]
fn partial_delivery_and_replacement_can_be_refreshed_without_another_vote() {
    for preset in ["budget-partial", "budget-changed"] {
        let (_turn, mut kit) = open_budget(preset, "en", egui::vec2(1280.0, 800.0));
        let before = snapshot(&kit).my_votes.clone();
        assert!(
            before
                .iter()
                .any(|v| v.status != BudgetVoteStatus::Confirmed)
        );
        if preset == "budget-changed" {
            assert!(before.iter().any(|v| v.previous.is_some()));
        }
        button(&kit, "Check status").click();
        wait_for(&mut kit, "the original vote echoes", |k| {
            snapshot(k)
                .my_votes
                .iter()
                .all(|v| v.status == BudgetVoteStatus::Confirmed)
        });
        let after = &snapshot(&kit).my_votes;
        assert_eq!(after.len(), before.len());
        assert!(after.iter().all(|v| before.iter().any(|old| {
            v.vote_hash == old.vote_hash && v.time == old.time && v.pro_tx == old.pro_tx
        })));
        assert!(kit.query_by_role(Role::PasswordInput).is_none());
    }
}

#[test]
fn an_unselected_network_answer_is_visible_without_an_abstention_or_weight() {
    let (_turn, mut kit) = open_budget("budget", "en", egui::vec2(1024.0, 768.0));
    kit.get_by_label("My votes").click();
    kit.run_steps(3);
    show_edited(
        &mut kit,
        3,
        "a cleared vote",
        |app| {
            let budget = &mut app.snapshot.as_mut().expect("budget").core_budget;
            budget.proposals[0].my_vote = Some(evolite_api::BudgetOwnVoteSummary {
                next_change_at: budget.last_synced_at.map(|at| at + 60),
                ..Default::default()
            });
        },
        |k| snapshot(k).proposals[0].my_vote.is_some(),
    );
    assert!(has_text(&kit, "Your answer: not selected"));
    assert!(!has_words(&kit, "Abstain"));
    assert!(!has_words(&kit, "Vote counted"));
    assert!(kit.query_by_role(Role::PasswordInput).is_none());
}

#[test]
fn more_below_draws_the_localized_hint_with_a_supported_chevron() {
    for lang in ["en", "ar"] {
        for theme in ["light", "dark"] {
            for (width, height) in [(800.0, 440.0), (1024.0, 768.0), (1280.0, 800.0)] {
                let (_turn, mut kit) =
                    demo_app_with_args("budget", lang, &["--network", "testnet", "--theme", theme]);
                show_budget(&mut kit, egui::vec2(width, height));
                let case = format!("{lang} {theme} {width}x{height}");
                let texts = painted_texts(&kit);
                assert!(
                    !texts.iter().any(|text| text.contains('\u{2304}')),
                    "{case}: unsupported chevron glyph is painted"
                );
                if width == 800.0 {
                    let hint = crate::i18n::t("More below").into_owned();
                    assert!(
                        texts.iter().any(|text| says(text, &hint)),
                        "{case}: localized More below hint is missing"
                    );
                }
            }
        }
    }
}

#[test]
fn read_only_proposal_detail_explains_unavailable_voting_and_hides_cast_vote() {
    let (_turn, mut kit) = open_budget("budget-readonly", "en", egui::vec2(1024.0, 768.0));
    let first = snapshot(&kit).proposals[0].name.clone();
    button(&kit, &first).click();
    kit.run_steps(3);
    assert!(has_text(&kit, "Check proposal"));
    assert!(has_words(&kit, "Read only: voting unavailable"));
    assert!(has_words(
        &kit,
        "You have no active masternode or voting key"
    ));
    assert_eq!(buttons(&kit, "Cast vote"), 0);

    button(&kit, "Back").click();
    kit.run_steps(3);
    assert!(has_words(&kit, "Read only: voting unavailable"));
    assert_eq!(buttons(&kit, "Create proposal"), 1);

    let second = snapshot(&kit).proposals[2].name.clone();
    button(&kit, &second).click();
    kit.run_steps(3);
    assert!(has_text(&kit, "Check proposal"));
    assert_eq!(buttons(&kit, "Cast vote"), 0);
    button(&kit, "Back").click();
    kit.run_steps(3);
    assert_eq!(buttons(&kit, "Create proposal"), 1);
}

#[test]
fn proposal_detail_with_active_nodes_still_offers_cast_vote() {
    let (_turn, mut kit) = open_budget("budget", "en", egui::vec2(1024.0, 768.0));
    let name = snapshot(&kit).proposals[0].name.clone();
    button(&kit, &name).click();
    kit.run_steps(3);
    assert!(has_text(&kit, "Check proposal"));
    assert_eq!(buttons(&kit, "Cast vote"), 1);
    button(&kit, "Cast vote").click();
    kit.run_steps(3);
    assert_eq!(kit.query_all_by_role(Role::RadioButton).count(), 3);
    button(&kit, "Back to budget").click();
    kit.run_steps(3);
    assert_eq!(buttons(&kit, "Create proposal"), 1);
}

fn painted_text_rect(kit: &Kit, parts: &[&str]) -> egui::Rect {
    fn walk(shape: &egui::Shape, parts: &[&str], found: &mut Vec<egui::Rect>) {
        match shape {
            egui::Shape::Text(text) if parts.iter().any(|part| says(text.galley.text(), part)) => {
                found.push(text.visual_bounding_rect());
            }
            egui::Shape::Vec(shapes) => shapes.iter().for_each(|shape| walk(shape, parts, found)),
            _ => {}
        }
    }
    let mut found = Vec::new();
    for clipped in &kit.output().shapes {
        walk(&clipped.shape, parts, &mut found);
    }
    assert!(!found.is_empty(), "missing painted text {parts:?}");
    found.remove(0)
}

fn same_rect(left: egui::Rect, right: egui::Rect) -> bool {
    (left.left() - right.left()).abs() < 0.5
        && (left.top() - right.top()).abs() < 0.5
        && (left.right() - right.right()).abs() < 0.5
        && (left.bottom() - right.bottom()).abs() < 0.5
}

#[test]
fn create_proposal_and_header_keep_the_same_place_across_my_votes_and_my_proposals() {
    for (lang, size) in [
        ("en", egui::vec2(1280.0, 800.0)),
        ("ar", egui::vec2(800.0, 440.0)),
    ] {
        let (_turn, mut kit) = demo_app_with_args(
            "budget",
            lang,
            &["--network", "testnet", "--theme", "light"],
        );
        show_budget(&mut kit, size);
        let create = crate::i18n::spoken("Create proposal");
        kit.get_by_label(&crate::i18n::spoken("My votes")).click();
        kit.run_steps(3);
        let votes_create = button(&kit, &create).rect();
        let votes_title = painted_text_rect(&kit, &["›", "‹"]);

        kit.get_by_label(&crate::i18n::spoken("My proposals"))
            .click();
        kit.run_steps(3);
        let proposals_create = button(&kit, &create).rect();
        let proposals_title = painted_text_rect(&kit, &["›", "‹"]);
        let case = format!("{lang} {size:?}");
        assert!(
            same_rect(votes_create, proposals_create),
            "{case}: Create proposal moved from {votes_create:?} to {proposals_create:?}"
        );
        assert!(
            same_rect(votes_title, proposals_title),
            "{case}: title moved from {votes_title:?} to {proposals_title:?}"
        );

        kit.get_by_label(&crate::i18n::spoken("My votes")).click();
        kit.run_steps(3);
        assert!(same_rect(button(&kit, &create).rect(), votes_create));
    }
}

#[test]
fn budget_headers_mark_the_next_superblock_as_approximate() {
    for (lang, want) in [
        ("en", "Next superblock ≈ "),
        ("ru", "Следующий суперблок ≈ "),
    ] {
        for preset in ["budget", "budget-proposal-form"] {
            let (_turn, kit) = open_budget(preset, lang, egui::vec2(1280.0, 800.0));
            let labels = painted_texts(&kit);
            assert!(
                labels.iter().any(|l| l
                    .strip_prefix(want)
                    .is_some_and(|date| !date.trim().is_empty())),
                "{lang} {preset}: no approximate date starts with {want:?}: {labels:?}"
            );
            assert!(
                !labels
                    .iter()
                    .any(|l| l.contains("Superblock ·") || l.contains("Суперблок ·")),
                "{lang} {preset}: definite superblock label kept: {labels:?}"
            );
        }
    }
}

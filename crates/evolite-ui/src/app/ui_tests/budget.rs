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

fn open_budget_theme(
    preset: &str,
    language: &str,
    theme: &str,
    size: egui::Vec2,
) -> (MutexGuard<'static, ()>, Kit) {
    let (turn, mut kit) = demo_app_with_args(
        preset,
        language,
        &["--network", "testnet", "--theme", theme],
    );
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

const DEMO_BUDGET_PRESETS: [&str; 20] = [
    "budget",
    "budget-vote",
    "budget-unverified",
    "budget-readonly",
    "budget-syncing",
    "budget-limited",
    "budget-partial",
    "budget-changed",
    "budget-error",
    "budget-proposal-form",
    "budget-proposal-coins",
    "budget-proposal-transport",
    "budget-proposal-rpc-readonly",
    "budget-proposal-review",
    "budget-proposal-sign",
    "budget-proposal-status",
    "budget-proposal-invalid",
    "budget-proposal-no-funds",
    "budget-proposal-unconfirmed",
    "budget-proposal-conflict",
];

fn example_marker(network: evolite_api::Network) -> String {
    let name = match network {
        evolite_api::Network::Testnet => tr!("Testnet"),
        evolite_api::Network::Mainnet => tr!("Mainnet"),
    };
    crate::i18n::t(&format!(tr!("{} · example"), crate::i18n::own(name))).into_owned()
}

fn example_marker_shape(kit: &Kit, expected: &str, case: &str) -> (egui::Rect, egui::Color32, f32) {
    fn walk(
        shape: &egui::Shape,
        clip: egui::Rect,
        expected: &str,
        out: &mut Vec<(egui::Rect, egui::Color32, f32, egui::Rect)>,
    ) {
        match shape {
            egui::Shape::Text(t) if t.galley.text() == expected => {
                let section = t
                    .galley
                    .job
                    .sections
                    .first()
                    .expect("the marker has a text section");
                out.push((
                    t.visual_bounding_rect(),
                    section.format.color,
                    section.format.font_id.size,
                    clip,
                ));
            }
            egui::Shape::Vec(v) => v.iter().for_each(|s| walk(s, clip, expected, out)),
            _ => {}
        }
    }
    let mut found = Vec::new();
    for clipped in &kit.output().shapes {
        walk(&clipped.shape, clipped.clip_rect, expected, &mut found);
    }
    assert_eq!(
        found.len(),
        1,
        "{case}: expected one example marker «{expected}», got {found:?}"
    );
    let (rect, color, size, clip) = found.remove(0);
    assert!(
        clip.expand(0.5).contains_rect(rect),
        "{case}: marker {rect:?} is clipped by {clip:?}"
    );
    (rect, color, size)
}

#[derive(Clone, Copy, Debug)]
struct PaintedRect {
    rect: egui::Rect,
    clip: egui::Rect,
    order: usize,
}

#[derive(Clone, Debug)]
struct PaintedText {
    text: String,
    bounds: egui::Rect,
    galley: egui::Rect,
    clip: egui::Rect,
    order: usize,
}

struct PaintedShapes {
    rects: Vec<PaintedRect>,
    texts: Vec<PaintedText>,
}

fn painted_shapes(shapes: &[egui::epaint::ClippedShape]) -> PaintedShapes {
    fn walk(
        shape: &egui::Shape,
        clip: egui::Rect,
        order: &mut usize,
        rects: &mut Vec<PaintedRect>,
        texts: &mut Vec<PaintedText>,
    ) {
        match shape {
            egui::Shape::Rect(r) => {
                let at = *order;
                *order += 1;
                rects.push(PaintedRect {
                    rect: r.rect,
                    clip,
                    order: at,
                });
            }
            egui::Shape::Text(t) => {
                let at = *order;
                *order += 1;
                texts.push(PaintedText {
                    text: t.galley.text().to_owned(),
                    bounds: t.visual_bounding_rect(),
                    galley: egui::Rect::from_min_size(t.pos, t.galley.size()),
                    clip,
                    order: at,
                });
            }
            egui::Shape::Vec(v) => {
                for child in v {
                    walk(child, clip, order, rects, texts);
                }
            }
            _ => {}
        }
    }
    let mut rects = Vec::new();
    let mut texts = Vec::new();
    let mut order = 0;
    for clipped in shapes {
        walk(
            &clipped.shape,
            clipped.clip_rect,
            &mut order,
            &mut rects,
            &mut texts,
        );
    }
    PaintedShapes { rects, texts }
}

fn unique_clip(clips: &[egui::Rect], what: &str) -> Result<egui::Rect, String> {
    let Some(first) = clips.first().copied() else {
        return Err(format!("no {what} shapes"));
    };
    if clips.iter().all(|clip| same_rect(*clip, first)) {
        Ok(first)
    } else {
        Err(format!("{what} shapes have different clips {clips:?}"))
    }
}

#[derive(Clone, Debug)]
enum ButtonPaint {
    Confirmed(egui::Rect),
    Unknown(String),
}

fn button_label_signature(text: &str) -> Vec<char> {
    let mut chars: Vec<char> = text
        .chars()
        .filter(|c| {
            !c.is_whitespace()
                && !matches!(
                    c,
                    '\u{061c}'
                        | '\u{200e}'
                        | '\u{200f}'
                        | '\u{202a}'..='\u{202e}'
                        | '\u{2066}'..='\u{2069}'
                        | '\u{feff}'
                )
        })
        .collect();
    chars.sort_unstable();
    chars
}

/// The clip egui actually paints this button with, tied to the button by its exact plate
/// rect and centered label, or by the label inside a row button's rect. Unrelated shapes
/// inside the button do not match, and any disagreement is reported as unknown.
fn button_painted_clip(shapes: &PaintedShapes, button: egui::Rect, label: &str) -> ButtonPaint {
    if label.is_empty() {
        return ButtonPaint::Unknown("the button has no accessible label".to_owned());
    }
    let visual = crate::i18n::visual(label);
    let owned = crate::i18n::own(label);
    let own_visual = crate::i18n::visual(&owned);
    let wanted = button_label_signature(label);
    let matches_label = |shown: &str| {
        shown == label
            || shown == visual.as_ref()
            || shown == own_visual.as_ref()
            || button_label_signature(shown) == wanted
    };
    let plate_clips: Vec<egui::Rect> = shapes
        .rects
        .iter()
        .filter(|p| same_rect(p.rect, button))
        .map(|p| p.clip)
        .collect();
    if !plate_clips.is_empty() {
        let plate_clip = match unique_clip(&plate_clips, "button plate") {
            Ok(clip) => clip,
            Err(reason) => return ButtonPaint::Unknown(reason),
        };
        let label_clips: Vec<egui::Rect> = shapes
            .texts
            .iter()
            .filter(|t| matches_label(&t.text))
            .filter(|t| {
                let at = t.galley.center();
                let center = button.center();
                (at.x - center.x).abs() <= 1.0 && (at.y - center.y).abs() <= 1.0
            })
            .map(|t| t.clip)
            .collect();
        if label_clips.is_empty() {
            let near: Vec<&str> = shapes
                .texts
                .iter()
                .filter(|t| {
                    let at = t.galley.center();
                    let center = button.center();
                    (at.x - center.x).abs() <= 1.0 && (at.y - center.y).abs() <= 1.0
                })
                .map(|t| t.text.as_str())
                .collect();
            return ButtonPaint::Unknown(format!(
                "button plate at {button:?} has no centered label {label:?}; centered texts {near:?}"
            ));
        }
        let label_clip = match unique_clip(&label_clips, "button label") {
            Ok(clip) => clip,
            Err(reason) => return ButtonPaint::Unknown(reason),
        };
        if !same_rect(plate_clip, label_clip) {
            return ButtonPaint::Unknown(format!(
                "button plate clip {plate_clip:?} differs from label clip {label_clip:?}"
            ));
        }
        return ButtonPaint::Confirmed(plate_clip);
    }
    let label_clips: Vec<egui::Rect> = shapes
        .texts
        .iter()
        .filter(|t| matches_label(&t.text))
        .filter(|t| button.expand(1.0).contains_rect(t.galley))
        .map(|t| t.clip)
        .collect();
    if label_clips.is_empty() {
        return ButtonPaint::Unknown(format!(
            "no painted plate at {button:?} and no label {label:?} inside it"
        ));
    }
    match unique_clip(&label_clips, "button label") {
        Ok(clip) => ButtonPaint::Confirmed(clip),
        Err(reason) => ButtonPaint::Unknown(reason),
    }
}

#[derive(Debug)]
enum ButtonMarker {
    Clear,
    Overlap {
        visible: egui::Rect,
        clip: egui::Rect,
    },
    Unknown(String),
}

fn marker_button_problem(
    button: egui::Rect,
    clip: egui::Rect,
    marker: egui::Rect,
) -> Option<egui::Rect> {
    let visible = button.intersect(clip);
    (visible.is_positive() && visible.intersects(marker)).then_some(visible)
}

fn button_marker_check(
    shapes: &PaintedShapes,
    button: egui::Rect,
    label: &str,
    marker: egui::Rect,
) -> ButtonMarker {
    match button_painted_clip(shapes, button, label) {
        ButtonPaint::Confirmed(clip) => match marker_button_problem(button, clip, marker) {
            Some(visible) => ButtonMarker::Overlap { visible, clip },
            None => ButtonMarker::Clear,
        },
        ButtonPaint::Unknown(reason) => ButtonMarker::Unknown(reason),
    }
}

fn assert_button_clear_of_marker(
    shapes: &PaintedShapes,
    button: egui::Rect,
    label: &str,
    marker: egui::Rect,
    case: &str,
) {
    match button_marker_check(shapes, button, label, marker) {
        ButtonMarker::Clear => {}
        ButtonMarker::Overlap { visible, clip } => panic!(
            "{case}: marker {marker:?} overlaps visible part {visible:?} of button {label:?} {button:?} clipped by {clip:?}"
        ),
        ButtonMarker::Unknown(reason) => panic!(
            "{case}: cannot confirm the painted clip of button {label:?} {button:?} crossing marker {marker:?}: {reason}"
        ),
    }
}

fn painted_exact_rects(kit: &Kit, text: &str) -> Vec<egui::Rect> {
    fn walk(shape: &egui::Shape, text: &str, out: &mut Vec<egui::Rect>) {
        match shape {
            egui::Shape::Text(t) if t.galley.text() == text => {
                out.push(t.visual_bounding_rect());
            }
            egui::Shape::Vec(v) => v.iter().for_each(|s| walk(s, text, out)),
            _ => {}
        }
    }
    let mut found = Vec::new();
    for clipped in &kit.output().shapes {
        walk(&clipped.shape, text, &mut found);
    }
    found
}

fn assert_example_marker(
    kit: &Kit,
    size: egui::Vec2,
    network: evolite_api::Network,
    dark: bool,
    case: &str,
) {
    let expected = example_marker(network);
    let (rect, color, font_size) = example_marker_shape(kit, &expected, case);
    assert_eq!(font_size, 11.0, "{case}: marker font size");
    let muted = if dark {
        crate::theme::DARK.muted
    } else {
        crate::theme::LIGHT.muted
    };
    assert_eq!(color, muted, "{case}: marker colour must be muted");
    let window = egui::Rect::from_min_size(egui::Pos2::ZERO, size);
    assert!(
        window.contains_rect(rect),
        "{case}: marker outside the window at {rect:?}"
    );
    let bp = crate::theme::Breakpoint::of(size.x);
    let (across, down) = bp.margins();
    let (across, down) = (f32::from(across), f32::from(down));
    let (content_left, content_right) = if crate::i18n::rtl() {
        (across, size.x - bp.menu_width() - across)
    } else {
        (bp.menu_width() + across, size.x - across)
    };
    assert!(
        rect.left() >= content_left - 1.0 && rect.right() <= content_right + 1.0,
        "{case}: marker {rect:?} outside content [{content_left}, {content_right}]"
    );
    if crate::i18n::rtl() {
        assert!(
            (rect.left() - content_left).abs() <= 3.0,
            "{case}: RTL marker {rect:?} not at the left edge {content_left}"
        );
    } else {
        assert!(
            (content_right - rect.right()).abs() <= 3.0,
            "{case}: LTR marker {rect:?} not at the right edge {content_right}"
        );
    }
    let content_bottom = size.y - down;
    assert!(
        (content_bottom - rect.bottom()).abs() <= 6.0,
        "{case}: marker {rect:?} not at the bottom of content {content_bottom}"
    );
    let shapes = painted_shapes(&kit.output().shapes);
    for node in kit.query_all_by_role(Role::Button) {
        let button_rect = node.rect();
        if !button_rect.intersects(rect) {
            continue;
        }
        let label = node.accesskit_node().label().unwrap_or_default();
        assert_button_clear_of_marker(&shapes, button_rect, &label, rect, case);
    }
    let more = crate::i18n::t("More below").into_owned();
    for more_rect in painted_exact_rects(kit, &more) {
        assert!(
            !more_rect.intersects(rect),
            "{case}: marker {rect:?} overlaps More below {more_rect:?}"
        );
    }
    assert!(
        kit.query_by_role_and_label(Role::Button, &expected)
            .is_none(),
        "{case}: the marker must not be a button"
    );
}

#[test]
fn a_scrolled_button_below_the_viewport_is_not_marked_as_overlapping() {
    let size = egui::vec2(1024.0, 768.0);
    let (_turn, kit) = open_budget_theme("budget", "en", "dark", size);
    let expected = example_marker(evolite_api::Network::Testnet);
    let (marker, _, _) = example_marker_shape(&kit, &expected, "scroll control");
    let scrolled_label = crate::i18n::spoken("Vote with 5 votes (2 nodes)");
    let (label, rect) = {
        let node = kit
            .query_all_by_role_and_label(Role::Button, &scrolled_label)
            .find(|node| node.rect().intersects(marker))
            .expect("a scrolled vote button crossing the marker");
        let label = node
            .accesskit_node()
            .label()
            .expect("the scrolled button has a label");
        (label, node.rect())
    };
    let window = egui::Rect::from_min_size(egui::Pos2::ZERO, size);
    assert!(
        rect.intersects(marker),
        "the scrolled button {rect:?} must cross the marker {marker:?} before clipping"
    );
    assert!(
        marker_button_problem(rect, window, marker).is_some(),
        "without clipping the scrolled button {rect:?} would overlap marker {marker:?}"
    );
    let shapes = painted_shapes(&kit.output().shapes);
    let clip = match button_painted_clip(&shapes, rect, &label) {
        ButtonPaint::Confirmed(clip) => clip,
        ButtonPaint::Unknown(reason) => {
            panic!("cannot tie the painted scrolled button {label:?} to its clip: {reason}")
        }
    };
    assert!(
        !same_rect(clip, window),
        "the scrolled button must be clipped by its viewport, not the window: {clip:?}"
    );
    assert!(
        marker_button_problem(rect, clip, marker).is_none(),
        "the viewport clip {clip:?} must remove the overlap of {rect:?} with marker {marker:?}"
    );
    assert_button_clear_of_marker(&shapes, rect, &label, marker, "scroll control");
}

#[test]
fn a_visible_button_painted_over_the_marker_fails_the_overlap_check_in_both_shape_orders() {
    let window_size = egui::vec2(1024.0, 768.0);
    let button_area = egui::Rect::from_min_size(
        egui::pos2(840.0, 700.0),
        egui::vec2(140.0, crate::components::BUTTON_HEIGHT),
    );
    let marker = egui::Rect::from_min_size(egui::pos2(893.0, 727.0), egui::vec2(92.0, 10.0));
    let label_key = "Create proposal";
    let label = crate::i18n::spoken(label_key);
    for foreign_first in [true, false] {
        let ctx = egui::Context::default();
        crate::theme::install_fonts(&ctx, crate::i18n::current(), false);
        let mut assets = crate::components::Assets {
            p: crate::theme::DARK,
            icons: crate::icons::Icons::load(),
            avatars: Default::default(),
        };
        let foreign_clip =
            egui::Rect::from_min_max(button_area.min, egui::pos2(button_area.max.x, marker.top()));
        let mut button_rect = egui::Rect::NOTHING;
        let mut output = None;
        for _ in 0..2 {
            let mut frame = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, window_size)),
                    ..Default::default()
                },
                |ui| {
                    let foreign = |ui: &egui::Ui| {
                        ui.painter().with_clip_rect(foreign_clip).text(
                            egui::pos2(button_area.left() + 8.0, button_area.top() + 4.0),
                            egui::Align2::LEFT_TOP,
                            "List row text",
                            egui::FontId::proportional(12.0),
                            egui::Color32::WHITE,
                        );
                    };
                    if foreign_first {
                        foreign(ui);
                    }
                    let response = ui
                        .scope_builder(
                            egui::UiBuilder::new()
                                .max_rect(button_area)
                                .layout(egui::Layout::left_to_right(egui::Align::Min)),
                            |ui| {
                                crate::components::button(
                                    ui,
                                    &mut assets,
                                    label_key,
                                    crate::components::ButtonKind::Primary,
                                    Some(button_area.width()),
                                )
                            },
                        )
                        .inner;
                    button_rect = response.rect;
                    if !foreign_first {
                        foreign(ui);
                    }
                },
            );
            frame.textures_delta.clear();
            output = Some(frame);
        }
        let output = output.expect("a painted frame");
        let shapes = painted_shapes(&output.shapes);
        assert!(
            button_rect.intersects(marker),
            "fixture button {button_rect:?} must overlap the marker {marker:?}"
        );
        let plate = shapes
            .rects
            .iter()
            .find(|p| same_rect(p.rect, button_rect))
            .expect("the painted button plate");
        let foreign = shapes
            .texts
            .iter()
            .find(|t| t.text == "List row text")
            .expect("the unrelated painted text");
        assert!(
            button_rect.expand(1.0).contains_rect(foreign.bounds),
            "unrelated shape {:?} must lie inside the button {button_rect:?}",
            foreign.bounds
        );
        assert!(
            !same_rect(foreign.clip, plate.clip),
            "unrelated shape clip {:?} must differ from the button clip {:?}",
            foreign.clip,
            plate.clip
        );
        assert_eq!(
            foreign.order < plate.order,
            foreign_first,
            "the foreign shape must be painted in the requested order"
        );
        let clip = match button_painted_clip(&shapes, button_rect, &label) {
            ButtonPaint::Confirmed(clip) => clip,
            ButtonPaint::Unknown(reason) => {
                panic!("cannot tie the painted visible button {label:?} to its clip: {reason}")
            }
        };
        assert!(
            clip.contains_rect(marker),
            "the button clip {clip:?} must include the marker {marker:?}"
        );
        match button_marker_check(&shapes, button_rect, &label, marker) {
            ButtonMarker::Overlap { visible, .. } => assert!(
                visible.intersects(marker),
                "overlap {visible:?} must cross marker {marker:?}"
            ),
            other => panic!("expected an overlap with the marker, got {other:?}"),
        }
        let failure = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            assert_button_clear_of_marker(&shapes, button_rect, &label, marker, "visible control");
        }))
        .expect_err("a visible button painted over the marker must fail the check");
        let message = failure
            .downcast_ref::<String>()
            .map(String::as_str)
            .or_else(|| failure.downcast_ref::<&str>().copied())
            .unwrap_or_default();
        assert!(
            message.contains("overlaps visible part"),
            "the failure must name the visible overlap, got {message:?}"
        );
    }
    let empty_shapes = painted_shapes(&[] as &[egui::epaint::ClippedShape]);
    let unknown = button_painted_clip(
        &empty_shapes,
        egui::Rect::from_min_size(egui::pos2(10.0, 10.0), egui::vec2(40.0, 20.0)),
        "Not a painted button",
    );
    assert!(
        matches!(unknown, ButtonPaint::Unknown(_)),
        "an unmatched button must be reported as unknown, not as clear"
    );
}

#[test]
fn every_demo_budget_preset_shows_the_example_marker() {
    for preset in DEMO_BUDGET_PRESETS {
        for lang in ["en", "ru"] {
            for (theme, dark) in [("dark", true), ("light", false)] {
                let wide = egui::vec2(1024.0, 768.0);
                let (_turn, mut kit) = open_budget_theme(preset, lang, theme, wide);
                let case = format!("{preset} {lang} {theme} 1024x768");
                assert_example_marker(&kit, wide, evolite_api::Network::Testnet, dark, &case);
                let compact = egui::vec2(800.0, 440.0);
                kit.set_size(compact);
                kit.run_steps(4);
                let case = format!("{preset} {lang} {theme} 800x440");
                assert_example_marker(&kit, compact, evolite_api::Network::Testnet, dark, &case);
            }
        }
    }
}

#[test]
fn key_demo_budget_screens_show_the_example_marker_at_wide_width() {
    for preset in [
        "budget",
        "budget-vote",
        "budget-proposal-form",
        "budget-proposal-status",
    ] {
        for lang in ["en", "ru"] {
            for (theme, dark) in [("dark", true), ("light", false)] {
                let size = egui::vec2(1280.0, 800.0);
                let (_turn, kit) = open_budget_theme(preset, lang, theme, size);
                let case = format!("{preset} {lang} {theme} 1280x800");
                assert_example_marker(&kit, size, evolite_api::Network::Testnet, dark, &case);
            }
        }
    }
}

#[test]
fn arabic_demo_budget_markers_are_left_aligned_and_isolated() {
    for preset in [
        "budget",
        "budget-vote",
        "budget-proposal-form",
        "budget-proposal-status",
    ] {
        for (theme, dark) in [("dark", true), ("light", false)] {
            let size = egui::vec2(1024.0, 768.0);
            let (_turn, kit) = open_budget_theme(preset, "ar", theme, size);
            let case = format!("{preset} ar {theme} 1024x768");
            assert_example_marker(&kit, size, evolite_api::Network::Testnet, dark, &case);
            let expected = example_marker(evolite_api::Network::Testnet);
            assert!(
                expected.starts_with("مثال") && expected.ends_with("Testnet"),
                "{case}: Arabic example marker reading order: {expected:?}"
            );
        }
    }
}

#[test]
fn demo_mainnet_budget_gate_shows_the_mainnet_example_marker() {
    for lang in ["en", "ru"] {
        for (theme, dark) in [("dark", true), ("light", false)] {
            let size = egui::vec2(1024.0, 768.0);
            let (_turn, mut kit) = open_budget_theme("budget", lang, theme, size);
            show_edited(
                &mut kit,
                3,
                "the demo mainnet gate",
                |app| {
                    let snapshot = app.snapshot.as_mut().expect("budget");
                    snapshot.network = evolite_api::Network::Mainnet;
                    snapshot.core_budget.status = CoreBudgetStatus::Disabled;
                },
                |kit| {
                    kit.state().snapshot.as_ref().is_some_and(|s| {
                        s.network == evolite_api::Network::Mainnet
                            && s.core_budget.status == CoreBudgetStatus::Disabled
                    })
                },
            );
            let case = format!("mainnet gate {lang} {theme} 1024x768");
            assert_example_marker(&kit, size, evolite_api::Network::Mainnet, dark, &case);
        }
    }
}

#[test]
fn real_budget_wallet_has_no_example_marker() {
    let size = egui::vec2(1024.0, 768.0);
    for preset in [
        "budget",
        "budget-vote",
        "budget-proposal-form",
        "budget-proposal-status",
    ] {
        for lang in ["en", "ru"] {
            let (_turn, mut kit) = open_budget_theme(preset, lang, "dark", size);
            let expected = example_marker(evolite_api::Network::Testnet);
            show_edited(
                &mut kit,
                3,
                "a real wallet without the example marker",
                |app| {
                    let snapshot = app.snapshot.as_mut().expect("budget");
                    snapshot.demo = false;
                    assert_eq!(snapshot.network, evolite_api::Network::Testnet);
                },
                |kit| !painted_texts(kit).iter().any(|text| text == &expected),
            );
            assert!(
                kit.state().snapshot.as_ref().is_some_and(|s| !s.demo),
                "{preset} {lang}: the real snapshot was not drawn"
            );
            assert!(
                !painted_texts(&kit).iter().any(|text| text == &expected),
                "{preset} {lang}: real wallet shows the example marker"
            );
        }
    }
}

#[test]
fn reachable_demo_budget_subpages_keep_the_example_marker() {
    let size = egui::vec2(1024.0, 768.0);
    let check = |kit: &Kit, case: &str| {
        assert_example_marker(kit, size, evolite_api::Network::Testnet, true, case);
    };
    {
        let (_turn, mut kit) = open_budget_theme("budget", "en", "dark", size);
        check(&kit, "list");
        let first = snapshot(&kit).proposals[0].name.clone();
        button(&kit, &first).click();
        kit.run_steps(3);
        check(&kit, "details");
        button(&kit, "Back").click();
        kit.run_steps(3);
        kit.get_by_label("My votes").click();
        kit.run_steps(3);
        check(&kit, "my votes");
        kit.get_by_label("My proposals").click();
        kit.run_steps(3);
        check(&kit, "my proposals");
        button(&kit, "Create proposal").click();
        kit.run_steps(3);
        check(&kit, "proposal form");
    }
    {
        let (_turn, mut kit) = open_budget_theme("budget-vote", "en", "dark", size);
        check(&kit, "vote choice");
        kit.get_by_role_and_label(Role::RadioButton, "Yes").click();
        kit.run_steps(3);
        button(&kit, "Check your choice").click();
        wait_for(&mut kit, "the vote review", |k| {
            k.query_by_role(Role::PasswordInput).is_some()
        });
        kit.run_steps(3);
        check(&kit, "vote review");
    }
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

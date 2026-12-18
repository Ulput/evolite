//! Branch O: «Forgot the password?» and the way back while a wallet is being added.

use super::*;
use crate::screens::Screen;

/// The space between the «Type «delete»» field and the deletion's buttons.
fn under_the_word(kit: &Kit) -> f32 {
    let field = kit
        .query_all_by_role(Role::TextInput)
        .last()
        .expect("the «delete» field")
        .rect();
    gap(field, button(kit, "Delete from the computer").rect())
}

/// №13: The deletion dialog gets shorter — «Forgot the password?» has no password field
/// (the dialog remembers its last size) — and its buttons still follow the «delete» field, with
/// no empty space between them.
#[test]
fn a_shorter_deletion_dialog_has_no_gap_under_the_word() {
    let (_turn, mut kit) = demo_app("delete", "en");
    kit.run_steps(5);
    let first = under_the_word(&kit);
    kit.state_mut()
        .settings
        .delete
        .as_mut()
        .expect("the deletion dialog")
        .forgot = true;
    kit.run_steps(5);
    let shorter = under_the_word(&kit);
    assert!(
        (shorter - first).abs() < 1.0,
        "{shorter} px under the word, {first} px before"
    );
}

/// Adding a wallet, the onboarding's steps have one way back at the top left — its own
/// «‹ Back» — not «Back to “…”» drawn over it.
#[test]
fn adding_a_wallet_the_password_step_has_one_way_back() {
    let (_turn, mut kit) = demo_app("wallet-add", "en");
    wait_for(&mut kit, "the wallet being added", |kit| {
        kit.state()
            .snapshot
            .as_ref()
            .is_some_and(|s| s.adding_wallet)
    });
    kit.state_mut().screen = Screen::Onboarding(crate::screens::onboarding::Flow::Restore);
    kit.run_steps(3);
    if let Some(o) = kit.state_mut().onboarding.as_mut() {
        o.step = crate::screens::onboarding::Step::Password;
    }
    kit.run_steps(3);
    let backs: Vec<String> = kit
        .query_all_by(|n| {
            n.role() == Role::Button
                && n.label()
                    .is_some_and(|l| l == "Back" || l.starts_with("Back to"))
        })
        .map(|n| n.accesskit_node().label().unwrap_or_default())
        .collect();
    assert_eq!(backs, ["Back"], "the ways back at the top");
}

/// `--screen first-run-mode` (demo presets audit, 2026-11-29): the preset alone shows the first
/// run's question — the demo has wallets, and a wallet made the mode known, so it showed the
/// Welcome's ways in.
#[test]
fn the_first_run_mode_preset_shows_the_question() {
    let (_turn, mut kit) = demo_app("first-run-mode", "en");
    wait_for(&mut kit, "the question", |kit| {
        has_text(kit, "What suits you better?")
    });
    assert!(
        !has_text(&kit, "Create a wallet"),
        "the question, not the ways in"
    );
}

/// «Simple mode» and «Advanced mode» are one width — the column's, not their words' —
/// at 1280, 1024 and 800, and in German at 800 the longer card stays in the window (its words
/// wrap). Mutant: each card as wide as its words → red.
#[test]
fn the_mode_cards_are_one_width_and_fit_the_window() {
    for (lang, width) in [("en", 1280.0), ("en", 1024.0), ("en", 800.0), ("de", 800.0)] {
        let (_turn, mut kit) = demo_app("first-run-mode", lang);
        kit.set_size(egui::vec2(width, 440.0));
        let l = crate::i18n::Lang::from_code(lang).expect("a language");
        let names = ["Simple mode", "Advanced mode"].map(|k| crate::i18n::t_in(l, k).into_owned());
        let cards = |kit: &Kit| -> Vec<egui::Rect> {
            kit.query_all_by_role(Role::RadioButton)
                .filter(|n| {
                    names
                        .iter()
                        .any(|m| n.accesskit_node().label().as_deref() == Some(m))
                })
                .map(|n| n.rect())
                .collect()
        };
        wait_for(&mut kit, "the cards", |kit| cards(kit).len() == 2);
        kit.run_steps(2);
        let cards = cards(&kit);
        let window = kit.ctx.content_rect();
        assert_eq!(cards.len(), 2, "{lang} {width}");
        assert!(
            (cards[0].width() - cards[1].width()).abs() < 0.5,
            "{lang} {width}: one width, {cards:?}"
        );
        for card in &cards {
            assert!(
                card.left() >= window.left() && card.right() <= window.right(),
                "{lang} {width}: {card:?} in {window:?}"
            );
        }
    }
}

/// A1 (UC-1): the very first run — no wallet here or on the other network — asks
/// «What suits you better?» before «Create / Restore»; «Continue» keeps the choice (Simple unless
/// Advanced is picked) and the Welcome's ways in follow; it is not asked again.
#[test]
fn the_first_run_asks_the_mode_once() {
    for advanced in [false, true] {
        let (_turn, mut kit) = demo_app("first-run-mode", "en");
        kit.state_mut().networks.other_wallets = 0;
        // The demo has wallets: its first frames knew the mode (A10); a first run knows none.
        kit.state_mut().settings.as_first_run();
        let empty = |app: &mut App| {
            if let Some(s) = app.snapshot.as_mut() {
                s.wallets.clear();
            }
        };
        show_edited(&mut kit, 2, "the question", empty, |k| {
            has_text(k, "What suits you better?")
        });
        assert!(
            !has_text(&kit, "Create a wallet"),
            "asked before the ways in"
        );
        if advanced {
            kit.get_by_role_and_label(Role::RadioButton, "Advanced mode")
                .click();
            draw_edited(&mut kit, 2, empty);
        }
        kit.get_by_role_and_label(Role::Button, "Continue").click();
        show_edited(&mut kit, 2, "the ways in", empty, |k| {
            has_text(k, "Create a wallet")
        });
        assert_eq!(
            kit.state().settings.is_on("advanced"),
            advanced,
            "the mode kept"
        );
        assert!(!kit.state().settings.mode_to_ask(), "not asked again");
    }
}

/// (3), As made `segmented`: the phrase-length radio buttons on «Create» and
/// «Restore» are named in the interface language for a screen reader — in Russian «12 слов» and
/// «24 слова», never «12 words». Mutant: the raw key as the name → red.
#[test]
fn the_phrase_length_is_named_in_the_interface_language() {
    for lang in crate::i18n::Lang::ALL {
        let code = lang.code();
        let expected = [
            crate::i18n::t_in(lang, "12 words").into_owned(),
            crate::i18n::t_in(lang, "24 words").into_owned(),
        ];
        for preset in ["create", "restore"] {
            let (_turn, mut kit) = demo_app(preset, code);
            kit.run_steps(3);
            let names: Vec<String> = kit
                .query_all_by_role(Role::RadioButton)
                .filter_map(|n| n.accesskit_node().label())
                .collect();
            for want in &expected {
                assert!(
                    names.iter().any(|n| n == want),
                    "{code} {preset}: {names:?}, want {expected:?}"
                );
            }
            if code != "en" {
                assert!(
                    !names.iter().any(|n| n == "12 words" || n == "24 words"),
                    "{code} {preset}: raw English names in {names:?}"
                );
            }
        }
    }
}

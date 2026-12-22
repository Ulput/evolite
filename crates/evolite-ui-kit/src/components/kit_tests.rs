//! Each painted component in two states, as a screen reader and a click see it: what the
//! component says it is, and what a click on it does. A component is drawn alone in a harness
//! with the app's fonts, outside any screen.

use super::prelude::*;
use super::*;
use crate::theme::DARK;
use egui::accesskit::{Role, Toggled};
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT, Queryable};

/// A component under test: the kit's assets, its own state `S`, and whether the app's fonts
/// are in (they take effect from the next frame, so the first one draws nothing).
struct Kit<S> {
    a: Assets,
    fonts: bool,
    s: S,
}

/// Draws `draw` every frame in an 800 × 600 window, three frames in.
fn kit<S: 'static>(
    s: S,
    mut draw: impl FnMut(&mut Ui, &mut Assets, &mut S) + 'static,
) -> Harness<'static, Kit<S>> {
    let state = Kit {
        a: Assets {
            p: DARK,
            icons: crate::icons::Icons::load(),
            avatars: Default::default(),
        },
        fonts: false,
        s,
    };
    let mut h = Harness::builder()
        .with_size(vec2(800.0, 600.0))
        .build_ui_state(
            move |ui, k: &mut Kit<S>| {
                if !k.fonts {
                    crate::theme::install_fonts(ui.ctx(), crate::i18n::Lang::En, false);
                    k.fonts = true;
                    return;
                }
                draw(ui, &mut k.a, &mut k.s);
            },
            state,
        );
    h.run_steps(3);
    h
}

/// The widget named `label`, not its words drawn as a label beside it.
fn widget<'h, S>(h: &'h Harness<'_, Kit<S>>, label: &'h str) -> egui_kittest::Node<'h> {
    h.query_all_by_label(label)
        .find(|n| n.accesskit_node().role() != Role::Label)
        .unwrap_or_else(|| panic!("no widget named {label:?}"))
}

fn toggled<S>(h: &Harness<'_, Kit<S>>, label: &str) -> Option<Toggled> {
    widget(h, label).accesskit_node().toggled()
}

/// Whether the widget says it is the one chosen: a radio button by its toggle, the rest by
/// selection.
fn chosen<S>(h: &Harness<'_, Kit<S>>, label: &str) -> bool {
    let node = widget(h, label);
    let node = node.accesskit_node();
    node.toggled() == Some(Toggled::True) || node.is_selected() == Some(true)
}

fn disabled<S>(h: &Harness<'_, Kit<S>>, label: &str) -> bool {
    widget(h, label).accesskit_node().is_disabled()
}

#[test]
fn a_toggle_says_whether_it_is_on() {
    for on in [false, true] {
        let h = kit(on, |ui, a, on| {
            toggle(ui, &a.p, *on, "Hide balances");
        });
        let want = if on { Toggled::True } else { Toggled::False };
        assert_eq!(toggled(&h, "Hide balances"), Some(want), "on: {on}");
    }
}

#[test]
fn a_checkbox_click_turns_it_on_and_off() {
    let mut h = kit(false, |ui, a, on| {
        checkbox(ui, a, on, "I wrote it down");
    });
    assert_eq!(toggled(&h, "I wrote it down"), Some(Toggled::False));
    widget(&h, "I wrote it down").click();
    h.run_steps(2);
    assert!(h.state().s, "the first click turns it on");
    assert_eq!(toggled(&h, "I wrote it down"), Some(Toggled::True));
    widget(&h, "I wrote it down").click();
    h.run_steps(2);
    assert!(!h.state().s, "the second click turns it off");
}

/// A word chip is a label in both its looks, never a Tab stop.
#[test]
fn a_word_chip_is_a_label_with_and_without_its_border() {
    for bordered in [false, true] {
        let mut h = kit(bordered, |ui, a, bordered| {
            word_chip(ui, &a.p, "Working", a.p.accent, *bordered);
        });
        let role = h
            .query_all_by_label("Working")
            .next()
            .unwrap_or_else(|| panic!("no chip, bordered: {bordered}"))
            .accesskit_node()
            .role();
        assert_eq!(role, Role::Label, "bordered: {bordered}");
        h.key_press(egui::Key::Tab);
        h.run_steps(2);
        assert!(
            h.ctx.memory(|m| m.focused()).is_none(),
            "no Tab stop, bordered: {bordered}"
        );
    }
}

#[test]
fn a_pill_and_a_menu_item_say_whether_they_are_chosen() {
    for on in [false, true] {
        let h = kit(on, |ui, a, on| {
            pill_named(ui, &a.p, "All", "All payments", *on);
            nav_item(ui, a, "home", "Overview", *on, false, 40.0);
        });
        assert_eq!(chosen(&h, "All payments"), on, "pill, on: {on}");
        assert_eq!(chosen(&h, "Overview"), on, "menu item, on: {on}");
    }
}

#[test]
fn an_option_card_says_whether_it_is_chosen_and_takes_a_click() {
    for on in [false, true] {
        let mut h = kit((on, 0u32), |ui, a, (on, clicks)| {
            if option_card(ui, a, "key", "Restore", "From the phrase", *on).clicked() {
                *clicks += 1;
            }
        });
        assert_eq!(chosen(&h, "Restore"), on, "on: {on}");
        widget(&h, "Restore").click();
        h.run_steps(2);
        assert_eq!(h.state().s.1, 1, "on: {on}");
    }
}

#[test]
fn a_segmented_click_chooses_and_an_item_turned_off_does_not() {
    let mut h = kit(0usize, |ui, a, chosen| {
        segmented_with_off(
            ui,
            &a.p,
            &["Light", "Dark", "Auto"],
            chosen,
            false,
            &[None, None, Some("Not on this system")],
        );
    });
    assert!(chosen(&h, "Light"));
    assert!(!disabled(&h, "Dark"));
    widget(&h, "Dark").click();
    h.run_steps(2);
    assert_eq!(h.state().s, 1, "Dark is chosen");
    assert!(chosen(&h, "Dark"));
    assert!(disabled(&h, "Auto"), "the item turned off says so");
    widget(&h, "Auto").click();
    h.run_steps(2);
    assert_eq!(
        h.state().s,
        1,
        "a click on the item turned off chooses nothing"
    );
}

#[test]
fn an_error_has_details_only_when_it_was_given_them() {
    for details in [None, Some("peer closed the connection")] {
        let h = kit(details, |ui, a, details| {
            error_notice(ui, a, "Could not send", *details);
        });
        assert!(h.query_by_label("Could not send").is_some());
        assert_eq!(
            h.query_by_label("Details").is_some(),
            details.is_some(),
            "details: {details:?}"
        );
    }
}

#[test]
fn a_titled_error_has_details_only_when_it_was_given_them() {
    for details in [None, Some("peer closed the connection")] {
        let h = kit(details, |ui, a, details| {
            error_notice_titled(
                ui,
                a,
                "Could not read the name",
                "Nothing was sent or spent.",
                *details,
            );
        });
        assert!(h.query_by_label("Could not read the name").is_some());
        assert!(h.query_by_label("Nothing was sent or spent.").is_some());
        assert_eq!(
            h.query_by_label("Details ›").is_some(),
            details.is_some(),
            "details: {details:?}"
        );
    }
}

#[test]
fn notices_and_warnings_show_their_words() {
    let h = kit((), |ui, a, ()| {
        info_notice(ui, a, "One");
        confirmed_notice(ui, a, "Two");
        warning_notice(ui, a, "Three");
        pending_notice(ui, a, "Four");
        attention_notice(ui, a, "Five");
        warning(ui, a, "Six");
        danger_warning(ui, a, "Seven");
    });
    for words in ["One", "Two", "Three", "Four", "Five", "Six", "Seven"] {
        assert!(h.query_by_label(words).is_some(), "{words}");
    }
}

#[test]
fn an_empty_card_has_a_button_only_with_an_action() {
    for action in [None, Some("Receive")] {
        let mut h = kit((action, false), |ui, a, (action, pressed)| {
            let card = EmptyCard {
                icon: Some("receive"),
                title: Some("No payments yet"),
                text: "Payments show here.",
                action: *action,
                note: None,
            };
            *pressed |= card.show(ui, a, 400.0);
        });
        assert!(h.query_by_label("No payments yet").is_some());
        assert_eq!(h.query_by_label("Receive").is_some(), action.is_some());
        if action.is_some() {
            h.get_by_label("Receive").click();
            h.run_steps(2);
            assert!(h.state().s.1, "the button is pressed");
        }
    }
}

#[test]
fn an_empty_line_has_a_link_only_with_an_action() {
    for action in [None, Some("Add")] {
        let h = kit(action, |ui, a, action| {
            empty_line(ui, a, "No names", *action);
        });
        assert!(h.query_by_label("No names").is_some());
        assert_eq!(h.query_by_label("Add").is_some(), action.is_some());
    }
}

/// What the footer's buttons were last pressed as.
struct Foot {
    ready: bool,
    busy: bool,
    pressed: Vec<Pressed>,
}

fn footer_kit(ready: bool, busy: bool) -> Harness<'static, Kit<Foot>> {
    let foot = Foot {
        ready,
        busy,
        pressed: Vec::new(),
    };
    kit(foot, |ui, a, f| {
        let got = DialogFooter::new("Cancel", "Save")
            .ready(f.ready)
            .busy(f.busy, "Saving")
            .show(ui, a);
        if !matches!(got, Pressed::Nothing) {
            f.pressed.push(got);
        }
    })
}

#[test]
fn a_footer_action_waits_until_the_form_is_ready() {
    let mut h = footer_kit(false, false);
    assert!(disabled(&h, "Save"), "not ready");
    h.get_by_label("Save").click();
    h.run_steps(2);
    assert!(
        h.state().s.pressed.is_empty(),
        "a click on a disabled action does nothing"
    );

    let mut h = footer_kit(true, false);
    assert!(!disabled(&h, "Save"), "ready");
    h.get_by_label("Save").click();
    h.run_steps(2);
    assert!(matches!(h.state().s.pressed[..], [Pressed::Action]));
    h.get_by_label("Cancel").click();
    h.run_steps(2);
    assert!(matches!(
        h.state().s.pressed[..],
        [Pressed::Action, Pressed::Cancel]
    ));
}

#[test]
fn a_busy_footer_says_what_it_does_and_cannot_be_pressed() {
    let h = footer_kit(true, true);
    assert!(
        h.query_by_label("Save").is_none(),
        "the busy words replace the action"
    );
    assert!(disabled(&h, "Saving"));
}

#[test]
fn a_primary_is_off_until_ready() {
    for ready in [false, true] {
        let h = kit(ready, |ui, a, ready| {
            primary_if(ui, a, "Continue", *ready);
        });
        assert_eq!(disabled(&h, "Continue"), !ready, "ready: {ready}");
    }
}

#[test]
fn a_back_link_names_where_it_goes_and_takes_a_click() {
    let mut h = kit(0u32, |ui, a, clicks| {
        if back_link(ui, a, "Settings").clicked() {
            *clicks += 1;
        }
    });
    assert_eq!(h.state().s, 0);
    h.get_by_label("Back: Settings").click();
    h.run_steps(2);
    assert_eq!(h.state().s, 1);
}

#[test]
fn a_page_header_shows_its_count_only_when_there_is_one() {
    for count in [None, Some("12")] {
        let h = kit(count, |ui, a, count| {
            page_header(ui, a, "Contacts", *count, |_, _| {});
        });
        assert!(h.query_by_label("Contacts").is_some());
        assert_eq!(h.query_by_label("12").is_some(), count.is_some());
    }
}

#[test]
fn a_full_id_has_a_copy_button_only_when_asked() {
    let id = "4EfA9Jrvv3nnCFdSf7fad59851iiTRZ6Wcu6YVJ4iSeF";
    for copy in [false, true] {
        let h = kit(copy, move |ui, a, copy| {
            full_id(ui, a, id, *copy);
        });
        let button = h.query_all_by_label_contains("Copy").count();
        assert_eq!(button > 0, copy, "copy: {copy}");
    }
}

#[test]
fn a_dialog_closes_by_its_cross() {
    let mut h = kit(0u32, |ui, a, closed| {
        let shut =
            Dialog::titled("kit-dialog", "send", "A dialog", 400.0).show_middle(ui, a, |ui, a| {
                button(ui, a, "Inside", ButtonKind::Ghost, None);
                false
            });
        *closed += u32::from(shut);
    });
    assert!(h.query_by_label("Inside").is_some(), "open");
    assert_eq!(h.state().s, 0, "nothing closed it yet");
    h.get_by_label("Close").click();
    h.run_steps(2);
    assert!(h.state().s > 0, "the cross closes it");
}

#[test]
fn a_text_field_takes_typing_in_both_kinds() {
    for (kind, name) in [(FieldKind::Text, "text"), (FieldKind::Password, "password")] {
        let mut h = kit((String::new(), false), move |ui, a, (value, focused)| {
            let resp = text_field(ui, &a.p, "kit-field", value, "Name", kind, |_| {});
            if !*focused {
                resp.request_focus();
                *focused = true;
            }
        });
        h.run_steps(2);
        h.input_mut().events.push(egui::Event::Text("abc".into()));
        h.run_steps(2);
        assert_eq!(h.state().s.0, "abc", "{name}");
    }
}

#[test]
fn steps_and_check_lines_draw_every_state() {
    let h = kit((), |ui, a, ()| {
        for (n, state) in [StepState::Waiting, StepState::Now, StepState::Done]
            .into_iter()
            .enumerate()
        {
            numbered_step_at(ui, a, n + 1, &format!("Step {}", n + 1), "detail", state);
        }
        for (n, mark) in [Mark::Yes, Mark::Now, Mark::Later].into_iter().enumerate() {
            check_line(ui, a, mark, &format!("Line {}", n + 1));
        }
        progress_bar(ui, &a.p, 0.5);
    });
    // A check line paints its words; only the steps are labels.
    for words in ["Step 1", "Step 2", "Step 3"] {
        assert!(h.query_by_label(words).is_some(), "{words}");
    }
}

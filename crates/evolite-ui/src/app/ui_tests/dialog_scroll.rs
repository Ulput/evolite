//! However low the window, a dialog stays in it. The header stays at the top, the
//! footer (the password, its line of error, the buttons) at the bottom, and the middle between
//! them scrolls, with a fade at its bottom while there is more below: the middle keeps
//! at least [`crate::components::MIN_MIDDLE`]; in a window too low for that and the footer, the
//! footer scrolls with the middle under the header.

use super::*;
use crate::components::{DialogSeen, dialog_seen};
use crate::presets::STATIC_NAMES as NAMES;

/// The windows of AC-T1: 800×600, the smallest the app allows (800×440) and 1280×720 at 150 %
/// ('s block of change).
const LOW: [[f32; 2]; 3] = [[800.0, 600.0], [800.0, 440.0], [853.0, 533.0]];
const SMALLEST: [f32; 2] = [800.0, 440.0];

fn window(kit: &Kit) -> egui::Rect {
    kit.ctx.content_rect()
}

/// The dialog drawn in the last frame.
fn seen(kit: &Kit) -> DialogSeen {
    dialog_seen(&kit.ctx).expect("a dialog drawn")
}

/// Where the dialog's own widgets of `role` are: not those of the page behind it.
fn in_dialog(kit: &Kit, role: Role) -> Vec<egui::Rect> {
    let dialog = seen(kit);
    kit.query_all_by_role(role)
        .filter(|n| {
            let mut node = n.accesskit_node().parent();
            while let Some(up) = node {
                if dialog.nodes.contains(&up.locate().0.0) {
                    return true;
                }
                node = up.parent();
            }
            false
        })
        .map(|n| n.rect())
        .collect()
}

/// Where the dialog's password fields are.
fn passwords(kit: &Kit) -> Vec<egui::Rect> {
    in_dialog(kit, Role::PasswordInput)
}

/// The buttons in the dialog's footer.
fn footer_buttons(kit: &Kit, footer: egui::Rect) -> Vec<egui::Rect> {
    in_dialog(kit, Role::Button)
        .into_iter()
        .filter(|r| footer.contains_rect(*r))
        .collect()
}

/// Everything AC-T1 asks of a dialog that is up: its footer, the buttons in it and every
/// password field are wholly in the window, and no password field is in the scrolled middle.
/// What is wrong, else nothing.
pub(super) fn kept(kit: &Kit) -> Vec<String> {
    let window = window(kit);
    let dialog = seen(kit);
    let mut wrong = Vec::new();
    // A middle that scrolls keeps a few lines of the window, never a strip; in the
    // one scroll down to two when the footer under it has grown (r4: the buttons come first),
    // and when a kept summary is pinned with the footer inside the window (N13: the warning,
    // the fee and the tick stay in sight while the choice scrolls under them).
    let pinned_summary = dialog.id == egui::Id::new("give-up")
        && dialog.footer.is_some_and(|f| window.contains_rect(f))
        && dialog.summary.is_some_and(|(s, _)| window.contains_rect(s));
    let least = if dialog.one_scroll || pinned_summary {
        crate::components::MIN_SCROLL
    } else {
        crate::components::MIN_MIDDLE
    };
    if let Some(view) = dialog.scrolled
        && view.height() < least - 1.0
    {
        wrong.push(format!("its scrolled part is {:.0} px high", view.height()));
    }
    // Too low a window for the summary to stay put: it scrolls with the middle under
    // the header. The dialog stays in the window, and its footer stays pinned in it like any
    // other (r4: scrolled with the middle, the real app's buttons were out of reach).
    if dialog.one_scroll && !window.contains_rect(dialog.rect.shrink(1.0)) {
        wrong.push(format!("the dialog {:?} is out of {window:?}", dialog.rect));
    }
    match dialog.footer {
        Some(footer) => {
            if !window.contains_rect(footer) {
                wrong.push(format!("the footer {footer:?} is out of {window:?}"));
            }
            if footer_buttons(kit, footer).is_empty() {
                wrong.push("no button in the footer".into());
            }
        }
        // It scrolls with buttons in the middle: a forgotten footer. A list to choose from
        // (the languages) has none to keep in sight.
        None => {
            if let Some(view) = dialog.scrolled {
                let buttons = in_dialog(kit, Role::Button)
                    .into_iter()
                    .filter(|r| r.top() >= view.top())
                    .count();
                if buttons > 0 {
                    wrong.push(format!(
                        "it scrolls with {buttons} buttons, and has no footer"
                    ));
                }
            }
        }
    }
    for field in passwords(kit) {
        if !window.contains_rect(field) {
            wrong.push(format!("a password field {field:?} is out of {window:?}"));
        }
        if dialog
            .scrolled
            .is_some_and(|view| field.top() < view.bottom())
        {
            wrong.push(format!(
                "a password field {field:?} scrolls with the middle"
            ));
        }
    }
    wrong
}

/// The password asked for every spend, so that the last look and the profile show their field.
fn with_password(w: &mut evolite_api::Wallet) {
    w.password_each_send = true;
}

/// Frames at `size` with the password asked, until the dialog has been drawn there twice.
fn dialog_at(kit: &mut Kit, size: [f32; 2]) {
    kit.set_size(egui::vec2(size[0], size[1]));
    show_wallet_edited(kit, 4, "the dialog at its size", with_password, |kit| {
        dialog_seen(&kit.ctx).is_some()
    });
}

/// AC-T1: «Check the payment» with coins and the password, the DashPay profile and an
/// operation's card: in each low window the main button and the password field are in it.
#[test]
fn the_tallest_dialogs_keep_their_password_and_buttons_in_a_low_window() {
    for preset in ["send-coins-confirm", "edit-profile", "activity-card"] {
        let (_turn, mut kit) = demo_app(preset, "en");
        opening_frame(&mut kit, preset);
        for size in LOW {
            dialog_at(&mut kit, size);
            let wrong = kept(&kit);
            assert!(wrong.is_empty(), "{preset} at {size:?}: {wrong:?}");
            if preset != "activity-card" {
                assert_eq!(passwords(&kit).len(), 1, "{preset}: its password field");
            }
        }
        // The smallest window is too low for any of them whole: the middle scrolls.
        dialog_at(&mut kit, SMALLEST);
        assert!(seen(&kit).scrolled.is_some(), "{preset}: nothing scrolls");
    }
}

/// A fresh English app at 1024×768, with the link request visible on connect presets.
pub(super) fn start_dialog_preset(preset: &str) -> (MutexGuard<'static, ()>, Kit) {
    let (turn, mut kit) = demo_app(preset, "en");
    if preset.starts_with("connect") {
        wait_for(&mut kit, "the app's request", |kit| {
            dialog_seen(&kit.ctx).is_some()
        });
    }
    (turn, kit)
}

// These shells expose no spending action until a user changes page or form. The
// payment sweep only inspects them; the independent footer check can start here.
fn read_only_dialog(d: &DialogSeen) -> bool {
    !d.spends
        && matches!(
            d.name.as_str(),
            "activity-card"
                | "send-coins"
                | "receive-earlier"
                | "lang-picker"
                | "rename-wallet"
                | "network-switch"
                | "nodes-dialog"
                | "report"
                | "resync"
                | "token-add"
                | "app-link-refused"
                | "tax-explainer"
                | "my-qr"
                | "contact-profile"
                | "contest"
                | "phrase-dialog"
                | "check-phrase"
                | "nft-card"
                | "mixing-day"
                | "app-remove"
                | "pool-address-dialog"
        )
}

/// Payment discovery always visits the preset. Only an observed, audited read-only form
/// whose startup commands and layout are complete can share its original app with the footer.
pub(super) fn payment_dialog(kit: &mut Kit, preset: &str) -> (Option<DialogSeen>, bool, bool) {
    let at_start = dialog_seen(&kit.ctx).is_some();
    let stable = close_frame(kit, preset, kit.ctx.content_rect().size());
    let previous = dialog_seen(&kit.ctx);
    let current = drawn_now(kit);
    let saw_dialog = at_start || previous.is_some() || current.is_some();
    let share = stable
        && previous.zip(current.as_ref()).is_some_and(|(old, now)| {
            read_only_dialog(now) && old.id == now.id && old.footer == now.footer
        });
    (current, share, saw_dialog)
}

/// AC-T1 checks its own fresh dialog, including ones only seen briefly during startup.
pub(super) fn footer_at_smallest(preset: &str) -> Option<Vec<String>> {
    let (_turn, mut kit) = start_dialog_preset(preset);
    let size = kit.ctx.content_rect().size();
    close_frame(&mut kit, preset, size);
    footer_from_start(&mut kit, preset)
}

pub(super) fn footer_from_start(kit: &mut Kit, preset: &str) -> Option<Vec<String>> {
    let original = dialog_seen(&kit.ctx);
    kit.set_size(egui::vec2(SMALLEST[0], SMALLEST[1]));
    if original.is_none() {
        // The small viewport can open its own dialog even when the regular page has none.
        settle(kit);
    } else {
        kit.run_steps(3);
    }
    let Some(dialog) = drawn_now(kit) else {
        original?;
        return Some(vec![format!("{preset}: the dialog went at 800×440")]);
    };
    if let Some(original) = original
        && dialog.id != original.id
    {
        return Some(vec![format!(
            "{preset}: {} replaced {} at 800×440",
            dialog.name, original.name
        )]);
    }
    let id = dialog.id;
    Some(
        kept(kit)
            .into_iter()
            .map(|w| format!("{preset} ({id:?}): {w}"))
            .collect(),
    )
}

/// Standalone footer diagnosis. The regular payment sweep also checks every discovered footer.
#[test]
#[ignore = "also covered by paid_once; run alone for a footer-only diagnosis"]
fn every_dialog_keeps_its_footer_in_the_smallest_window() {
    let mut wrong = Vec::new();
    let mut dialogs = 0;
    for preset in NAMES {
        if matches!(*preset, "sync" | "sync-nodes") {
            continue;
        }
        if let Some(findings) = footer_at_smallest(preset) {
            dialogs += 1;
            wrong.extend(findings);
        }
    }
    assert!(dialogs > 30, "only {dialogs} presets open a dialog");
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// AC-T2: a short dialog in a tall window is as it was: nothing scrolls, no fade, and its
/// buttons end the dialog with nothing added under them.
#[test]
fn a_short_dialog_in_a_tall_window_is_as_before() {
    let (_turn, mut kit) = demo_app("wallet-rename", "en");
    opening_frame(&mut kit, "wallet-rename");
    kit.set_size(egui::vec2(1280.0, 800.0));
    kit.run_steps(4);
    let dialog = seen(&kit);
    assert!(dialog.scrolled.is_none(), "it scrolls");
    assert!(dialog.fade.is_none(), "a fade");
    let lowest = kit
        .query_all_by_role(Role::Button)
        .map(|n| n.rect())
        .filter(|r| dialog.rect.contains_rect(*r))
        .map(|r| r.bottom())
        .fold(f32::MIN, f32::max);
    assert!(
        (dialog.rect.bottom() - lowest).abs() < 1.0,
        "space under the buttons: {} below {lowest}",
        dialog.rect.bottom()
    );
}

/// AC-T5: the window goes from 1024×768 down to 800×440 with «Check the payment» open: a frame
/// later its buttons and password are in the window, and its top is not above it.
#[test]
fn a_dialog_open_while_the_window_shrinks_stays_in_it() {
    let (_turn, mut kit) = demo_app("send-coins-confirm", "en");
    opening_frame(&mut kit, "send-coins-confirm");
    dialog_at(&mut kit, [1024.0, 768.0]);
    kit.set_size(egui::vec2(SMALLEST[0], SMALLEST[1]));
    kit.step();
    kit.step();
    let wrong = kept(&kit);
    assert!(wrong.is_empty(), "{wrong:?}");
    assert!(
        seen(&kit).rect.top() >= window(&kit).top(),
        "above the window"
    );
}

/// AC-T6: Tab through the middle of the DashPay profile in the smallest window (its picture
/// link, name and «Bio»): what it lands on is in the visible part; the password field, in the
/// footer, never moves the middle. A button below the fold brought into view (fields scroll to
/// their cursor themselves) is `card::tab_brings_what_it_lands_on_into_view`, on this same rule.
#[test]
fn tab_brings_into_view_and_the_password_moves_nothing() {
    let (_turn, mut kit) = demo_app("edit-profile", "en");
    opening_frame(&mut kit, "edit-profile");
    dialog_at(&mut kit, SMALLEST);
    let field = passwords(&kit)[0];
    let mut seen_in_middle = 0;
    for _ in 0..16 {
        let before = seen(&kit).offset;
        tab(&mut kit, false);
        kit.run_steps(4);
        let Some(focus) = kit
            .query_all_by(|n| n.is_focused())
            .next()
            .map(|n| n.rect())
        else {
            continue;
        };
        let dialog = seen(&kit);
        let view = dialog.scrolled.expect("the middle scrolls");
        if focus == passwords(&kit)[0] {
            assert_eq!(dialog.offset, before, "the password moved the middle");
            assert_eq!(focus, field, "the password field moved");
        } else if focus.top() < view.bottom() && focus.bottom() > view.top() {
            assert!(
                focus.top() >= view.top() - 1.0 && focus.bottom() <= view.bottom() + 1.0,
                "{focus:?} is cut by the middle {view:?}"
            );
            seen_in_middle += 1;
        }
    }
    assert!(seen_in_middle > 0, "Tab never went through the middle");
}

/// Turns the wheel over the dialog's middle.
fn wheel(kit: &mut Kit, by: f32) {
    let view = seen(kit).scrolled.expect("the middle scrolls");
    kit.hover_at(view.center());
    kit.event(egui::Event::MouseWheel {
        unit: egui::MouseWheelUnit::Point,
        delta: egui::vec2(0.0, by),
        phase: egui::TouchPhase::Move,
        modifiers: Default::default(),
    });
    kit.run_steps(4);
}

/// AC-T7, AC-D3: the fade shows while there is more below, at the middle's bottom, and goes at
/// its end; the wheel reaches the end.
#[test]
fn the_fade_shows_only_while_there_is_more_below() {
    let (_turn, mut kit) = demo_app("send-coins-confirm", "en");
    opening_frame(&mut kit, "send-coins-confirm");
    dialog_at(&mut kit, SMALLEST);
    let view = seen(&kit).scrolled.expect("the middle scrolls");
    let fade = seen(&kit).fade.expect("a fade at the top");
    assert_eq!(fade.bottom(), view.bottom(), "the fade ends the middle");
    assert_eq!(fade.height(), 16.0);
    for _ in 0..20 {
        if seen(&kit).fade.is_none() {
            break;
        }
        wheel(&mut kit, -200.0);
    }
    assert!(seen(&kit).fade.is_none(), "a fade at the end");
    assert!(seen(&kit).offset > 0.0, "the wheel did nothing");
}

/// Presses the dialog's bar (the side padding beside its middle, `x` on the screen) near the
/// middle's bottom and lets go: whether the middle went down.
fn press_the_bar(kit: &mut Kit, x: f32) -> bool {
    let view = seen(kit).scrolled.expect("the middle scrolls");
    let at = egui::pos2(x, view.bottom() - 12.0);
    let before = seen(kit).offset;
    kit.hover_at(at);
    kit.run_steps(2);
    kit.drag_at(at);
    kit.run_steps(2);
    kit.drop_at(at);
    kit.run_steps(4);
    seen(kit).offset > before + 20.0
}

/// AC-T8, AC-D5: in Arabic the bar stands on the left of the middle: pressed there, it takes the
/// middle down; in English, on the right. The fade is the same.
#[test]
fn the_bar_is_on_the_left_in_arabic() {
    for lang in ["en", "ar"] {
        let (_turn, mut kit) = demo_app("send-coins-confirm", lang);
        opening_frame(&mut kit, "send-coins-confirm");
        dialog_at(&mut kit, SMALLEST);
        assert!(seen(&kit).fade.is_some(), "{lang}: no fade");
        // The layout is left to right; the picture and the pointer are turned over in Arabic.
        let right = seen(&kit).scrolled.expect("the middle scrolls").right() + 5.0;
        let x = if lang == "ar" {
            window(&kit).width() - right
        } else {
            right
        };
        assert!(press_the_bar(&mut kit, x), "{lang}: no bar at {x}");
    }
}

/// The dialog's frame from the window's top and bottom edges: its content less the 24 of
/// padding and the 1 of stroke.
fn margins(kit: &Kit) -> (f32, f32) {
    let frame = seen(kit).rect.expand(25.0);
    let window = window(kit);
    (frame.top() - window.top(), window.bottom() - frame.bottom())
}

/// The designer (review): a dialog that scrolls stands 16 from the window's top and
/// bottom, so the screen behind shows around it.
#[test]
fn a_dialog_that_scrolls_stands_16_from_the_window() {
    let (_turn, mut kit) = demo_app("send-coins-confirm", "ru");
    opening_frame(&mut kit, "send-coins-confirm");
    dialog_at(&mut kit, SMALLEST);
    kit.run_steps(4);
    assert!(seen(&kit).scrolled.is_some(), "nothing scrolls");
    let (top, bottom) = margins(&kit);
    let near = |m: f32| (m - crate::components::MARGIN_SCROLL).abs() <= 1.5;
    assert!(
        near(top) && near(bottom),
        "{top} above, {bottom} below: {:?}",
        seen(&kit)
    );
}

/// The designer (review): a dialog that fits whole may come as close as 4 to the
/// window and does not scroll: the ordinary card at 1024×768 in ru is as before.
#[test]
fn a_dialog_that_fits_may_come_4_from_the_window() {
    let (_turn, mut kit) = demo_app("activity-card-self", "ru");
    let copy_txid = crate::i18n::spoken("Copy txid");
    wait_for(&mut kit, "«Copy txid»", |kit| {
        kit.query_by_role_and_label(Role::Button, &copy_txid)
            .is_some()
    });
    kit.run_steps(8);
    assert!(seen(&kit).scrolled.is_none(), "it scrolls");
    let (top, bottom) = margins(&kit);
    let fit = crate::components::MARGIN_FIT;
    assert!(
        top >= fit - 0.5 && bottom >= fit - 0.5,
        "{top} above, {bottom} below"
    );
    assert!(
        top.min(bottom) < crate::components::MARGIN_SCROLL,
        "it would have fitted within 16 anyway: {top}, {bottom}"
    );
}

/// The designer: a new opening shows the middle from its top, even when the focus
/// starts in a field further down (rule b′). App Connect's request shows whose request it is
/// first, its limit field focused below.
#[test]
fn a_new_opening_shows_the_middle_from_its_top() {
    let (_turn, mut kit) = demo_app("connect", "en");
    kit.set_size(egui::vec2(SMALLEST[0], SMALLEST[1]));
    wait_for(&mut kit, "the app's request", |kit| {
        dialog_seen(&kit.ctx).is_some()
    });
    kit.run_steps(20);
    let dialog = seen(&kit);
    assert!(dialog.scrolled.is_some(), "nothing scrolls");
    assert!(focused(&kit).is_some(), "no focus on opening");
    assert_eq!(dialog.offset, 0.0, "the middle moved to the focus");
}

/// Screens review, P3 1 (a guard for): in Arabic a field in the scrolling
/// middle of a dialog keeps its Latin text left to right in its place, the cursor after the
/// last letter. The RTL mirror keeps a field only when the clip egui painted it with is the one
/// `rtl::text_edit` reckons, to the last bit: an egui that rounds it otherwise would mirror the
/// field — the cursor would jump to the text's first letter.
#[test]
fn a_field_in_a_scrolling_middle_keeps_its_text_left_to_right_in_arabic() {
    const TYPED: &str = "yXk3Tq9mD8";
    let (_turn, mut kit) = demo_app("edit-profile", "ar");
    opening_frame(&mut kit, "edit-profile");
    dialog_at(&mut kit, SMALLEST);
    let view = seen(&kit).scrolled.expect("the middle scrolls");
    let field = in_dialog(&kit, Role::TextInput)
        .into_iter()
        .find(|r| view.contains_rect(*r))
        .expect("a field in the middle");
    kit.query_all_by_role(Role::TextInput)
        .find(|n| n.rect() == field)
        .expect("the field's node")
        .click();
    kit.run_steps(2);
    kit.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::A);
    kit.run_steps(1);
    kit.query_all_by_role(Role::TextInput)
        .find(|n| n.rect() == field)
        .expect("the field's node")
        .type_text(TYPED);
    kit.run_steps(3);
    assert!(seen(&kit).scrolled.is_some(), "still scrolling");
    let mut text = None;
    let mut cursors = Vec::new();
    fn walk(
        s: &egui::Shape,
        text: &mut Option<egui::Rect>,
        cursors: &mut Vec<f32>,
        field: egui::Rect,
    ) {
        match s {
            egui::Shape::Text(t) if t.galley.job.text == TYPED => {
                *text = Some(t.visual_bounding_rect())
            }
            egui::Shape::LineSegment { points: [a, b], .. }
                if a.x == b.x && b.y - a.y > 8.0 && field.contains(*a) =>
            {
                cursors.push(a.x)
            }
            egui::Shape::Vec(v) => v.iter().for_each(|s| walk(s, text, cursors, field)),
            _ => {}
        }
    }
    for c in &kit.output().shapes {
        walk(&c.shape, &mut text, &mut cursors, field.expand(2.0));
    }
    let text = text.expect("the typed text painted");
    assert!(
        field.expand(1.0).contains_rect(text),
        "the text {text:?} in its field {field:?}"
    );
    let cursor = cursors.first().copied().expect("the cursor");
    assert!(
        (cursor - text.max.x).abs() < 4.0,
        "the cursor at {cursor} after the last letter ({text:?}), not reflected to the first"
    );
}

/// (QA in the real app at 800×440, dev b2365055): the identity top-up with «0,01»
/// typed and the payment's last look, the password asked, in Russian and in English. In the one
/// scroll their buttons were drawn in it, under its end (606–647 here, 663–704 in the real app),
/// and the real app's wheel never brought them up. Now the footer is pinned: every button is in
/// the window as the dialog opens, and still after the wheel has gone over it.
#[test]
fn the_wheel_brings_every_button_of_a_low_dialog_into_sight() {
    for lang in ["ru", "en"] {
        for preset in ["top-up", "send-confirm", "send-confirm-tall"] {
            let (_turn, mut kit) = demo_app(preset, lang);
            opening_frame(&mut kit, preset);
            if preset == "top-up" {
                kit.state_mut()
                    .identity
                    .top_up
                    .as_mut()
                    .expect("the top-up form")
                    .amount = "0,01".into();
            }
            dialog_at(&mut kit, SMALLEST);
            // The core's answer to what was typed (the fee) comes and is drawn.
            for _ in 0..20 {
                dialog_at(&mut kit, SMALLEST);
            }
            // As it opens: the footer pinned in the window, nothing to scroll for.
            let wrong = kept(&kit);
            assert!(wrong.is_empty(), "{preset} {lang}, unscrolled: {wrong:?}");
            let centre = seen(&kit).rect.center();
            for _ in 0..30 {
                kit.hover_at(centre);
                kit.event(egui::Event::MouseWheel {
                    unit: egui::MouseWheelUnit::Point,
                    delta: egui::vec2(0.0, -120.0),
                    phase: egui::TouchPhase::Move,
                    modifiers: Default::default(),
                });
                dialog_at(&mut kit, SMALLEST);
            }
            let window = window(&kit);
            let dialog = seen(&kit);
            let footer = dialog.footer.expect("a footer");
            let buttons = footer_buttons(&kit, footer);
            // The footer is pinned under the scroll: in the dialog, in the window.
            let shows = dialog.rect.intersect(window);
            let out: Vec<_> = buttons
                .iter()
                .filter(|b| !shows.contains_rect(b.shrink(0.5)))
                .collect();
            assert!(
                !buttons.is_empty() && out.is_empty(),
                "{preset} {lang}: one scroll {}, buttons {buttons:?} out of {shows:?}: {out:?}; dialog {:?}",
                dialog.one_scroll,
                dialog.rect
            );
        }
    }
}

/// The architect: a footer that has grown — a wrong password and the lines before a
/// pause («attempts left», «the next pause is …», 2–3 lines in de and ru), or the pause's plate —
/// never pushes the buttons out of the window: the one scroll gives way down to
/// [`crate::components::MIN_SCROLL`]. The top-up with «0,01» and the payment, at 800×440.
#[test]
fn a_grown_footer_keeps_its_buttons_and_password_in_the_window() {
    // (wrong tries, a pause running, «Wrong password» under the field, a send's error)
    const CASES: [(u32, bool, bool, bool); 4] = [
        (4, false, true, false),
        (6, false, true, false),
        (6, true, false, false),
        (6, false, true, true),
    ];
    for lang in ["ru", "de"] {
        for preset in ["top-up", "send-confirm-tall"] {
            for (tries, paused, wrong, failed) in CASES {
                let (_turn, mut kit) = demo_app(preset, lang);
                opening_frame(&mut kit, preset);
                if preset == "top-up" {
                    kit.state_mut()
                        .identity
                        .top_up
                        .as_mut()
                        .expect("the top-up form")
                        .amount = "0,01".into();
                }
                kit.set_size(egui::vec2(SMALLEST[0], SMALLEST[1]));
                let until = chrono::Local::now().timestamp() + 45;
                show_edited(
                    &mut kit,
                    6,
                    "the grown footer",
                    |app| {
                        if let Some(s) = app.snapshot.as_mut() {
                            for w in s.wallets.iter_mut().filter(|w| w.open) {
                                w.wrong_tries = tries;
                                w.wait_until = paused.then_some(until);
                            }
                            if let Some(w) = s.wallet.as_mut() {
                                w.password_each_send = true;
                            }
                        }
                        if wrong {
                            app.identity.top_up_flow.password.on_wrong();
                            app.send.password_wrong = true;
                        }
                        if failed {
                            app.send.result = Some(Err(evolite_api::CoreError::Failed(
                                "the network refused the transaction: a long reason the core                                  gave, as it gave it"
                                    .into(),
                            )));
                        }
                    },
                    |kit| dialog_seen(&kit.ctx).is_some(),
                );
                let window = window(&kit);
                let dialog = seen(&kit);
                let case =
                    format!("{preset} {lang}, {tries} tries, paused {paused}, failed {failed}");
                let buttons = dialog
                    .footer
                    .map(|f| footer_buttons(&kit, f))
                    .unwrap_or_default();
                assert!(!buttons.is_empty(), "{case}: no button in the footer");
                for b in &buttons {
                    assert!(
                        window.contains_rect(b.shrink(0.5)),
                        "{case}: a button {b:?} out of {window:?}"
                    );
                }
                for field in passwords(&kit) {
                    assert!(
                        window.contains_rect(field),
                        "{case}: the password {field:?} out of {window:?}"
                    );
                }
                // The whole dialog — its 24 of padding under the buttons — keeps its margin from
                // the window's edge (r4: at a floor of 96 it went 24 past it).
                let frame_bottom = dialog.rect.bottom() + 24.0;
                assert!(
                    frame_bottom <= window.bottom() - crate::components::MARGIN_SCROLL + 1.0,
                    "{case}: the dialog ends at {frame_bottom}, the window at {}",
                    window.bottom()
                );
                let wrong = kept(&kit);
                assert!(wrong.is_empty(), "{case}: {wrong:?}");
            }
        }
    }
}

/// The dialog drawn in the frame just run, if any: its record from this frame, not the last.
pub(super) fn drawn_now(kit: &mut Kit) -> Option<DialogSeen> {
    let before = dialog_seen(&kit.ctx).map(|d| d.pass);
    kit.run_steps(1);
    dialog_seen(&kit.ctx).filter(|d| Some(d.pass) != before)
}

// ListCoins is read-only. The demo's single FIFO worker answers it only after publishing
// all previous commands' replies and snapshots. Send increments its counter before asking
// (first ask 1); Receive starts above 1 << 48. Neither sends ask 0. Only our scoped reply
// is consumed; all other events continue through the ordinary application's event handler.
const CHECKPOINT_ASK: u64 = 0;

#[derive(Clone, Copy, Default)]
struct Checkpoint {
    acknowledged: bool,
    saw_other_event: bool,
}

std::thread_local! {
    static CHECKPOINT: std::cell::Cell<Option<Checkpoint>> = const { std::cell::Cell::new(None) };
}

pub(in crate::app) fn observe_dialog_checkpoint(event: &evolite_api::Event) -> bool {
    let Some(mut progress) = CHECKPOINT.get() else {
        return false;
    };
    let marker = matches!(
        event,
        evolite_api::Event::Coins {
            ask: CHECKPOINT_ASK,
            ..
        }
    );
    progress.acknowledged |= marker;
    progress.saw_other_event |= !marker;
    CHECKPOINT.set(Some(progress));
    marker
}

/// Wait for replies to commands from the previous frame, rendering the replies normally.
/// Returns true when that frame had already taken all real events.
pub(super) fn finish_commands(kit: &mut Kit) -> bool {
    CHECKPOINT.set(Some(Checkpoint::default()));
    kit.state().core.send(evolite_api::Command::ListCoins {
        ask: CHECKPOINT_ASK,
    });
    // Give the core a turn, then render the common immediate reply. A slower reply
    // still goes through the normal bounded wait for this exact marker.
    kit.state()
        .core
        .wait_for_event(std::time::Duration::from_millis(1));
    kit.step();
    wait_for(kit, "the demo's startup command checkpoint", |_| {
        CHECKPOINT.get().is_some_and(|p| p.acknowledged)
    });
    !CHECKPOINT
        .take()
        .expect("active checkpoint")
        .saw_other_event
}

/// Only audited preset/dialog pairs may bypass timed observation. Their form is already open
/// and its outstanding lookup or write (if any) must have finished. Unknown presets retain the
/// full observation window even when they happen to render the same kind of dialog.
pub(super) fn known_open_form(app: &App, preset: &str, dialog: &str) -> bool {
    match (preset, dialog) {
        (
            "activity-card"
            | "activity-card-self"
            | "activity-card-received"
            | "activity-card-name"
            | "activity-card-withdrawal-waiting"
            | "activity-card-withdrawal-paid"
            | "activity-card-payout"
            | "activity-card-lock-not-added"
            | "activity-card-shield"
            | "activity-card-old"
            | "activity-card-pool-sent"
            | "activity-card-pool-received"
            | "activity-card-top-up"
            | "activity-card-lock-used"
            | "activity-card-lock-partly"
            | "activity-card-lock-not-received"
            | "activity-card-lock-unknown"
            | "activity-card-long-title"
            | "activity-card-note"
            | "activity-card-add-note"
            | "activity-card-note-edit"
            | "activity-card-note-error"
            | "activity-card-tax-transfer"
            | "activity-card-tax-received"
            | "activity-card-tax-error"
            | "activity-mixing-card"
            | "activity-card-fiat"
            | "activity-card-fiat-old",
            "activity-card",
        ) => true,
        (
            "coins-manual"
            | "coins-auto"
            | "coins-not-enough"
            | "coins-spent"
            | "coins-mixed"
            | "coins-mixed-refused"
            | "coins-many",
            "send-coins",
        ) => app.send.coins.dialog && app.send.coins.coins.is_some(),
        (
            "send-confirm-note" | "send-confirm" | "send-confirm-link" | "address-confirm"
            | "send-fiat-confirm" | "send-coins-confirm" | "send-lookalike" | "send-confirm-tall",
            "send-confirm",
        ) => app.send.confirming && app.send.signing.is_none() && app.send.waiting == 0,
        ("send-many-confirm", "send-many-confirm") => {
            app.send.confirming && app.send.signing.is_none() && app.send.waiting == 0
        }
        (
            "receive-earlier-all" | "receive-earlier-search" | "receive-earlier-none",
            "receive-earlier",
        ) => app.receive.earlier.is_some(),
        (
            "tokens-send"
            | "tokens-review"
            | "tokens-send-address"
            | "tokens-send-more"
            | "tokens-send-credits"
            | "tokens-send-unknown",
            "token-send",
        ) => app
            .tokens
            .sending
            .as_ref()
            .is_some_and(|s| s.checking.is_none() && !s.flow.waiting()),
        (
            "tokens-add" | "tokens-add-one" | "tokens-add-many" | "tokens-add-none"
            | "tokens-add-hidden",
            "token-add",
        ) => app
            .tokens
            .adding
            .as_ref()
            .is_some_and(|s| s.query.is_empty() || s.answered()),
        (
            "tokens-names" | "tokens-mint" | "tokens-burn" | "tokens-destroy" | "tokens-suspend"
            | "tokens-price" | "tokens-setting",
            "token-issuer",
        ) => app
            .tokens
            .issuer
            .as_ref()
            .is_some_and(|f| !f.flow.waiting()),
        ("tokens-claim" | "tokens-claim-unknown", "token-claim") => app
            .tokens
            .claiming
            .as_ref()
            .is_some_and(|f| !f.flow.waiting()),
        ("tokens-buy" | "tokens-buy-changed", "token-buy") => app
            .tokens
            .buying
            .as_ref()
            .is_some_and(|f| !f.flow.waiting() && f.pending.is_none() && !f.asked_price),
        (
            "add-name" | "add-name-contested" | "add-name-review" | "add-name-sent"
            | "add-name-fund-rose",
            "add-name",
        ) => app.identity.adding_name.as_ref().is_some_and(|f| {
            !f.flow.waiting() && !f.review_asap && (f.asked.is_empty() || f.check.is_some())
        }),
        ("edit-profile" | "edit-profile-password" | "edit-profile-imgur-page", "edit-profile") => {
            app.identity
                .editing
                .as_ref()
                .is_some_and(|f| !f.flow.waiting())
        }
        (
            "top-up" | "top-up-bad-amount" | "top-up-many-coins" | "top-up-not-final"
            | "top-up-pool",
            "top-up",
        ) => {
            app.identity
                .top_up
                .as_ref()
                .is_some_and(|f| f.signed.is_none() && !f.mixed.waiting())
                && !app.identity.top_up_flow.waiting()
        }
        ("give-up" | "give-up-close" | "give-up-confirm" | "give-up-free", "give-up") => {
            app.identity.give_up.as_ref().is_some_and(|w| {
                matches!(
                    w.step,
                    crate::screens::identity::give_up::Step::Choose { .. }
                        | crate::screens::identity::give_up::Step::ConfirmClose(_)
                ) && !w.flow.waiting()
            })
        }
        ("language", "lang-picker") => app.settings.lang_picker,
        ("wallet-rename", "rename-wallet") => app.settings.rename.is_some(),
        ("network-switch", "network-switch") => app.settings.switch_to.is_some(),
        ("nodes" | "nodes-dapi", "nodes-dialog") => app.settings.nodes.is_some(),
        ("report" | "report-letter", "report") => app.settings.report.is_some(),
        ("resync", "resync") => app.settings.resync.is_some(),
        ("change-password", "password-dialog") => app.settings.change.is_some(),
        _ => false,
    }
}

/// Missing and transient dialogs cannot prove their readiness by an empty command queue.
fn ready_for_close(kit: &mut Kit, preset: &str) -> bool {
    let Some(definition) = crate::presets::named(preset) else {
        return false;
    };
    if !matches!(definition.startup, crate::presets::Startup::Screen)
        || definition
            .data
            .is_some_and(|scenario| scenario.stall.is_some())
    {
        return false;
    }
    let Some(mut previous) = dialog_seen(&kit.ctx) else {
        return false;
    };
    if !known_open_form(kit.state(), preset, &previous.name) {
        return false;
    }
    // A reply can cause a second command during rendering. Require two complete, quiet
    // command boundaries after the resize, each with a fresh matching dialog and geometry.
    let mut consecutive = 0;
    for _ in 0..6 {
        let quiet = finish_commands(kit);
        let Some(now) = drawn_now(kit) else {
            return false;
        };
        if now.id != previous.id || !known_open_form(kit.state(), preset, &now.name) {
            return false;
        }
        if quiet && now.rect == previous.rect && now.footer == previous.footer {
            consecutive += 1;
            if consecutive == 2 {
                return true;
            }
        } else {
            consecutive = 0;
        }
        previous = now;
    }
    false
}

/// Prepare a known fixture at its opening size. Callers independently exercise the later
/// resize, scroll or form edit; a transient or unrecognized opening keeps its quiet window.
pub(super) fn opening_frame(kit: &mut Kit, preset: &str) {
    if !ready_for_close(kit, preset) {
        settle(kit);
    }
}

/// Confirm the current header (or the absence of a dialog in an audited passive
/// fixture) behind two FIFO boundaries. A missing or moving control in a form
/// retains the old observation and its ordinary missing-cross diagnostic.
fn stable_close_target(kit: &mut Kit, current: &dyn Fn(&Kit) -> bool, empty: bool) -> bool {
    let mut previous = None;
    for _ in 0..4 {
        let clean = finish_commands(kit);
        let target = match dialog_seen(&kit.ctx) {
            Some(dialog) if !empty => {
                let Some(cross) = close_control(kit, &dialog) else {
                    return false;
                };
                Some((dialog.id, dialog.rect, cross))
            }
            None if empty => None,
            _ => return false,
        };
        if clean && current(kit) {
            if previous == Some(target) {
                return true;
            }
            previous = Some(target);
        } else {
            previous = None;
        }
    }
    false
}

fn close_control(kit: &Kit, dialog: &DialogSeen) -> Option<egui::Rect> {
    let frame = dialog.rect.expand(32.0);
    kit.query_all_by_role_and_label(Role::Button, "Close")
        .chain(kit.query_all_by_role_and_label(Role::Button, "Hide"))
        .map(|n| n.rect())
        .filter(|r| frame.contains_rect(*r) && r.top() < frame.top() + 72.0)
        .max_by(|a, b| a.right().total_cmp(&b.right()))
}

/// Positive and empty openings use the fixture's declared result and modal state.
/// Unknown stages, pending animations and unexpected dialogs keep the timed observation.
fn close_frame(kit: &mut Kit, preset: &str, size: egui::Vec2) -> bool {
    if matches!(preset, "connect-limits" | "connect-renew") {
        let request = kit.state().requests.open.as_ref().map(|r| r.id);
        let current = |k: &Kit| {
            k.ctx.content_rect().size() == size
                && k.state().screen == crate::screens::Screen::Apps
                && super::smallest_window::connect_delivered(k.state(), preset, request)
                && dialog_seen(&k.ctx).is_some_and(|d| d.name == "app-connect-v2")
        };
        if stable_close_target(kit, &current, false) {
            return true;
        }
    }
    // The passive progress indicators repaint without opening a window. The
    // source must confirm the seeded stage and absence of an actual operation.
    // The contact form similarly requires its declared completed contact read.
    let passive = matches!(
        preset,
        "tokens-first-count" | "overview-syncing" | "send-syncing"
    );
    if preset == "add-contact" || passive {
        return super::smallest_window::checked_opening(kit, preset, size, settle, |k, current| {
            stable_close_target(k, current, passive)
        });
    }
    if ready_for_close(kit, preset) {
        return true;
    }
    super::smallest_window::opening_layout(kit, preset, size, None, settle)
}

/// (The customer, dev 284687bf): in a large window the coin picker's «×» did not answer
/// clicks. Every dialog a preset opens, at 1440 × 900 and 1920 × 1080: a click on its own
/// «Close» closes it, and so does Escape.
#[test]
fn every_dialogs_cross_and_escape_close_it_in_a_large_window() {
    let mut wrong = Vec::new();
    let inventory = std::env::var_os("EVOLITE_DIALOG_INVENTORY").is_some();
    for size in [[1440.0, 900.0], [1920.0, 1080.0]] {
        for preset in NAMES {
            if matches!(*preset, "sync" | "sync-nodes") {
                continue;
            }
            for how in ["cross", "escape"] {
                let opened = Instant::now();
                let (_turn, mut kit) = demo_app(preset, "en");
                let setup = opened.elapsed();
                let preparing = Instant::now();
                if preset.starts_with("connect") {
                    wait_for(&mut kit, "the app's request", |kit| {
                        dialog_seen(&kit.ctx).is_some()
                    });
                }
                kit.set_size(egui::vec2(size[0], size[1]));
                let ready = close_frame(&mut kit, preset, egui::vec2(size[0], size[1]));
                if inventory && ready {
                    eprintln!("dialog-ready {preset} {how} {}x{}", size[0], size[1]);
                }
                // A confirmed opening ends on a real frame at this size. dialog_seen
                // filters its record by the last completed pass. Unknown openings
                // retain the extra observation for late or transient windows.
                let dialog_to_close = if ready {
                    dialog_seen(&kit.ctx)
                } else {
                    drawn_now(&mut kit)
                };
                let prepare = preparing.elapsed();
                if inventory {
                    eprintln!(
                        "close-phase | {preset} | {how} | {}x{} | {ready} | {} | {}",
                        size[0],
                        size[1],
                        setup.as_micros(),
                        prepare.as_micros()
                    );
                }
                let pressing = Instant::now();
                let Some(dialog) = dialog_to_close else {
                    if inventory {
                        eprintln!("inventory\t{}x{}\t{preset}\t{how}\t-", size[0], size[1]);
                    }
                    continue;
                };
                let name = dialog.name.as_str();
                if inventory {
                    eprintln!(
                        "inventory\t{}x{}\t{preset}\t{how}\t{name}",
                        size[0], size[1]
                    );
                }
                match how {
                    "cross" => {
                        // The dialog's own «×» — or «Hide» in its place in a window of steps:
                        // the right-most of them on its header's line.
                        let Some(cross) = close_control(&kit, &dialog) else {
                            wrong.push(format!("{size:?} {preset} ({name}): no «×»"));
                            continue;
                        };
                        let at = cross.center();
                        kit.hover_at(at);
                        kit.run_steps(1);
                        for pressed in [true, false] {
                            kit.event(egui::Event::PointerButton {
                                pos: at,
                                button: egui::PointerButton::Primary,
                                pressed,
                                modifiers: Default::default(),
                            });
                        }
                    }
                    _ => {
                        kit.key_press(egui::Key::Escape);
                        kit.run_steps(4);
                        // A focused field takes the first Escape (it leaves the field); the
                        // second closes the dialog.
                        if drawn_now(&mut kit).is_some_and(|after| after.name == name) {
                            kit.key_press(egui::Key::Escape);
                        }
                    }
                }
                kit.run_steps(4);
                if drawn_now(&mut kit).is_some_and(|after| after.name == name) {
                    wrong.push(format!(
                        "{size:?} {preset} ({name}): {how} did not close it"
                    ));
                }
                if inventory {
                    eprintln!(
                        "close-action | {preset} | {how} | {}x{} | {}",
                        size[0],
                        size[1],
                        pressing.elapsed().as_micros()
                    );
                }
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

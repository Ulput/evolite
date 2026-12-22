//! The tests' shared helpers: finding widgets by what a screen reader hears (AccessKit), the
//! texts painted on screen, the pointer and the keyboard, and the small steps many screens take
//! (a password typed, a button pressed, the wallet shown changed). A helper two test files need
//! is written here once; [`no_helper_is_written_twice`] keeps it so.

use super::*;

/// For wallet navigation fixtures with one selected identity, the refresh triggered by
/// entering a page can replace the snapshot. Deliver frame-issued demo commands before
/// clicking and recheck the selected identity and page on the frame used by the test.
pub(super) fn selected_identity_frame(kit: &mut Kit, screen: crate::screens::Screen) {
    fn selected_wallet(k: &Kit) -> Option<&evolite_api::Wallet> {
        k.state().snapshot.as_ref()?.wallet.as_ref()
    }
    let case = format!("{screen:?} with the selected identity");
    wait_for(kit, &case, |k| {
        selected_wallet(k)
            .is_some_and(|w| !matches!(w.identity_search, evolite_api::IdentitySearch::Searching))
    });
    let id = selected_wallet(kit)
        .unwrap()
        .identity
        .as_ref()
        .expect("the fixture has a selected identity")
        .id
        .clone();
    let start = Instant::now();
    let mut consecutive = 0;
    while consecutive < 2 {
        assert!(
            start.elapsed() < PATIENCE,
            "{case}: demo commands kept changing"
        );
        if super::dialog_scroll::finish_commands(kit) {
            consecutive += 1;
        } else {
            consecutive = 0;
        }
    }
    wait_for_frame(kit, &case, |k| k.state().screen == screen);
    let w = selected_wallet(kit).unwrap();
    assert_eq!(
        w.identity_search,
        evolite_api::IdentitySearch::Done,
        "{case}"
    );
    assert_eq!(w.identity.as_ref().map(|i| &i.id), Some(&id), "{case}");
}

/// Receive accepts either a list or a refusal for its current wallet/activity/address key.
pub(super) fn receive_coin_frame(kit: &mut Kit) {
    wait_for_frame(kit, "Receive's current coin response", |k| {
        k.state().screen == crate::screens::Screen::Receive
            && k.state().receive.current_coins_answered()
    });
}

/// The words of a label as drawn: a label node whose text is exactly `words`.
pub(super) fn words<'k>(kit: &'k Kit, words: &'k str) -> egui_kittest::Node<'k> {
    kit.get(By::new().role(Role::Label).value(words))
}

/// The button a screen reader calls `name` (`components::named`).
pub(super) fn button<'k>(kit: &'k Kit, name: &'k str) -> egui_kittest::Node<'k> {
    kit.get_by_role_and_label(Role::Button, name)
}

/// Whether some node says `text`: as its name or as a label's words.
pub(super) fn has_text(kit: &Kit, text: &str) -> bool {
    kit.query_all_by(|n| n.label().as_deref() == Some(text) || n.value().as_deref() == Some(text))
        .next()
        .is_some()
}

/// The texts painted this frame, nested shapes included: what is on screen, tree or not
/// (: secret words are painted, not put in the tree).
pub(super) fn painted_texts(kit: &Kit) -> Vec<String> {
    fn walk(shape: &egui::Shape, out: &mut Vec<String>) {
        match shape {
            egui::Shape::Text(t) => out.push(t.galley.text().to_owned()),
            egui::Shape::Vec(v) => v.iter().for_each(|s| walk(s, out)),
            _ => {}
        }
    }
    let mut out = Vec::new();
    for c in &kit.output().shapes {
        walk(&c.shape, &mut out);
    }
    out
}

/// Whether `part` is painted on screen this frame.
pub(super) fn painted_has(kit: &Kit, part: &str) -> bool {
    painted_texts(kit).iter().any(|t| says(t, part))
}

/// Whether `text` holds `part` as written, or with its no-break spaces read as plain ones:
/// they keep a part on one line (W9's tiles), the words are the same. A test that asks for the
/// no-break space itself («Evo\u{a0}Coffee») still finds it.
pub(super) fn says(text: &str, part: &str) -> bool {
    text.contains(part) || (text.contains('\u{a0}') && text.replace('\u{a0}', " ").contains(part))
}

/// Whether some node says `part` within its words.
pub(super) fn has_words(kit: &Kit, part: &str) -> bool {
    kit.query_all_by(|n| {
        n.label().is_some_and(|l| says(&l, part)) || n.value().is_some_and(|v| says(&v, part))
    })
    .next()
    .is_some()
}

/// The boxes of the nodes inside the open dialog that say `part` within their words.
pub(super) fn dialog_say_rects(kit: &Kit, part: &str) -> Vec<egui::Rect> {
    let Some(dialog) = crate::components::dialog_seen(&kit.ctx) else {
        return Vec::new();
    };
    kit.query_all_by(|n| {
        let says_it =
            n.label().is_some_and(|l| says(&l, part)) || n.value().is_some_and(|v| says(&v, part));
        if !says_it {
            return false;
        }
        let mut parent = n.parent();
        while let Some(ancestor) = parent {
            if dialog.nodes.contains(&ancestor.locate().0.0) {
                return true;
            }
            parent = ancestor.parent();
        }
        false
    })
    .map(|n| n.rect())
    .collect()
}

/// Whether some node inside the open dialog says `part` within its words.
pub(super) fn dialog_has_words(kit: &Kit, part: &str) -> bool {
    !dialog_say_rects(kit, part).is_empty()
}

/// Whether some node's name or label value holds `text` as written (no-break spaces are not
/// read as plain ones: [`has_words`] does that).
pub(super) fn shows(kit: &Kit, text: &str) -> bool {
    kit.query_all_by(|n| {
        n.label().is_some_and(|l| l.contains(text)) || n.value().is_some_and(|v| v.contains(text))
    })
    .next()
    .is_some()
}

/// Every name in the tree, in its order.
pub(super) fn node_names(kit: &Kit) -> Vec<String> {
    kit.query_all_by(|n| n.label().is_some())
        .filter_map(|n| n.accesskit_node().label())
        .collect()
}

/// A click on the words of the widget named `name`, not on its centre or its icon: the label
/// inside it. A row clicked through `a11y::row_click` has its words
/// beside it in the tree, not inside: then they are the label that says the same.
pub(super) fn click_words_of(kit: &mut Kit, name: &str) {
    let is_label = |n: &egui_kittest::Node<'_>| n.accesskit_node().role() == Role::Label;
    let label = kit
        .query_all_by_label(name)
        .find_map(|node| {
            if is_label(&node) {
                Some(node)
            } else {
                node.children_recursive().find(is_label)
            }
        })
        .unwrap_or_else(|| panic!("«{name}» has no words of its own"));
    label.click();
    kit.run_steps(2);
}

/// How many buttons are named `name`.
pub(super) fn buttons(kit: &Kit, name: &str) -> usize {
    kit.query_all_by_role(Role::Button)
        .filter(|n| n.accesskit_node().label().as_deref() == Some(name))
        .count()
}

/// Whether the last button named `name` is drawn and takes a click.
pub(super) fn enabled(kit: &Kit, name: &str) -> bool {
    kit.query_all_by_role_and_label(Role::Button, name)
        .last()
        .is_some_and(|b| !b.accesskit_node().is_disabled())
}

/// Whether the button called `name` is drawn, and on.
pub(super) fn on(kit: &Kit, name: &str) -> Option<bool> {
    kit.query_all_by_role(Role::Button)
        .find(|b| b.accesskit_node().label().as_deref() == Some(name))
        .map(|b| !b.accesskit_node().is_disabled())
}

/// Whether «Check and send» takes a click.
pub(super) fn ready(kit: &Kit) -> bool {
    !button(kit, "Check and send").accesskit_node().is_disabled()
}

/// Whether the page has a link back to `place` («Back: {place}»).
pub(super) fn link_to(kit: &Kit, place: &str) -> bool {
    kit.query_by_role_and_label(Role::Link, &format!("Back: {place}"))
        .is_some()
}

/// Brings the button named `name` into the window, then clicks it with the pointer: the window
/// scrolls at the kit's size, and a button under its edge would not be hit.
pub(super) fn press(kit: &mut Kit, name: &str) {
    button(kit, name).scroll_to_me();
    kit.run_steps(3);
    button(kit, name).click();
}

/// A real click (pointer events) at `at`, then `frames` frames.
pub(super) fn click_at(kit: &mut Kit, at: egui::Pos2, frames: usize) {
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
    kit.run_steps(frames);
}

/// Types `password` into the first password field, clicked first.
pub(super) fn type_password(kit: &mut Kit, password: &str) {
    kit.query_all_by_role(Role::PasswordInput)
        .next()
        .expect("the password field")
        .click();
    kit.run_steps(2);
    kit.query_all_by_role(Role::PasswordInput)
        .next()
        .expect("the password field")
        .type_text(password);
    kit.run_steps(2);
}

/// Empties the text field named `label` (up to 12 characters) and types `text` into it.
pub(super) fn retype(kit: &mut Kit, label: &str, text: &str) {
    kit.get_by_role_and_label(Role::TextInput, label).click();
    kit.run_steps(2);
    for _ in 0..12 {
        kit.key_press(egui::Key::Backspace);
    }
    kit.get_by_role_and_label(Role::TextInput, label)
        .type_text(text);
    kit.run_steps(2);
}

/// The demo password typed and the window's main button `label` pressed once it is on.
pub(super) fn sign(kit: &mut Kit, label: &str) {
    // A tall window scrolls at the kit's size: the field brought into view, or the click
    // misses it and the password is never typed.
    kit.get_by_role(Role::PasswordInput).scroll_to_me();
    kit.run_steps(3);
    kit.get_by_role(Role::PasswordInput).click();
    kit.run_steps(2);
    kit.get_by_role(Role::PasswordInput).type_text("demo");
    kit.run_steps(2);
    wait_for(kit, "the button", |kit| {
        !button(kit, label).accesskit_node().is_disabled()
    });
    button(kit, label).click();
}

/// Types `password` into the open dialog's password field and presses its main button `act`.
pub(super) fn confirm(kit: &mut Kit, password: &str, act: &str) {
    // The button pressed before (a warning's) may be gone: the field is clicked, as a person
    // does.
    kit.get_by_role(Role::PasswordInput).click();
    kit.run_steps(2);
    kit.get_by_role(Role::PasswordInput).type_text(password);
    kit.run_steps(3);
    button(kit, act).click();
    kit.run_steps(2);
}

/// Whether «Sign and send» went: the form waits for the core's answer, or has it.
pub(super) fn sent(kit: &Kit) -> bool {
    let send = &kit.state().send;
    send.waiting > 0 || send.result.is_some()
}

/// Advanced mode on, in the app and in the core, once the core has it.
pub(super) fn advanced_on(kit: &mut Kit) {
    kit.state_mut().settings.set("advanced", true);
    kit.state()
        .core
        .send(evolite_api::Command::AdvancedFeatures { on: true });
    wait_for(kit, "the switch in the core", |kit| {
        kit.state()
            .snapshot
            .as_ref()
            .is_some_and(|s| s.advanced_features)
    });
}

/// The wallet the app shows, as it is now.
pub(super) fn wallet_of(kit: &Kit) -> evolite_api::Wallet {
    kit.state()
        .snapshot
        .as_ref()
        .and_then(|s| s.wallet.clone())
        .expect("a wallet")
}

/// The snapshot's wallet, to change.
pub(super) fn wallet(s: &mut evolite_api::Snapshot) -> &mut evolite_api::Wallet {
    s.wallet.as_mut().expect("a wallet")
}

/// Changes the shown snapshot with `change` and draws until `seen` holds on the same frame: the
/// demo core's own snapshots may come first and put theirs back.
pub(super) fn shown_with(
    kit: &mut Kit,
    change: impl Fn(&mut evolite_api::Snapshot),
    what: &str,
    seen: impl Fn(&Kit) -> bool,
) {
    show_edited(
        kit,
        1,
        what,
        |app| {
            if let Some(s) = app.snapshot.as_mut() {
                change(s);
            }
        },
        seen,
    );
}

/// Changes the wallet the app shows, and draws, three frames in a row: a snapshot of the demo
/// core in between would undo it.
pub(super) fn with_wallet(kit: &mut Kit, change: impl Fn(&mut evolite_api::Wallet)) {
    show_wallet_edited(kit, 3, "the wallet changed", change, |_| true);
}

/// The space between two widgets' rectangles, across or down, whichever they are apart in.
pub(super) fn gap(a: egui::Rect, b: egui::Rect) -> f32 {
    [
        b.left() - a.right(),
        a.left() - b.right(),
        b.top() - a.bottom(),
        a.top() - b.bottom(),
    ]
    .into_iter()
    .fold(f32::MIN, f32::max)
}

/// Whether the focus ring (`focus::FocusRing`) is drawn around `rect` in the last frame.
pub(super) fn ring_around(kit: &Kit, rect: egui::Rect) -> bool {
    let ring = rect.expand(2.0);
    kit.output().shapes.iter().any(|c| {
        matches!(&c.shape, egui::Shape::Rect(r)
            if r.stroke.width == 2.0
                && (r.rect.min - ring.min).length() < 0.5
                && (r.rect.max - ring.max).length() < 0.5)
    })
}

/// The focused descendant in the current AccessKit tree. The consumer maintains this
/// index whenever a frame is applied, including when a node disappears or loses its label.
pub(super) fn focused_node(kit: &Kit) -> Option<egui_kittest::Node<'_>> {
    let root = kit.root();
    let tree_root = root.accesskit_node();
    let node = tree_root.tree_state.focus()?;
    (node.id() != tree_root.id()).then(|| root.new_related(node))
}

/// The keyboard focus: `None` when no widget has it, else the AccessKit name of the one that
/// has it (empty for a nameless widget).
pub(super) fn focused(kit: &Kit) -> Option<String> {
    kit.ctx.memory(|m| m.focused())?;
    Some(
        focused_node(kit)
            .and_then(|n| n.accesskit_node().label())
            .unwrap_or_default(),
    )
}

/// One press of Tab (Shift+Tab with `back`) and the frames it takes.
pub(super) fn tab(kit: &mut Kit, back: bool) {
    if back {
        kit.key_press_modifiers(egui::Modifiers::SHIFT, Key::Tab);
    } else {
        kit.key_press(Key::Tab);
    }
    kit.run_steps(2);
}

/// Presses Tab until the focus is on a widget whose name starts with `name` (at most 80 times).
pub(super) fn tab_to(kit: &mut Kit, name: &str) {
    for _ in 0..80 {
        if focused(kit).is_some_and(|f| f.starts_with(name)) {
            return;
        }
        tab(kit, false);
    }
    panic!("Tab never reached «{name}»");
}

/// Enter, and the frames it takes.
pub(super) fn enter(kit: &mut Kit) {
    kit.key_press(Key::Enter);
    kit.run_steps(2);
}

/// The top-level functions of one test file: a line that starts at its first column with `fn `
/// (or `pub fn `, `pub(super) fn `, `pub(crate) fn `). Nested functions are indented and not
/// counted. A test (`#[test]` on its own line, at the first column, before the function, with
/// other attributes between them allowed) is not a helper: two files may have tests of the same
/// name, and a file's own tests cannot clash.
fn helpers_in(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut test_next = false;
    for line in text.lines() {
        let line = line.trim_end();
        if line == "#[test]" {
            test_next = true;
            continue;
        }
        let Some(rest) = ["fn ", "pub fn ", "pub(super) fn ", "pub(crate) fn "]
            .iter()
            .find_map(|start| line.strip_prefix(start))
        else {
            continue;
        };
        if !std::mem::take(&mut test_next) {
            let name: String = rest
                .chars()
                .take_while(|c| c.is_alphanumeric() || *c == '_')
                .collect();
            out.push(name);
        }
    }
    out
}

/// A helper is written once: a top-level function (not a test) of the same name in two files of
/// this folder fails here, with its files. One that both need goes into this file; two that do
/// different things get names that say what each does.
#[test]
fn no_helper_is_written_twice() {
    let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/src/app/ui_tests");
    let mut seen: std::collections::BTreeMap<String, Vec<String>> = Default::default();
    let mut files: Vec<_> = std::fs::read_dir(dir)
        .expect("the tests' folder")
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "rs"))
        .collect();
    files.sort();
    assert!(files.len() > 2, "the tests' files: {files:?}");
    for path in files {
        let text = std::fs::read_to_string(&path).expect("a test file");
        let file = path.file_name().unwrap().to_string_lossy().into_owned();
        for name in helpers_in(&text) {
            let in_files = seen.entry(name).or_default();
            if !in_files.contains(&file) {
                in_files.push(file.clone());
            }
        }
    }
    assert!(
        seen.contains_key("wait_for") && seen.contains_key("shows"),
        "the helpers are read"
    );
    let twice: Vec<_> = seen.iter().filter(|(_, files)| files.len() > 1).collect();
    assert!(
        twice.is_empty(),
        "a helper written in two files — one shared in kit.rs, or names that differ: {twice:?}"
    );
}

/// The rule's own cases: a test is skipped with attributes between it and `#[test]`, a nested
/// function is not counted, a helper after a test is.
#[test]
fn helpers_in_skips_tests_and_nested_functions() {
    let text = "#[test]\n#[ignore = \"slow\"]\nfn a_test() {\n    fn walk() {}\n}\n\n\
                pub(super) fn shared() {}\nfn local() {}\r\n";
    assert_eq!(helpers_in(text), ["shared", "local"]);
}

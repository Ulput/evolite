//! FEAT-0053 on the demo core: «Receive» › «Earlier addresses» — five in the tile and «Show
//! all (n)» (UC-1), the whole list 20 at a time (UC-2), the search (UC-3), a click that copies
//! (UC-4), and never an address of the CoinJoin account (R-1). The presets add 37 earlier
//! addresses, 4 of them CoinJoin ones (`--screen receive-earlier…`).

use super::super::dev::{EARLIER_COINJOIN, EARLIER_SHOWN, earlier_address};
use super::*;

fn names(kit: &Kit) -> Vec<String> {
    kit.query_all_by(|n| n.label().is_some())
        .filter_map(|n| n.accesskit_node().label())
        .collect()
}

/// The earlier addresses as the screen lists them, newest first: from the app's own snapshot.
fn listed(kit: &Kit) -> Vec<String> {
    let snap = kit.state().snapshot.as_ref().expect("a snapshot");
    let w = snap.wallet.as_ref().expect("the wallet");
    crate::screens::receive::past_addresses(&w.activity, &w.core_address)
        .into_iter()
        .map(|p| p.address)
        .collect()
}

/// Whether an action named `name` is drawn (a text action is a button with a label of its words).
fn shown(kit: &Kit, name: &str) -> bool {
    kit.query_all_by_label(name).next().is_some()
}

/// Brings the button named `name` into the window, then clicks it with the pointer: the tile is
/// under the window's edge, «Show more» at the end of a list that scrolls.
fn press(kit: &mut Kit, name: &str) {
    button(kit, name).scroll_to_me();
    kit.run_steps(3);
    button(kit, name).click();
}

/// The row of the dialog's list named with `address`: the last drawn (the tile is under it).
fn dialog_row<'k>(kit: &'k Kit, address: &'k str) -> egui_kittest::Node<'k> {
    kit.query_all_by(move |n| {
        n.role() == Role::Button && n.label().is_some_and(|l| l.contains(address))
    })
    .last()
    .expect("the row in the list")
}

/// Whether a row named with `address` is drawn.
fn row_of(kit: &Kit, address: &str) -> bool {
    names(kit).iter().any(|n| n.contains(address))
}

fn coinjoin_seen(kit: &Kit) -> Vec<String> {
    EARLIER_COINJOIN
        .iter()
        .map(|n| earlier_address(*n))
        .filter(|a| row_of(kit, a))
        .collect()
}

/// AC-A1, UC-1: the tile shows the latest five and «Show all (33)» — 37 received at, the 4
/// CoinJoin ones left out; none of those in the tile or the list. Mutant: CoinJoin addresses
/// not left out → «Show all (37)», red.
#[test]
fn the_tile_shows_five_and_counts_all_but_the_coinjoin_ones() {
    let (_turn, mut kit) = demo_app("receive-earlier", "en");
    wait_for(&mut kit, "«Show all (33)»", |kit| {
        shown(kit, "Show all (33)")
    });
    let all = listed(&kit);
    assert_eq!(all.len(), EARLIER_SHOWN);
    for a in &all[..5] {
        assert!(row_of(&kit, a), "the tile: {a}");
    }
    assert!(!row_of(&kit, &all[5]), "the sixth is not in the tile");
    assert_eq!(coinjoin_seen(&kit), Vec::<String>::new());
    for n in EARLIER_COINJOIN {
        assert!(!all.contains(&earlier_address(n)), "R-1: {n}");
    }
    press(&mut kit, "Show all (33)");
    wait_for(&mut kit, "the whole list", |kit| shown(kit, "Show more"));
    assert_eq!(coinjoin_seen(&kit), Vec::<String>::new());
}

/// AC-A2, UC-2: the whole list shows 20, newest first, and «Show more»; then all 33 and no
/// «Show more».
#[test]
fn the_whole_list_shows_twenty_then_the_rest() {
    let (_turn, mut kit) = demo_app("receive-earlier-all", "en");
    wait_for(&mut kit, "«Show more»", |kit| shown(kit, "Show more"));
    let all = listed(&kit);
    for a in &all[..20] {
        assert!(row_of(&kit, a), "page 1: {a}");
    }
    assert!(!row_of(&kit, &all[20]), "the 21st is on the next page");
    press(&mut kit, "Show more");
    wait_for(&mut kit, "the rest", |kit| row_of(kit, &all[32]));
    for a in &all {
        assert!(row_of(&kit, a), "all 33: {a}");
    }
    assert!(!shown(&kit, "Show more"), "nothing more");
}

/// AC-A3, UC-3: «9f2c» finds the address with that end; «XK3» the one with «xk3» in its middle
/// (the case aside); «zzzz» none — «No address matches».
#[test]
fn the_search_finds_a_part_of_an_address_anywhere() {
    let (_turn, mut kit) = demo_app("receive-earlier-search", "en");
    let end = earlier_address(2);
    assert!(end.ends_with("9f2c"));
    wait_for(&mut kit, "the address ending in 9f2c", |kit| {
        row_of(kit, &end)
    });
    let found: Vec<String> = listed(&kit)
        .into_iter()
        .filter(|a| row_of(&kit, a))
        .collect();
    // The tile behind the dialog may show it too: only what the search keeps is in the list.
    assert!(
        found
            .iter()
            .all(|a| a == &end || listed(&kit)[..5].contains(a)),
        "{found:?}"
    );

    let middle = earlier_address(5);
    assert!(middle.contains("xk3"));
    kit.state_mut().receive.earlier.as_mut().unwrap().search = " XK3 ".into();
    wait_for(&mut kit, "the address with xk3", |kit| row_of(kit, &middle));

    kit.state_mut().receive.earlier.as_mut().unwrap().search = "zzzz".into();
    wait_for(&mut kit, "«No address matches»", |kit| {
        has_text(kit, "No address matches")
    });
}

/// The preset of a search with nothing found says so at once.
#[test]
fn a_search_that_finds_nothing_says_so() {
    let (_turn, mut kit) = demo_app("receive-earlier-none", "en");
    wait_for(&mut kit, "«No address matches»", |kit| {
        has_text(kit, "No address matches")
    });
}

/// AC-A4, UC-4: a click on a row copies the whole address and says «Copied» in its place; the
/// pointer over it says that a new address is better.
#[test]
fn a_click_copies_the_whole_address_and_the_hint_says_a_new_one_is_better() {
    let (_turn, mut kit) = demo_app("receive-earlier-all", "en");
    wait_for(&mut kit, "«Show more»", |kit| shown(kit, "Show more"));
    // The sixth: in the list, not in the tile behind the dialog.
    let first = listed(&kit)[5].clone();
    dialog_row(&kit, &first).scroll_to_me();
    kit.run_steps(3);
    let row = dialog_row(&kit, &first).rect().center();
    kit.hover_at(row);
    wait_for(&mut kit, "the hint", |kit| {
        has_text(
            kit,
            "Copy. For new payments it is better to give a new address.",
        )
    });
    dialog_row(&kit, &first).click();
    let mut copied = false;
    for _ in 0..4 {
        kit.step();
        copied |= kit
            .output()
            .platform_output
            .commands
            .iter()
            .any(|c| matches!(c, egui::OutputCommand::CopyText(t) if *t == first));
    }
    assert!(copied, "the whole address copied");
    // «Copied» stands in the row's line under the address: in its name.
    wait_for(&mut kit, "«Copied»", |kit| {
        dialog_row(kit, &first)
            .accesskit_node()
            .label()
            .is_some_and(|l| l.contains("Copied"))
    });
}

/// AC-A6: at 800 × 440 in Russian each row is one line, its address shortened in the middle and
/// never under 4…4; the row's name keeps it whole.
#[test]
fn a_small_window_shortens_the_addresses_in_their_middle() {
    let (_turn, mut kit) = demo_app("receive-earlier-all", "ru");
    kit.set_size(egui::vec2(800.0, 440.0));
    let more = crate::i18n::t("Show more").into_owned();
    wait_for(&mut kit, "«Show more»", |kit| shown(kit, &more));
    let first = listed(&kit)[0].clone();
    assert!(row_of(&kit, &first), "the whole address in the row's name");
    let (head, tail) = (&first[..4], &first[first.len() - 4..]);
    let shown = painted_texts(&kit)
        .into_iter()
        .find(|t| t.contains(head) && t.contains(tail))
        .expect("the first row's address");
    assert!(!shown.contains('\n'), "one line: {shown}");
    if !shown.contains(&first) {
        let (front, back) = shown.split_once('…').expect("shortened in its middle");
        assert!(
            front.chars().count() >= 4 && back.chars().count() >= 4,
            "{shown}"
        );
        assert!(first.starts_with(front) && first.ends_with(back), "{shown}");
    }
}

/// The approved mockup (2026-11-28), E2: the window's header says how many, newest first; its
/// footer «Shown X of N», counting what the rows show — 20, then all after «Show more», and what
/// a search keeps. Mutant: the footer counting the page and not what is found — red.
#[test]
fn the_window_says_how_many_and_how_many_are_shown() {
    let (_turn, mut kit) = demo_app("receive-earlier-all", "en");
    wait_for(&mut kit, "«Show more»", |kit| shown(kit, "Show more"));
    assert!(has_words(&kit, "33 addresses · newest first"), "the header");
    assert!(has_words(&kit, "Shown 20 of 33"), "page 1");
    press(&mut kit, "Show more");
    wait_for(&mut kit, "all", |kit| has_words(kit, "Shown 33 of 33"));
    let one = listed(&kit)[0].clone();
    let tail = one[one.len() - 6..].to_string();
    kit.state_mut()
        .receive
        .earlier
        .as_mut()
        .expect("the window")
        .search = tail;
    kit.run_steps(3);
    assert!(has_words(&kit, "Shown 1 of 33"), "what the search keeps");
}

/// E3: a search that keeps none — «No address matches», the hint where the search looks, and
/// «Shown 0 of N»; the field's cross clears it, and the list is back.
#[test]
fn a_search_that_keeps_none_says_where_it_looks_and_clears() {
    let (_turn, mut kit) = demo_app("receive-earlier-none", "en");
    wait_for(&mut kit, "«No address matches»", |kit| {
        has_text(kit, "No address matches")
    });
    assert!(has_words(
        &kit,
        "We search by any part: the start, the end or the middle"
    ));
    assert!(has_words(&kit, "Shown 0 of 33"));
    button(&kit, "Clear the search").click();
    kit.run_steps(3);
    assert!(!has_text(&kit, "No address matches"), "cleared");
    assert!(has_words(&kit, "Shown 20 of 33"));
}

/// E2, E3 at 800 × 440: the header on one line («Earlier addresses · 33»), and at 1024 and at
/// 800 × 440, in English and Russian, no words cut, drawn over others or past the window, the
/// search and «Close» in the window.
#[test]
fn the_window_fits_at_1024_and_at_800_by_440() {
    for lang in ["en", "ru"] {
        for (w, h) in [(1024.0, 768.0), (800.0, 440.0)] {
            for preset in ["receive-earlier-all", "receive-earlier-none"] {
                let (_turn, mut kit) = demo_app(preset, lang);
                kit.set_size(egui::vec2(w, h));
                kit.run_steps(6);
                let close = crate::i18n::spoken("Close");
                let screen = kit.ctx.content_rect();
                let closing = kit
                    .query_all_by(|n| {
                        n.role() == Role::Button && n.label().is_some_and(|l| l == close)
                    })
                    .last()
                    .unwrap_or_else(|| panic!("{lang} {preset} @{w}x{h}: «Close»"));
                assert!(
                    screen.contains_rect(closing.rect()),
                    "{lang} {preset} @{w}x{h}: «Close» in the window"
                );
                let field = kit
                    .query_all_by_role(Role::TextInput)
                    .last()
                    .unwrap_or_else(|| panic!("{lang} {preset} @{w}x{h}: the search"));
                assert!(
                    screen.contains_rect(field.rect()),
                    "{lang} {preset} @{w}x{h}: the search in the window"
                );
                if h < 500.0 {
                    let head = format!("{} · 33", crate::i18n::t("Earlier addresses").into_owned());
                    assert!(has_words(&kit, &head), "{lang} @{w}x{h}: «{head}»");
                }
                let trouble: Vec<String> = super::smallest_window::text_trouble(&kit);
                assert!(
                    trouble.is_empty(),
                    "{lang} {preset} @{w}x{h}:\n{}",
                    trouble.join("\n")
                );
            }
        }
    }
}

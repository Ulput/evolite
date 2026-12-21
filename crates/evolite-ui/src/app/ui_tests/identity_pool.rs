//! Identity, the private pool and the collection (branch I: and the designer's review
//! 2026-11-05 №7, 14, 15, 16, 27): how their cards stand in the 1024 px window.
//!
//! Cards are frames, not in the tree: a card's edge is a label's edge less the card's margin
//! (24 + the 1 px line, `components::card`) and what stands before the label in it.

use super::*;
use crate::i18n::{Lang, spoken, t_in};
use crate::screens::Screen;
use evolite_api::IdentityChoice;

const WINDOW: f32 = 1024.0;
/// «Platform credits» and «In the pool»: margin 24 + line 1 + icon 18 + gap 8.
const TITLE_AFTER_ICON: f32 = 51.0;
/// A list card's title («DPNS names», «Keys»): margin 20 + line 1.
const LIST_TITLE: f32 = 21.0;
/// «How it works»: margin 24 + line 1.
const PLAIN_TITLE: f32 = 25.0;
/// The name in the profile card: margin 24 + line 1 + avatar 72 + gap 16.
const NAME_IN_PROFILE: f32 = 113.0;

/// The shown identity's name, as the profile card writes it.
fn shown_name(kit: &Kit) -> String {
    let wallet = kit
        .state()
        .snapshot
        .as_ref()
        .and_then(|s| s.wallet.as_ref());
    let name = wallet
        .and_then(|w| w.identity.as_ref())
        .and_then(|i| i.name());
    format!("@{}", name.expect("the demo identity has a name"))
}

/// The name in the profile card: the topmost of its labels (the «DPNS names» card says it too).
fn profile_name(kit: &Kit) -> egui::Rect {
    let name = shown_name(kit);
    kit.query_all(By::new().role(Role::Label).value(&name))
        .map(|n| n.rect())
        .min_by(|a, b| a.top().total_cmp(&b.top()))
        .expect("the name on screen")
}

fn close(a: f32, b: f32, what: &str) {
    assert!((a - b).abs() <= 1.0, "{what}: {a} and {b}");
}

/// Its steps: «Work as» an identity with a 24-character name. The name wraps or ends in
/// «…» inside its card; the «Platform credits» card and its «Transfer» stay in the window.
#[test]
fn a_long_name_keeps_the_credits_in_the_window() {
    let (_turn, mut kit) = demo_app("identity", "ru");
    with_wallet(&mut kit, |w| {
        if let Some(id) = &mut w.identity {
            for n in &mut id.names {
                n.label = "evolite-probe-115567219".into();
            }
        }
    });
    let credits = words(&kit, &t_in(Lang::Ru, "Platform credits")).rect();
    let transfer = button(&kit, &spoken("Transfer")).rect();
    eprintln!("«Кредиты Platform» {credits:?}, «Перевести» {transfer:?}");
    assert!(
        credits.right() <= WINDOW && transfer.right() <= WINDOW,
        "the credits card stands past the window: «Перевести» ends at {}",
        transfer.right()
    );
}

/// №7: one grid on Identity — the two cards of each row are halves with a gap of 20, and the
/// second column begins where it does in the row below.
#[test]
fn identity_cards_stand_on_one_grid() {
    let (_turn, mut kit) = demo_app("identity", "en");
    kit.state_mut().settings.set("advanced", true); // Advanced only
    kit.run_steps(3);
    let profile = profile_name(&kit).left() - NAME_IN_PROFILE;
    let credits = words(&kit, "Platform credits").rect().left() - TITLE_AFTER_ICON;
    let names = words(&kit, "DPNS names").rect().left() - LIST_TITLE;
    let keys = words(&kit, "Keys").rect().left() - LIST_TITLE;
    eprintln!("profile {profile}, credits {credits}, names {names}, keys {keys}");
    close(profile, names, "the first column");
    close(credits, keys, "the second column");
}

/// №7: one grid on the pool — «In the pool» and «How it works» are halves, and the actions
/// under them stand in the same two columns: at 1024 px four in a row (responsive spec: each
/// at least a tile wide), the first and the third at the halves' left edges.
#[test]
fn pool_cards_stand_on_one_grid() {
    let (_turn, kit) = demo_app("shielded", "en");
    let balance = words(&kit, "In the pool").rect().left() - TITLE_AFTER_ICON;
    let how = words(&kit, "How it works").rect().left() - PLAIN_TITLE;
    let first = button(&kit, "Shield").rect().left();
    let second = button(&kit, "Private address").rect().left();
    let send = button(&kit, "Send privately").rect();
    assert!(
        (send.top() - button(&kit, "Shield").rect().top()).abs() < 0.5,
        "four in a row"
    );
    eprintln!("balance {balance}, how {how}, actions {first} and {second}");
    close(balance, first, "the first column");
    close(how, second, "the second column");
}

/// №14: with many identities «Work as» wraps, and the second row of pills begins under the
/// first pill, not under «Work as». П1: chips up to four — four long names.
#[test]
fn work_as_wraps_under_the_first_pill() {
    let (_turn, mut kit) = demo_app("identity", "en");
    with_wallet(&mut kit, |w| {
        w.identities.truncate(1);
        for slot in 1..4 {
            w.identities.push(IdentityChoice {
                id: format!("{slot}Kx2LabQ7pWmR9sTzV4nB8cYd1Je3HuF6gNqA2oX7wE"),
                name: Some(format!("evolite-probe-11556721{slot}-with-a-longer-name")),
                slot,
                ..Default::default()
            });
        }
    });
    let label = words(&kit, "Work as").rect();
    let pills: Vec<egui::Rect> = (1..4)
        .map(|slot| {
            button(
                &kit,
                &format!("@evolite-probe-11556721{slot}-with-a-longer-name"),
            )
            .rect()
        })
        .collect();
    let first = button(&kit, &shown_name(&kit)).rect();
    let wrapped: Vec<_> = pills.iter().filter(|r| r.top() > first.bottom()).collect();
    assert!(!wrapped.is_empty(), "four long pills wrap at 1024 px");
    let row_start = wrapped.iter().map(|r| r.left()).fold(f32::MAX, f32::min);
    eprintln!("«Work as» {label:?}, the first pill {first:?}, the second row from {row_start}");
    close(row_start, first.left(), "the second row's start");
    assert!(row_start > label.right(), "not under «Work as»");
}

/// The profile action sits directly beneath the copyable identity on the name axis.
#[test]
fn profile_action_follows_the_copyable_identity() {
    for lang in ["ru", "ar"] {
        let (_turn, mut kit) = demo_app("identity", lang);
        for size in [
            egui::vec2(800.0, 440.0),
            egui::vec2(1024.0, 768.0),
            egui::vec2(1280.0, 800.0),
        ] {
            kit.set_size(size);
            kit.run_steps(3);
            let identity = kit
                .state()
                .snapshot
                .as_ref()
                .unwrap()
                .wallet
                .as_ref()
                .unwrap()
                .identity
                .as_ref()
                .unwrap();
            let copy = format!("{} · {}", spoken("Copy"), identity.id);
            let copy = button(&kit, &copy).rect();
            let label = if identity.profile.is_some() {
                "Edit profile"
            } else {
                "Create a profile"
            };
            let action = button(&kit, &spoken(label)).rect();
            assert!(
                action.top() >= copy.bottom() && action.top() <= copy.bottom() + 14.0,
                "{lang} {size:?}: action {action:?} below copy {copy:?}"
            );
            let aligned = (copy.left() - action.left())
                .abs()
                .min((copy.right() - action.right()).abs());
            assert!(
                aligned <= 1.0,
                "{lang} {size:?}: action {action:?} on copy axis {copy:?}"
            );
        }
    }
}

#[test]
fn profile_with_no_record_still_copies_the_full_id_and_opens_creation() {
    let (_turn, mut kit) = demo_app("identity", "en");
    kit.set_size(egui::vec2(1024.0, 768.0));
    with_wallet(&mut kit, |wallet| {
        wallet.identity.as_mut().expect("demo identity").profile = None;
    });
    let identity_id = kit
        .state()
        .snapshot
        .as_ref()
        .unwrap()
        .wallet
        .as_ref()
        .unwrap()
        .identity
        .as_ref()
        .unwrap()
        .id
        .clone();
    let copy = format!("Copy · {identity_id}");
    button(&kit, &copy).click();
    let copied = (0..4).any(|_| {
        kit.step();
        kit.output().platform_output.commands.iter().any(|command| {
            matches!(command, egui::OutputCommand::CopyText(text) if text == &identity_id)
        })
    });
    assert!(copied, "the demo identity's full ID is copied");
    button(&kit, "Create a profile").click();
    kit.run_steps(3);
    assert!(kit.state().identity.editing.is_some());
}

/// №16: «Save» in «DashPay profile» is off until something is typed or changed — a write costs
/// credits — and the reason stands beside it.
#[test]
fn an_unchanged_profile_is_not_saved() {
    let (_turn, mut kit) = demo_app("identity", "en");
    let action = if kit
        .query_by_role_and_label(Role::Button, "Edit profile")
        .is_some()
    {
        "Edit profile"
    } else {
        "Create a profile"
    };
    button(&kit, action).click();
    kit.run_steps(3);
    let save = |kit: &Kit| !button(kit, "Save").accesskit_node().is_disabled();
    assert!(!save(&kit), "«Save» with nothing changed");
    assert!(has_text(&kit, "Nothing has changed yet"), "the reason");
    let display = kit
        .state()
        .identity
        .editing
        .as_ref()
        .expect("23 open")
        .display
        .clone();
    let field = kit
        .query_all_by_role(Role::TextInput)
        .find(|n| n.accesskit_node().value().as_deref() == Some(display.as_str()))
        .expect("the «Name» field");
    field.click();
    kit.run_steps(2);
    kit.query_all_by_role(Role::TextInput)
        .find(|n| n.accesskit_node().is_focused())
        .expect("the field takes the typing")
        .type_text("x");
    kit.run_steps(2);
    assert!(save(&kit), "«Save» once the name is changed");
    assert!(!has_text(&kit, "Nothing has changed yet"));
}

/// №27: «Shield funds» opens with an empty amount and no error: nothing is put in for the
/// person, «Max» is beside the field.
#[test]
fn shielding_opens_empty_and_without_an_error() {
    let (_turn, mut kit) = demo_app("shielded", "en");
    wait_for(&mut kit, "«Shield funds» on", |kit| {
        !button(kit, "Shield funds").accesskit_node().is_disabled()
    });
    button(&kit, "Shield funds").click();
    kit.run_steps(3);
    assert!(kit.state().pool.shielding, "the dialog is open");
    let amount = kit.state().pool.amount.clone();
    assert!(amount.is_empty(), "the amount is {amount:?}");
    assert!(!has_text(&kit, "More than there is in this balance"));
    assert!(
        kit.query_by_label("Max").is_some(),
        "«Max» beside the field"
    );
}

/// The cards painted in the last frame: filled rectangles with the card's radius
/// (`components::card`; a card in a row also lays out an unpainted frame of its own).
fn card_backgrounds(kit: &Kit) -> Vec<egui::Rect> {
    fn walk(shape: &egui::Shape, found: &mut Vec<egui::Rect>) {
        match shape {
            egui::Shape::Rect(r)
                if r.corner_radius == egui::CornerRadius::same(16)
                    && r.fill != egui::Color32::TRANSPARENT =>
            {
                found.push(r.rect);
            }
            egui::Shape::Vec(v) => v.iter().for_each(|s| walk(s, found)),
            _ => {}
        }
    }
    let mut found = Vec::new();
    for clipped in &kit.output().shapes {
        walk(&clipped.shape, &mut found);
    }
    found
}

/// The cards of a row are one height from the very first frame of the screen, and stay
/// so — frame after frame nothing under the first row moves. Before, the heights were measured
/// the frame before: the first frame showed a short card, and the two cards of a row took turns
/// growing every frame (`grow` grew a card by about its own height more than asked), so the
/// tiles of Identity and the pool flickered.
#[test]
fn the_cards_stand_still_frame_after_frame() {
    for (screen, under) in [
        (Screen::Identity, "DPNS names"),
        (Screen::Shielded, "Private address"),
    ] {
        let (_turn, mut kit) = demo_app("overview", "en");
        kit.run_steps(2);
        kit.state_mut().screen = screen;
        let mut tops = Vec::new();
        for frame in 0..8 {
            kit.run_steps(1);
            let top = kit
                .query_all_by(|n| {
                    n.value().as_deref() == Some(under) || n.label().as_deref() == Some(under)
                })
                .next()
                .unwrap_or_else(|| panic!("{screen:?}, frame {frame}: no «{under}»"))
                .rect()
                .top();
            tops.push(top);
            // Every row of two cards side by side: one height.
            let cards = card_backgrounds(&kit);
            let mut rows = 0;
            for (i, a) in cards.iter().enumerate() {
                for b in &cards[i + 1..] {
                    if (a.top() - b.top()).abs() < 0.5 && a.left() != b.left() {
                        rows += 1;
                        assert!(
                            (a.height() - b.height()).abs() < 0.5,
                            "{screen:?}, frame {frame}: the cards of a row differ: {a:?}, {b:?}"
                        );
                    }
                }
            }
            assert!(
                rows >= 1,
                "{screen:?}, frame {frame}: no row of two in {cards:?}"
            );
        }
        assert!(
            tops.windows(2).all(|w| (w[0] - w[1]).abs() < 0.5),
            "{screen:?}: «{under}» under the first row moves: {tops:?}"
        );
    }
}

/// Part 2,: «Max» on «Create an identity» leaves the name, the creation and the
/// Core fee of the asset lock's transaction — all of them on top of the amount — and the sum
/// it then asks for is not «More than there is on Core».
#[test]
fn max_for_a_new_identity_leaves_the_lock_its_fee() {
    let (_turn, mut kit) = demo_app("create-identity", "en");
    kit.query_by_label("Max")
        .expect("«Max» beside the field")
        .click();
    kit.run_steps(3);
    let wallet = kit
        .state()
        .snapshot
        .as_ref()
        .and_then(|s| s.wallet.clone())
        .expect("the demo wallet");
    let fees = &wallet.fees;
    let amount = crate::format::parse_amount(&kit.state().create_identity.amount)
        .expect("«Max» puts an amount in");
    assert_eq!(
        amount,
        wallet.balances.core - fees.name_on_top() - fees.identity_create - fees.core_payment,
        "everything but the name, the creation and the lock's Core fee"
    );
    assert!(!has_text(&kit, "More than there is on Core"));
}

/// Without a name «Max» leaves only the creation and the lock's Core
/// fee: nothing is paid for a name.
#[test]
fn max_for_a_nameless_identity_leaves_only_the_creation_and_the_core_fee() {
    let (_turn, mut kit) = demo_app("create-identity-nameless", "en");
    kit.query_by_label("Max")
        .expect("«Max» beside the field")
        .click();
    kit.run_steps(3);
    let wallet = kit
        .state()
        .snapshot
        .as_ref()
        .and_then(|s| s.wallet.clone())
        .expect("the demo wallet");
    let amount = crate::format::parse_amount(&kit.state().create_identity.amount)
        .expect("«Max» puts an amount in");
    assert_eq!(
        amount,
        wallet.balances.core - wallet.fees.identity_create - wallet.fees.core_payment,
        "everything but the creation and the lock's Core fee"
    );
}

/// Part 2, review must;: the least amount is in the form's own terms, what
/// becomes credits: at testnet's prices the name's peak wants 130 000 on the identity and the
/// 90 000 on top covers part of it, so 40 000 at least — the form says so and does not
/// create below it; at the least it does.
#[test]
fn a_new_identity_asks_for_at_least_what_platform_takes() {
    let (_turn, mut kit) = demo_app("create-identity", "en");
    let least = format!(
        "At least {} — less may not cover the name's registration",
        crate::format::amount(75_000)
    );
    // The button too, not only the hint.
    let create_on = |kit: &Kit| {
        kit.query_all_by_role(Role::Button)
            .find(|b| {
                b.accesskit_node()
                    .label()
                    .is_some_and(|l| l.starts_with("Create for "))
            })
            .is_some_and(|b| !b.accesskit_node().is_disabled())
    };
    // The demo core may send its own snapshot first: the fees are set again before every frame,
    // only frames drawn from them count. What the form says is waited for: the
    // first such frame may still lack the core's other answers under load. A form that never
    // says it fails on PATIENCE, naming what it waited for.
    let shown = |kit: &mut Kit, amount: &str, expected: (bool, bool), what: &str| {
        show_edited(
            kit,
            1,
            what,
            |app| {
                app.create_identity.amount = amount.to_owned();
                if let Some(w) = app.snapshot.as_mut().and_then(|s| s.wallet.as_mut()) {
                    w.fees.name_regular = 65_000;
                    w.fees.identity_create = 175_000;
                    w.fees.identity_lock_min = 241_000;
                }
            },
            |kit| {
                let fees_kept = kit
                    .state()
                    .snapshot
                    .as_ref()
                    .and_then(|s| s.wallet.as_ref())
                    .is_some_and(|w| w.fees.identity_lock_min == 241_000);
                fees_kept && (has_text(kit, &least), create_on(kit)) == expected
            },
        );
    };
    shown(
        &mut kit,
        "0.0001",
        (true, false),
        "0.0001 is too little: the hint, «Create» off",
    );
    shown(
        &mut kit,
        "0.00074",
        (true, false),
        "just under the least: the hint, «Create» off",
    );
    shown(
        &mut kit,
        "0.00075",
        (false, true),
        "the least is enough: no hint, «Create» on",
    );
}

/// Responsive spec: the cards of every row of a grid — Overview's tiles and
/// the pool's two cards — are one height in the very first frame of the screen, at the
/// four widths of the spec, left to right and mirrored (`ar`); and Overview's four tiles stand
/// 4 in a row or 2 by 2, never 3 and 1.
#[test]
fn grid_rows_are_one_height_in_the_first_frame_at_every_width() {
    for lang in ["en", "ar"] {
        for width in [800.0, 1024.0, 1280.0, 1600.0] {
            for screen in [Screen::Overview, Screen::Shielded] {
                let (_turn, mut kit) = demo_app("overview", lang);
                kit.set_size(egui::vec2(width, 900.0));
                kit.run_steps(2);
                kit.state_mut().screen = screen;
                kit.run_steps(1);
                let cards = card_backgrounds(&kit);
                let mut in_rows = std::collections::BTreeMap::<i32, usize>::new();
                for (i, a) in cards.iter().enumerate() {
                    for b in &cards[i + 1..] {
                        if (a.top() - b.top()).abs() < 0.5 && a.left() != b.left() {
                            assert!(
                                (a.height() - b.height()).abs() < 0.5,
                                "{screen:?} {lang} {width}: the cards of a row differ: {a:?}, {b:?}"
                            );
                        }
                    }
                    *in_rows.entry(a.top().round() as i32).or_default() += 1;
                }
                let most = in_rows.values().copied().max().unwrap_or(0);
                // The pool's two cards stand side by side only in two columns (760 and up).
                let two = screen != Screen::Shielded || width >= 1024.0;
                assert!(
                    !two || most >= 2,
                    "{screen:?} {lang} {width}: no row in {cards:?}"
                );
                if screen == Screen::Overview {
                    // Five tiles with the mixed coins: 3 and 2, never a tile alone
                    // in a row under others (designer-49).
                    let alone = in_rows.values().filter(|n| **n == 1).count();
                    assert!(
                        in_rows.values().all(|n| [1, 2, 3, 4].contains(n))
                            && (alone == 0 || alone == in_rows.len()),
                        "{lang} {width}: tiles in rows of {in_rows:?}"
                    );
                }
            }
        }
    }
}

/// Responsive spec, «Длинный текст»: a tile's amount is never cut nor wrapped — in the 1024 px
/// window Overview's four tiles stand in a row (R4), and 234.56789012 DASH, too wide at 24,
/// is one step smaller: one line, inside its tile.
#[test]
fn a_wide_amount_takes_a_smaller_font_in_its_tile() {
    let (_turn, mut kit) = demo_app("overview", "en");
    kit.state_mut().settings.set("advanced", true); // Advanced only
    let duffs = 23_456_789_012;
    // Four tiles: without the mixed coins (adds a fifth).
    with_wallet(&mut kit, |w| {
        w.balances.core = duffs;
        w.balances.mixed = None;
    });
    let shown = crate::format::number(duffs, false);
    let amount = kit
        .query_all(By::new().role(Role::Label).value(&shown))
        .map(|n| n.rect())
        .min_by(|a, b| a.top().total_cmp(&b.top()))
        .unwrap_or_else(|| panic!("«{shown}» on Overview"));
    let tiles = card_backgrounds(&kit);
    let tile = tiles
        .iter()
        .find(|t| t.contains(amount.center()))
        .unwrap_or_else(|| panic!("«{shown}» {amount:?} in a tile of {tiles:?}"));
    let in_row = tiles
        .iter()
        .filter(|t| (t.top() - tile.top()).abs() < 0.5)
        .count();
    assert_eq!(in_row, 4, "four tiles in a row at 1024: {tiles:?}");
    assert!(amount.height() < 30.0, "one line: {amount:?}");
    assert!(
        amount.right() <= tile.right() - 20.0,
        "inside: {amount:?} in {tile:?}"
    );
}

/// The amounts of Overview's tiles as drawn, left to right: in each tile of the row the tallest
/// label inside it (the title is 13, the detail 12). `core` puts that balance into the wallet.
fn tile_amounts(core: i64) -> Vec<egui::Rect> {
    let (_turn, mut kit) = demo_app("overview", "en");
    // Four tiles, the Platform address's among them: Advanced.
    kit.state_mut().settings.set("advanced", true);
    // Four tiles: without the mixed coins (adds a fifth).
    with_wallet(&mut kit, |w| {
        w.balances.core = core;
        w.balances.mixed = None;
    });
    let shown = crate::format::number(core, false);
    let amount = kit
        .query_all(By::new().role(Role::Label).value(&shown))
        .map(|n| n.rect())
        .min_by(|a, b| a.top().total_cmp(&b.top()))
        .unwrap_or_else(|| panic!("«{shown}» on Overview"));
    let tiles = card_backgrounds(&kit);
    let core_tile = *tiles
        .iter()
        .find(|t| t.contains(amount.center()))
        .unwrap_or_else(|| panic!("«{shown}» {amount:?} in a tile of {tiles:?}"));
    let mut row: Vec<egui::Rect> = tiles
        .into_iter()
        .filter(|t| (t.top() - core_tile.top()).abs() < 0.5)
        .collect();
    row.sort_by(|a, b| a.left().total_cmp(&b.left()));
    assert_eq!(row.len(), 4, "four tiles in a row at 1024: {row:?}");
    row.iter()
        .map(|tile| {
            kit.query_all(By::new().role(Role::Label))
                .map(|n| n.rect())
                .filter(|r| tile.contains_rect(*r))
                .max_by(|a, b| a.height().total_cmp(&b.height()))
                .unwrap_or_else(|| panic!("no words in {tile:?}"))
        })
        .collect()
}

/// The designer, 2026-11-07 (responsive spec, under the table of section 1): the amounts of a
/// row of tiles are of one size — 24, or 20 for all of them when one does not fit at 24, never
/// 20 in one tile and 24 beside it. In the 1024 px window 234.56789012 DASH of Core makes the
/// short credits, address and pool amounts 20 too; with short amounts only, all are 24.
#[test]
fn a_row_of_tiles_has_one_amount_size() {
    let short = tile_amounts(12_345_678);
    let wide = tile_amounts(23_456_789_012);
    for (what, row) in [("short", &short), ("wide", &wide)] {
        assert!(
            row.iter()
                .all(|r| (r.height() - row[0].height()).abs() < 0.5),
            "{what}: the amounts of a row differ in size: {row:?}"
        );
    }
    assert!(
        wide[0].height() + 2.0 < short[0].height(),
        "a wide amount makes the row smaller ({wide:?}), short ones stay 24 ({short:?})"
    );
}

/// (The designer, 2026-11-07): in the 1024 px window 1,234.56789012 DASH of Core is too
/// wide even at 20. It is not wrapped: fewer decimals, rounded, «≈» in front, on one line inside
/// its tile, of one size with the row; the full amount with its unit is the screen reader's
/// description and the tooltip on Tab focus (nothing of it before). «Hide amounts» hides it all.
#[test]
fn a_four_digit_balance_is_shortened_in_its_tile_and_said_in_full() {
    const CORE: i64 = 123_456_789_012;
    const FULL: &str = "1,234.56789012 DASH";
    let (_turn, mut kit) = demo_app("overview", "en");
    kit.state_mut().settings.set("advanced", true); // Advanced only
    kit.set_size(egui::vec2(WINDOW, 800.0));
    with_wallet(&mut kit, |w| {
        w.balances.core = CORE;
        w.balances.mixed = None;
    });
    let node = kit
        .query_all(By::new().role(Role::Label))
        .find(|n| n.value().is_some_and(|v| v.starts_with("≈ 1,234.")))
        .unwrap_or_else(|| panic!("a shortened «≈ 1,234.…» on Overview"));
    let shown = node.value().unwrap_or_default();
    let amount = node.rect();
    assert_eq!(node.accesskit_node().description().as_deref(), Some(FULL));
    let decimals = shown.rsplit_once('.').map_or(0, |(_, f)| f.len());
    assert!(
        (2..8).contains(&decimals),
        "at least two decimals, fewer than eight: «{shown}»"
    );
    let rounded = format!("{:.*}", decimals, CORE as f64 / 1e8);
    assert!(
        shown.ends_with(&rounded[1..]),
        "rounded half up: «{shown}» for {rounded}"
    );
    let tiles = card_backgrounds(&kit);
    let tile = tiles
        .iter()
        .find(|t| t.contains(amount.center()))
        .unwrap_or_else(|| panic!("«{shown}» {amount:?} in a tile of {tiles:?}"));
    assert!(amount.height() < 30.0, "one line: {amount:?}");
    assert!(
        amount.right() <= tile.right() - 20.0,
        "inside: {amount:?} in {tile:?}"
    );
    // The other amounts of the row: the same size as the shortened one.
    let row: Vec<egui::Rect> = tiles
        .iter()
        .filter(|t| (t.top() - tile.top()).abs() < 0.5)
        .map(|t| {
            kit.query_all(By::new().role(Role::Label))
                .map(|n| n.rect())
                .filter(|r| t.contains_rect(*r))
                .max_by(|a, b| a.height().total_cmp(&b.height()))
                .unwrap_or_else(|| panic!("no words in {t:?}"))
        })
        .collect();
    assert_eq!(row.len(), 4, "four tiles in a row at 1024: {row:?}");
    assert!(
        row.iter()
            .all(|r| (r.height() - amount.height()).abs() < 0.5),
        "one size in the row: {row:?}, the shortened {amount:?}"
    );
    // On Tab focus the full amount shows; not before.
    let full_shown = |kit: &Kit| {
        kit.query_all(By::new().role(Role::Label))
            .any(|n| n.value().as_deref() == Some(FULL))
    };
    assert!(!full_shown(&kit), "the full amount before any focus");
    let mut reached = false;
    for _ in 0..40 {
        with_wallet(&mut kit, |w| w.balances.core = CORE);
        if kit
            .query_by(|n| n.is_focused())
            .is_some_and(|n| n.value().is_some_and(|v| v.starts_with("≈ ")))
        {
            reached = true;
            break;
        }
        tab(&mut kit, false);
    }
    assert!(reached, "Tab never reached the shortened amount");
    kit.run_steps(2);
    assert!(full_shown(&kit), "no full amount on keyboard focus");
    // Hidden: «••••», no description, no tooltip.
    kit.state_mut().settings.flip_hide_amounts();
    with_wallet(&mut kit, |w| w.balances.core = CORE);
    kit.run_steps(2);
    assert!(
        !kit.query_all(By::new().role(Role::Label))
            .any(|n| n.value().is_some_and(|v| v.contains("1,234"))
                || n.accesskit_node().description().as_deref() == Some(FULL)),
        "a hidden amount says nothing of itself"
    );
}

/// The Collection's tiles (148–196, gap 12) stand `floor((W + 12) / 160)` in a row, left
/// to right and mirrored (`ar`); the card stands beside them only from content of 952. At 800 the
/// grid is 676: 4; at 1024 868: 5, no panel; at 1280 952 − 300 − 24 = 628: 4 beside the panel; at
/// 1600 the content is 1200 and the grid 876: 5. The columns are counted on those widths; a
/// scroll bar only narrows the tiles. Copies of one model are one tile «×N».
#[test]
fn the_collection_takes_as_many_columns_as_fit_at_every_width() {
    for lang in ["en", "ar"] {
        for (width, cols) in [(800.0, 4), (1024.0, 5), (1280.0, 4), (1600.0, 5)] {
            let (_turn, mut kit) = demo_app("collection", lang);
            kit.set_size(egui::vec2(width, 900.0));
            kit.run_steps(2);
            let nfts = kit
                .state()
                .snapshot
                .as_ref()
                .and_then(|s| s.wallet.as_ref())
                .map(|w| w.nfts.clone())
                .unwrap_or_default();
            let all: Vec<usize> = (0..nfts.len()).collect();
            let names: Vec<String> = crate::screens::collection::groups(&nfts, &all)
                .iter()
                .map(|g| match g.len() {
                    1 => spoken(&nfts[g[0]].name),
                    n => spoken(&format!("{} · ×{n}", nfts[g[0]].name)),
                })
                .collect();
            assert!(names.len() > 4, "{lang} {width}: the demo NFTs: {names:?}");
            let cards: Vec<egui::Rect> = names.iter().map(|n| button(&kit, n).rect()).collect();
            let first = cards.iter().map(|r| r.top()).fold(f32::MAX, f32::min);
            let row: Vec<_> = cards
                .iter()
                .filter(|r| (r.top() - first).abs() < 0.5)
                .collect();
            let grid = row.iter().map(|r| r.right()).fold(f32::MIN, f32::max)
                - row.iter().map(|r| r.left()).fold(f32::MAX, f32::min);
            eprintln!("{lang} {width}: {} columns in {grid}", row.len());
            assert_eq!(
                row.len(),
                cols,
                "{lang} {width}: the first row of {cards:?}"
            );
            for card in &row {
                assert!(
                    (140.0..=196.0).contains(&card.width()),
                    "{lang} {width}: {card:?}"
                );
            }
        }
    }
}

/// A system that cannot isolate pictures is said once, in words that fit, at the usual
/// window and in the narrow one; not on every tile.
#[test]
fn pictures_off_is_said_once_on_the_collection() {
    use evolite_api::{CoreError, PicturesOff};
    let text = crate::art::pictures_off_text(PicturesOff::NoFileIsolation);
    for size in [egui::vec2(1024.0, 768.0), egui::vec2(853.0, 533.0)] {
        let (_turn, mut kit) = demo_app("collection", "en");
        kit.set_size(size);
        let ctx = kit.ctx.clone();
        kit.state_mut().collection.art.on_answer(
            &ctx,
            "any",
            64,
            false,
            &Err(CoreError::PicturesOff(PicturesOff::NoFileIsolation)),
        );
        kit.run_steps(4);
        let notices: Vec<_> = kit.query_all_by_label(text).collect();
        assert_eq!(notices.len(), 1, "once, at {size:?}");
        let rect = notices[0].rect();
        assert!(
            rect.left() >= 0.0 && rect.right() <= size.x && rect.bottom() <= size.y,
            "inside the window at {size:?}: {rect:?}"
        );
    }
}

/// The rule of R4a on the pool's own card: at 1024 «1,234.56789012 DASH» at 36 is wider than
/// its half of the screen. It stays on one line inside the card, with fewer decimals and «≈», and
/// says the whole amount to a screen reader; wide enough, it is shown whole. Hidden, nothing.
#[test]
fn a_long_pool_balance_stays_on_one_line_and_is_said_in_full() {
    const POOL: i64 = 123_456_789_012;
    const FULL: &str = "1,234.56789012 DASH";
    let (_turn, mut kit) = demo_app("shielded", "en");
    kit.set_size(egui::vec2(WINDOW, 800.0));
    with_wallet(&mut kit, |w| w.balances.shielded = POOL);
    let node = kit
        .query_all(By::new().role(Role::Label))
        .find(|n| n.value().is_some_and(|v| v.starts_with("≈ 1,234.")))
        .unwrap_or_else(|| panic!("a shortened «≈ 1,234.…» on the pool's card"));
    let shown = node.value().unwrap_or_default();
    assert!(shown.ends_with(" DASH"), "with its unit: «{shown}»");
    assert_eq!(node.accesskit_node().description().as_deref(), Some(FULL));
    let amount = node.rect();
    assert!(amount.height() < 60.0, "one line at 36: {amount:?}");
    let cards = card_backgrounds(&kit);
    let inside = cards.iter().find(|c| c.contains(amount.center()));
    let card = inside.unwrap_or_else(|| panic!("{amount:?} in a card of {cards:?}"));
    assert!(
        amount.right() <= card.right() - 24.0,
        "inside the card's margin: {amount:?} in {card:?}"
    );

    kit.set_size(egui::vec2(1600.0, 800.0));
    with_wallet(&mut kit, |w| w.balances.shielded = POOL);
    assert!(has_text(&kit, FULL), "room for the whole amount");

    kit.set_size(egui::vec2(WINDOW, 800.0));
    kit.state_mut().settings.flip_hide_amounts();
    with_wallet(&mut kit, |w| w.balances.shielded = POOL);
    kit.run_steps(2);
    assert!(
        !kit.query_all(By::new().role(Role::Label))
            .any(|n| n.value().is_some_and(|v| v.contains("1,234"))
                || n.accesskit_node().description().as_deref() == Some(FULL)),
        "a hidden amount says nothing of itself"
    );
}

/// The top-up from Core with the pool connected but holding less than a top-up from it
/// needs (QA: 0.00069296): «From» opens, and the pool is in the list, off, with why. Pressing it
/// keeps Core. Before, the list did not open at all. Mutant: the list opens only with a source
/// that can pay — red.
#[test]
fn the_top_ups_sources_open_with_a_pool_too_small_said() {
    let (_turn, mut kit) = demo_app("top-up", "en");
    with_wallet(&mut kit, |w| {
        w.pool.address = Some("tdash1zexample".into());
        w.balances.shielded = 69_296;
        w.balances.mixed = None;
    });
    kit.run_steps(3);
    let from = |kit: &Kit| kit.state().identity.top_up.as_ref().and_then(|f| f.from);
    kit.query_all_by(|n| {
        n.role() == Role::ComboBox
            && n.label()
                .is_some_and(|l| l.starts_with("From the Core wallet"))
    })
    .next()
    .expect("«From the Core wallet»")
    .click();
    kit.run_steps(3);
    assert!(
        has_words(&kit, "Not enough in the pool:"),
        "the pool in the list, with why"
    );
    let pool = kit
        .query_all_by(|n| {
            n.role() == Role::ComboBox && n.label().is_some_and(|l| l.starts_with("From the pool"))
        })
        .next()
        .expect("«From the pool» in the list");
    pool.click();
    kit.run_steps(3);
    assert_ne!(
        from(&kit),
        Some(crate::screens::identity::TopUpFrom::Pool),
        "a pool too small is not chosen"
    );
}

/// Should: one threshold for «the pool can pay» and for the words saying it cannot —
/// the fee and one duff. At the fee itself: off, «needed» is the fee and a duff. Just above it
/// (more than the fee, less than the fee and a Core lock's minimum, where the two parted): the
/// pool pays and is the source, no «not enough». Mutant: the words with a lock's minimum — red.
#[test]
fn the_pool_is_enough_by_one_threshold() {
    let (_turn, mut kit) = demo_app("top-up", "en");
    let fees = kit
        .state()
        .snapshot
        .as_ref()
        .and_then(|s| s.wallet.as_ref())
        .map(|w| w.fees.clone())
        .expect("a wallet");
    let fee = fees.pool_top_up;
    assert!(
        fees.top_up_amount_least() > 1_000,
        "a value between the two exists"
    );
    let pool = |kit: &mut Kit, shielded| {
        with_wallet(kit, move |w| {
            w.pool.address = Some("tdash1zexample".into());
            w.balances.shielded = shielded;
            w.balances.mixed = None;
        });
        kit.run_steps(3);
    };
    pool(&mut kit, fee);
    kit.query_all_by(|n| {
        n.role() == Role::ComboBox
            && n.label()
                .is_some_and(|l| l.starts_with("From the Core wallet"))
    })
    .next()
    .expect("«From the Core wallet»")
    .click();
    kit.run_steps(3);
    let needed = format!(
        "Not enough in the pool: {} are needed",
        crate::format::amount(fee + 1)
    );
    assert!(has_words(&kit, &needed), "«{needed}»");
    drop(kit);
    drop(_turn);
    let (_turn, mut kit) = demo_app("top-up", "en");
    pool(&mut kit, fee + 1_000);
    let combo = |kit: &Kit, name: &str| {
        kit.query_all_by(|n| {
            n.role() == Role::ComboBox && n.label().is_some_and(|l| l.starts_with(name))
        })
        .next()
        .is_some()
    };
    if combo(&kit, "From the Core wallet") {
        kit.query_all_by(|n| {
            n.role() == Role::ComboBox
                && n.label()
                    .is_some_and(|l| l.starts_with("From the Core wallet"))
        })
        .next()
        .expect("«From the Core wallet»")
        .click();
        kit.run_steps(3);
        assert!(!has_words(&kit, "Not enough in the pool"), "not said short");
        kit.query_all_by(|n| {
            n.role() == Role::ComboBox && n.label().is_some_and(|l| l.starts_with("From the pool"))
        })
        .next()
        .expect("«From the pool» in the list")
        .click();
        kit.run_steps(3);
    }
    assert!(
        combo(&kit, "From the pool"),
        "the pool pays: it is the source"
    );
    assert!(
        !has_words(&kit, "Not enough in the pool"),
        "and is not said short"
    );
}

/// Before the pool even starts connecting, the first click must open «From». Try again
/// in the same window when sync finishes and the address arrives, before the first read.
#[test]
fn the_top_ups_sources_open_before_and_after_the_pool_address_arrives() {
    use crate::screens::identity::TopUpFrom;
    use evolite_api::SyncStage;

    let (_turn, mut kit) = demo_app("top-up", "en");
    let core = || {
        By::new()
            .role(Role::ComboBox)
            .label_contains("From the Core wallet")
    };
    let pool = || {
        By::new()
            .role(Role::ComboBox)
            .label_contains("From the pool")
    };
    let waiting = "The pool connects after syncing with Platform";
    let reading = "Reading the pool on Platform";
    for (stage, reason, other) in [
        (SyncStage::Filters, waiting, reading),
        (SyncStage::Done, reading, waiting),
    ] {
        let draw = |kit: &mut Kit| {
            show_edited(
                kit,
                3,
                "the pool before its first read",
                |app| {
                    let snapshot = app.snapshot.as_mut().expect("a snapshot");
                    snapshot.sync.stage = stage;
                    let w = snapshot.wallet.as_mut().expect("a wallet");
                    w.pool.address = (stage == SyncStage::Done).then(|| "tdash1zexample".into());
                    w.pool.connecting = false;
                    w.pool.checked_at = None;
                    w.balances.shielded = 0;
                    w.balances.mixed = None;
                },
                |_| true,
            );
        };
        draw(&mut kit);
        assert!(kit.query(pool()).is_none(), "{stage:?}: initially closed");
        kit.get(core()).click();
        draw(&mut kit);
        let row = kit
            .query(pool())
            .unwrap_or_else(|| panic!("{stage:?}: one click opens the pool row"));
        assert!(row.accesskit_node().is_disabled(), "{stage:?}");
        assert!(has_words(&kit, reason), "{stage:?}: expected «{reason}»");
        assert!(!has_words(&kit, other), "{stage:?}: unexpected «{other}»");
        row.click();
        draw(&mut kit);
        let form = kit
            .state()
            .identity
            .top_up
            .as_ref()
            .expect("top-up stays open");
        assert!(
            form.sources_open,
            "{stage:?}: the disabled row does nothing"
        );
        assert_eq!(
            form.from,
            Some(TopUpFrom::Core),
            "{stage:?}: Core stays selected"
        );
        assert_eq!(form.sent_from, None, "{stage:?}: nothing sent");
        kit.get(core()).click();
        draw(&mut kit);
        assert!(kit.query(pool()).is_none(), "{stage:?}: one click closes");
        assert_eq!(kit.state().core.spend_dispatches.get(), 0, "{stage:?}");
    }
}

/// On 5.1 (QA): the pool not read yet — connecting, no balance known. «From» opens all
/// the same: the pool in the list, off, «Reading the pool…»; pressing it keeps Core. Mutant: the
/// pool being read not counted — the list does not open, red.
#[test]
fn the_top_ups_sources_open_while_the_pool_is_read() {
    let (_turn, mut kit) = demo_app("top-up", "en");
    with_wallet(&mut kit, |w| {
        w.pool.address = None;
        w.pool.connecting = true;
        w.pool.checked_at = None;
        w.balances.shielded = 0;
        w.balances.mixed = None;
    });
    kit.run_steps(3);
    let from = |kit: &Kit| kit.state().identity.top_up.as_ref().and_then(|f| f.from);
    kit.query_all_by(|n| {
        n.role() == Role::ComboBox
            && n.label()
                .is_some_and(|l| l.starts_with("From the Core wallet"))
    })
    .next()
    .expect("«From the Core wallet»")
    .click();
    kit.run_steps(3);
    assert!(
        has_words(&kit, "Reading the pool on Platform"),
        "the pool in the list, being read"
    );
    kit.query_all_by(|n| {
        n.role() == Role::ComboBox && n.label().is_some_and(|l| l.starts_with("From the pool"))
    })
    .next()
    .expect("«From the pool» in the list")
    .click();
    kit.run_steps(3);
    assert_ne!(
        from(&kit),
        Some(crate::screens::identity::TopUpFrom::Pool),
        "a pool being read is not chosen"
    );
}

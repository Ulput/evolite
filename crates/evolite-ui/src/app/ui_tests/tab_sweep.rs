//! Tab round every screen preset: the focus must never be lost (no widget has it after a Tab)
//! and never land on a widget without a name (a screen reader says nothing there).

use super::*;
use crate::presets::NAMES;

/// Known problems not fixed yet, `preset: problem`. A fixed one must leave this list (the test
/// says so), a new one must not join it. Empty since BUG-40 and BUG-41: the 15 screens that lost
/// the focus (rows that took their clicks through `ui.horizontal(..).response.interact(..)`,
/// now `a11y::row_click`) and the nameless fields and dialog crosses.
const KNOWN: &[&str] = &[];

/// Problems found on many screens at once, one cause each (one bug each): «a nameless Tab
/// stop (TextInput)». Empty since BUG-41.
const KNOWN_EVERYWHERE: &[&str] = &[];

/// A problem without its place: «sync: focus lost» (the place moves on screens that change).
fn kind(problem: &str) -> &str {
    problem.split(" after ").next().unwrap_or(problem)
}

fn known(problem: &str) -> bool {
    KNOWN.iter().any(|k| kind(k) == kind(problem))
        || KNOWN_EVERYWHERE.iter().any(|k| problem.contains(k))
}

/// At most this many presses of Tab per screen: enough to come round on every preset.
const PRESSES: usize = 70;

/// Where the app is: the screen, the onboarding step, the wallet's state and the dialog on top.
/// The demo core moves some screens on by itself (the sync ends and the wallet opens), and a
/// focus lost there is not Tab's.
fn place(kit: &Kit) -> String {
    let app = kit.state();
    format!(
        "{:?} {:?} {:?} {:?}",
        app.screen,
        app.onboarding.as_ref().map(|o| o.step),
        app.vault,
        kit.ctx.memory(|m| m.top_modal_layer()),
    )
}

/// What goes wrong with Tab on one screen: each kind once, at its first place. The round stops
/// where the screen goes on by itself (see [`place`]).
fn sweep(preset: &str, advanced: bool) -> Vec<String> {
    let (_turn, mut kit) = demo_app(preset, "en");
    // FEAT-0050: every screen in both modes — Advanced shows more Tab stops (a preset of what
    // only Advanced shows opens in it either way).
    if advanced {
        kit.state_mut().settings.set("advanced", true);
        kit.run_steps(2);
    }
    // An app's request is the demo core's answer to the preset's link, a moment after the
    // start: the round waits for its dialog (it once came in the middle of «exchange»).
    // The sync screen comes after the wallet is made: the demo core opens it a moment later.
    let staged = matches!(preset, "sync" | "sync-nodes");
    if staged {
        wait_for(&mut kit, "the wallet made", |kit| {
            kit.state().vault == Some(evolite_api::VaultState::Unlocked)
        });
    }
    // The token presets that ask the demo core first (FEAT-0019): its answer before the round,
    // or the dialog changes under it (a flaky round under load, 2026-11-13).
    if preset == "tokens-review" {
        wait_for(&mut kit, "the review", |kit| {
            kit.state()
                .tokens
                .sending
                .as_ref()
                .is_some_and(|s| s.review)
        });
    }
    if preset == "tokens-send-unknown" {
        wait_for(&mut kit, "the name's refusal", |kit| {
            kit.state()
                .tokens
                .sending
                .as_ref()
                .is_some_and(|s| s.to_problem.is_some())
        });
    }
    if preset.starts_with("tokens-add-") {
        wait_for(&mut kit, "the search's answer", |kit| {
            kit.state()
                .tokens
                .adding
                .as_ref()
                .is_some_and(|a| a.answered())
        });
    }
    if preset == "connect" {
        wait_for(&mut kit, "the app's request", |kit| {
            kit.ctx.memory(|m| m.top_modal_layer()).is_some()
        });
    }
    // «Check the phrase» opens asking the core for the words: the password field goes when
    // they come, and a round standing on it then loses the focus (review r2, should 3).
    if preset == "check-phrase" {
        wait_for(&mut kit, "the words asked", |kit| {
            kit.state()
                .settings
                .check
                .as_ref()
                .is_some_and(|c| c.questions.is_some())
        });
    }
    // A late answer of the demo core (what the screen asked for when it opened) redraws the
    // screen under the round and may take the focus with it: seen under a loaded check (BUG-120,
    // BUG-48 r2). Then the screen is let settle and its round starts again, once. The staged
    // sync answers all the time; [`place`] stops its round where it moves on.
    let snapshot = kit.state().snapshot.clone();
    let answered = |k: &Kit| !staged && k.state().snapshot != snapshot;
    let found = round(&mut kit, preset, answered).unwrap_or_else(|| {
        settle(&mut kit);
        round(&mut kit, preset, |_| false).expect("a round")
    });
    if found.is_empty() {
        return found;
    }
    // A problem counts when a second round, the screen let settle, finds it too (BUG-164): a
    // Tab problem of the screen's own shows every time, while a late answer of the demo core
    // under a loaded check redraws the screen once («send-mixed-changed: focus lost after
    // «Wallet password»», 1 of 8 sweeps run at once, after the wait for the focus).
    settle(&mut kit);
    let again = round(&mut kit, preset, |_| false).expect("a round");
    let (confirmed, once): (Vec<_>, Vec<_>) = found
        .into_iter()
        .partition(|f| again.iter().any(|a| kind(a) == kind(f)));
    // Not lost silently (BUG-164 r1, should 1): a problem only the first round found is printed,
    // and the check script counts these lines in its report, so one that keeps coming back on a
    // screen shows across checks. Written to stderr itself: libtest keeps an `eprintln!` of a
    // test that passed to itself.
    for finding in &once {
        use std::io::Write as _;
        let _ = writeln!(
            std::io::stderr(),
            "tab sweep: {preset}: once, not again: {finding}"
        );
    }
    confirmed
}

/// How long a Tab's focus may take to land before it counts as lost (BUG-164).
const FOCUS_SETTLES: std::time::Duration = std::time::Duration::from_millis(1500);

/// After a press of Tab, frames until a widget has the focus, for at most [`FOCUS_SETTLES`] —
/// by time, not by a count of frames (BUG-120). Under a loaded check the widget Tab moved to
/// may be drawn a frame late (a menu or a hint area measured unseen on its first frame), and
/// two frames were not always enough: «create: focus lost after «Hide»», «send-qr-menu: after
/// «To»» failed 2 checks of 3 and passed alone (BUG-164). A focus really lost stays lost: egui
/// gives it back to no one by itself.
fn settle_focus(kit: &mut Kit) {
    let until = std::time::Instant::now() + FOCUS_SETTLES;
    while kit.ctx.memory(|m| m.focused().is_none()) && std::time::Instant::now() < until {
        kit.run_steps(1);
    }
}

/// One Tab round of `preset`; `None` when `moved` said, after a press, that the core answered.
fn round(kit: &mut Kit, preset: &str, moved: impl Fn(&Kit) -> bool) -> Option<Vec<String>> {
    let start = place(kit);
    let inventory = std::env::var_os("EVOLITE_TAB_INVENTORY").is_some();
    if inventory {
        eprintln!("tab-round | {preset} | {start}");
    }
    let mut found: Vec<String> = Vec::new();
    let mut note = |problem: String| {
        let kind = problem
            .split(" after ")
            .next()
            .unwrap_or_default()
            .to_owned();
        if !found.iter().any(|f| f.starts_with(&kind)) {
            found.push(problem);
        }
    };
    let mut first: Option<egui::Id> = None;
    let mut last = String::from("the start");
    for press in 0..PRESSES {
        tab(kit, false);
        settle_focus(kit);
        if moved(kit) {
            return None;
        }
        if place(kit) != start {
            println!(
                "  ({preset}: went on by itself after «{last}»: {start} → {})",
                place(kit)
            );
            break;
        }
        let id = kit.ctx.memory(|m| m.focused());
        // Read role and name from the same focused node of this completed frame.
        match (id, focused_node(kit)) {
            (None, _) => note(format!("{preset}: focus lost after «{last}»")),
            (Some(_), None) => note(format!(
                "{preset}: focus on a widget missing from the tree after «{last}»"
            )),
            (Some(_), Some(node)) => {
                let node = node.accesskit_node();
                let role = node.role();
                let name = node.label().unwrap_or_default();
                if inventory {
                    eprintln!(
                        "tab-stop | {preset} | {press} | {:?} | {:?} | {name}",
                        node.id(),
                        role
                    );
                }
                if name.is_empty() {
                    note(format!(
                        "{preset}: a nameless Tab stop ({:?}) after «{last}»",
                        role
                    ));
                } else {
                    last = name;
                }
            }
        }
        // Round once: back at the first widget Tab reached.
        match (first, id) {
            (None, Some(id)) => first = Some(id),
            (Some(start), Some(id)) if id == start && press > 0 => break,
            _ => {}
        }
    }
    Some(found)
}

#[test]
fn tab_never_loses_the_focus_on_any_screen() {
    let found: Vec<String> = NAMES
        .iter()
        .flat_map(|p| {
            sweep(p, false).into_iter().chain(
                sweep(p, true)
                    .into_iter()
                    .map(|f| format!("Advanced · {f}")),
            )
        })
        .collect();
    println!("Tab sweep, {} presets:", NAMES.len());
    for f in &found {
        println!("  {f}");
    }
    let new: Vec<&String> = found.iter().filter(|f| !known(f)).collect();
    // One line each that the check's report keeps (it keeps «error» lines): the preset is named
    // even when the round passes alone and fails only under load.
    for f in &new {
        eprintln!("error: Tab sweep: {f}");
    }
    let fixed: Vec<&&str> = KNOWN
        .iter()
        .filter(|k| !found.iter().any(|f| kind(f) == kind(k)))
        .chain(
            KNOWN_EVERYWHERE
                .iter()
                .filter(|k| !found.iter().any(|f| f.contains(*k))),
        )
        .collect();
    assert!(
        new.is_empty() && fixed.is_empty(),
        "new Tab problems on {}: {new:#?}\nfixed, take them off KNOWN: {fixed:#?}",
        new.iter()
            .map(|f| f.split(':').next().unwrap_or(f))
            .collect::<Vec<_>>()
            .join(", ")
    );
}

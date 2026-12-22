//! The whole app on the demo core, driven like a person drives it: the pointer moves over the
//! words and presses, Tab and Enter go to the window, and widgets are found by what a screen
//! reader hears (AccessKit). Nothing is drawn to pixels and no window opens (egui_kittest
//! without `snapshot`/`wgpu`). docs/architecture/kittest.md, skill `evolite-kittest`.
//!
//! Each test opens the app as `evolite --screen <preset> --lang <code>` opens it, holds the
//! one-app turn ([`demo_app`]) to its end and reads the app's own state where the screen's
//! answer is not in the tree.

mod add_collection;
mod add_name;
mod address_solid;
mod addresses;
mod advanced;
mod alignment;
mod amount_marks;
mod amounts;
mod app_access;
mod app_connect;
mod as_known;
mod backup_file;
mod broken_channel;
mod bugs;
mod calm_states;
mod card;
mod coins;
pub(super) use coins::HeldCoinReply;
mod collection_filter;
mod collection_grid;
mod contact_card;
mod contact_resend;
mod contact_search;
mod contacts_needs;
mod contacts_privacy;
mod contested_names;
mod core_known;
#[cfg(feature = "real")]
mod credit_demo;
mod credits_after;
mod dialog_keys;
mod dialog_scroll;
mod private_contacts;
#[cfg(feature = "real")]
mod qa_login;
pub(super) use dialog_scroll::observe_dialog_checkpoint;
mod dialogs;
mod earlier_addresses;
mod fee_choice;
mod fiat;
mod focus;
mod fund_address;
mod give_up;
mod history;
mod identity_from_pool;
mod identity_keys;
mod identity_picker;
mod identity_pool;
mod imgur;
// The helpers the test files share (`use super::*` brings them in with the rest).
mod budget;
mod budget_proposal;
#[cfg(feature = "credit-test-transport")]
mod credit_retry;
mod kit;
mod layout;
mod loading;
mod lock_coins;
mod lock_shortcut;
mod login;
mod low_login;
mod low_menu;
mod many_recipients;
mod map;
mod masternode_registration;
mod masternodes;
mod message;
mod missing_keys;
mod mixed;
mod mixed_to_platform;
mod mixing_day;
mod modes;
mod mono_addresses;
mod name_suggest;
mod name_waiting;
mod network_switch;
mod new_identity;
mod no_identity;
mod notes;
mod onboarding;
mod paid_once;
mod passphrase;
mod password_reveal;
mod pause;
mod phrase_tree;
mod phrase_words;
mod plain_statuses;
mod pool_levels;
mod pool_moves;
mod pool_progress;
mod proposals;
mod qr;
mod receive_label;
mod resend;
mod scrolling;
mod secret_input;
mod secret_lock;
mod send;
mod send_back;
mod set_aside;
mod settings_apps;
mod signed_summaries;
mod smallest_window;
pub(in crate::app) use smallest_window::WordReplies;
mod spend;
mod spend_flows;
mod spoken_words;
mod summary;
mod sync;
mod sync_ends;
mod tab_sweep;
mod tax_category;
mod token_actions;
mod token_manage;
mod token_windows;
mod tokens;
mod top_up_twice;
#[path = "../../../../../tests/reliability/ui_races/ui.rs"]
pub(crate) mod ui_races;
mod update_check;
mod voting;
mod w10_copy;
mod wallets;
mod workshop;
mod xpub;

use super::App;
use crate::cli::Launch;
use egui::Key;
use egui::accesskit::Role;
use egui_kittest::Harness;
use egui_kittest::kittest::{By, NodeT, Queryable};
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, Instant};

use kit::*;

pub(super) type Kit = Harness<'static, App>;

/// All demo boundary traffic in order. Retain only the diagnostic vocabulary,
/// never payloads. Snapshot/progress events have no diagnostic answer.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum DemoEntry {
    Sent(&'static str),
    Answer(&'static str, &'static str),
    Event(std::mem::Discriminant<evolite_api::Event>),
}

fn demo_log(kit: &Kit) -> std::cell::Ref<'_, Vec<DemoEntry>> {
    let core = &kit.state().core;
    core.traffic.borrow()
}

/// Only commands issued after the visit began count. A stale, failed or
/// unmatched reply cannot stand in for the answer to the new request.
fn answered_since(
    log: &[DemoEntry],
    start: usize,
    command: &str,
    what: evolite_api::DoneWhat,
) -> bool {
    let mut pending = 0;
    let mut answered = false;
    for &entry in &log[start..] {
        match entry {
            DemoEntry::Sent(name) if name == command => pending += 1,
            DemoEntry::Answer(name, result) if name == what.as_str() => {
                if pending == 0 || result != "ok" {
                    return false;
                }
                pending -= 1;
                answered = true;
            }
            _ => {}
        }
    }
    answered && pending == 0
}

#[test]
fn the_second_visit_needs_its_own_successful_reply() {
    use evolite_api::DoneWhat;
    let request = DemoEntry::Sent("read_identity_keys");
    let ok = DemoEntry::Answer("keys-read", "ok");
    let failed = DemoEntry::Answer("keys-read", "failed");
    let second =
        |log: &[DemoEntry]| answered_since(log, 2, "read_identity_keys", DoneWhat::KeysRead);
    assert!(!second(&[request, ok]));
    assert!(!second(&[request, ok, request]));
    assert!(!second(&[request, ok, ok, request]));
    assert!(!second(&[request, ok, request, failed]));
    assert!(second(&[request, ok, request, ok]));
}

/// Record actual dispatches from the first frame; never store command contents.
pub(crate) struct TestCore {
    inner: evolite_core::Core,
    wake: std::sync::mpsc::Receiver<()>,
    traffic: std::cell::RefCell<Vec<DemoEntry>>,
    started_operation: std::cell::Cell<bool>,
    unlock_dispatches: std::cell::Cell<u64>,
    spend_dispatches: std::cell::Cell<u64>,
    // Hold only credit-paid contact writes in tests that supply numbered answers.
    hold_credit_contact: std::cell::Cell<bool>,
    public_contact_error: std::cell::Cell<Option<(u64, evolite_api::CoreError)>>,
    proof_retry_dispatches: std::cell::Cell<u64>,
    #[cfg(feature = "credit-test-transport")]
    credit_transport: std::cell::RefCell<Option<evolite_core::OfflineCreditTransport>>,
}

impl TestCore {
    pub(super) fn new(inner: evolite_core::Core, wake: std::sync::mpsc::Receiver<()>) -> Self {
        Self {
            inner,
            wake,
            traffic: Default::default(),
            started_operation: Default::default(),
            unlock_dispatches: Default::default(),
            spend_dispatches: Default::default(),
            hold_credit_contact: Default::default(),
            public_contact_error: Default::default(),
            proof_retry_dispatches: Default::default(),
            #[cfg(feature = "credit-test-transport")]
            credit_transport: Default::default(),
        }
    }

    /// One wake permits a frame. Callers still check the actual response and repaint.
    fn wait_for_event(&self, timeout: Duration) {
        let _ = self.wake.recv_timeout(timeout);
    }

    pub(crate) fn events(&self) -> Vec<evolite_api::Event> {
        use evolite_core::diag::{Record, answer};
        let events = self.take_events();
        self.traffic
            .borrow_mut()
            .extend(events.iter().map(|event| match answer(event) {
                Some(Record::Answer { what, outcome }) => DemoEntry::Answer(what, outcome),
                _ => DemoEntry::Event(std::mem::discriminant(event)),
            }));
        events
    }

    fn take_events(&self) -> Vec<evolite_api::Event> {
        #[cfg(feature = "credit-test-transport")]
        if let Some(transport) = self.credit_transport.borrow_mut().as_mut() {
            let mut events = self.inner.events();
            events.extend(transport.events());
            return events;
        }
        let mut events = self.inner.events();
        if let Some((ask, error)) = self.public_contact_error.take() {
            events.push(evolite_api::Event::Done {
                what: evolite_api::DoneWhat::Contact,
                result: Err(error),
                ask: Some(ask),
            });
        }
        events
    }

    pub(crate) fn send(&self, command: evolite_api::Command) {
        use evolite_api::Command;
        if matches!(command, Command::Unlock { .. }) {
            self.unlock_dispatches.set(self.unlock_dispatches.get() + 1);
        }
        if matches!(command, Command::Spend { .. }) {
            self.spend_dispatches.set(self.spend_dispatches.get() + 1);
        }
        if matches!(
            command,
            Command::BudgetRefresh {
                retry_failed_proofs: true,
                ..
            }
        ) {
            self.proof_retry_dispatches
                .set(self.proof_retry_dispatches.get() + 1);
        }
        if matches!(
            command,
            Command::CreateWallet { .. } | Command::Spend { .. }
        ) {
            self.started_operation.set(true);
        }
        if self.hold_credit_contact.get()
            && matches!(&command, Command::Spend {
                op: evolite_api::Spend::AddContact { terms, .. } | evolite_api::Spend::AcceptContact { terms },
                ..
            } if terms.payer == evolite_api::ContactPayer::IdentityCredits)
        {
            return;
        }
        #[cfg(feature = "credit-test-transport")]
        if let Command::Spend {
            op:
                evolite_api::Spend::Send {
                    id,
                    from: evolite_api::Source::Credits,
                    to,
                    amount,
                    ..
                },
            ..
        } = &command
            && let Some(transport) = self.credit_transport.borrow_mut().as_mut()
        {
            transport.confirm(*id, to, *amount);
            return;
        }
        self.traffic
            .borrow_mut()
            .push(DemoEntry::Sent(evolite_core::diag::command_name(&command)));
        self.inner.send(command);
    }
}

/// App tests take turns: the interface language and the capture request are per thread now,
/// but the network and the core and art threads are one per process.
static ONE_APP: Mutex<()> = Mutex::new(());

/// The thread that took [`ONE_APP`] last (through [`take_turn`]).
static TURN_HOLDER: Mutex<Option<std::thread::ThreadId>> = Mutex::new(None);
static TURN_CHANGED: std::sync::Condvar = std::sync::Condvar::new();

/// This test's turn at the app. A test that still holds its turn and asks for another would
/// wait for itself forever ('s test hung three hours): that panics at once, saying so.
/// Another test's turn is waited for as long as it takes — a turn ends with its test, which
/// gives up after [`PATIENCE`] at each wait.
pub(super) fn take_turn() -> MutexGuard<'static, ()> {
    let me = std::thread::current().id();
    match ONE_APP.try_lock() {
        Ok(turn) => return held_by(turn, me),
        Err(std::sync::TryLockError::Poisoned(e)) => return held_by(e.into_inner(), me),
        Err(std::sync::TryLockError::WouldBlock) => {}
    }
    // A previous owner may see its own ID while the new holder is entering held_by.
    // Listen for that handoff. A genuine recursive acquisition retains its diagnostic.
    let holder = TURN_HOLDER.lock().unwrap_or_else(|e| e.into_inner());
    let (holder, _) = TURN_CHANGED
        .wait_timeout_while(holder, Duration::from_secs(1), |id| *id == Some(me))
        .unwrap_or_else(|e| e.into_inner());
    assert_ne!(
        *holder,
        Some(me),
        "ONE_APP is still held: drop the previous app (its _turn) before opening another"
    );
    drop(holder);
    held_by(ONE_APP.lock().unwrap_or_else(|e| e.into_inner()), me)
}

fn held_by(turn: MutexGuard<'static, ()>, me: std::thread::ThreadId) -> MutexGuard<'static, ()> {
    *TURN_HOLDER.lock().unwrap_or_else(|e| e.into_inner()) = Some(me);
    TURN_CHANGED.notify_all();
    turn
}

/// Each fixture builds a fresh context and atlas. Reuse just the immutable font file
/// data for the current language, separately for its normal and language-picker sets.
/// Dropping the previous language bounds large CJK files in multilingual tests.
pub(super) fn install_fixture_fonts(ctx: &egui::Context, lang: crate::i18n::Lang, names: bool) {
    type Sets = std::collections::HashMap<(crate::i18n::Lang, bool), (egui::FontDefinitions, u8)>;
    thread_local! { static FONTS: std::cell::RefCell<Sets> = Default::default(); }
    FONTS.with_borrow_mut(|sets| {
        sets.retain(|(cached, _), _| *cached == lang);
        let prepared = sets
            .entry((lang, names))
            .or_insert_with(|| crate::theme::definitions(lang, names, true));
        crate::theme::apply_prepared_fonts(ctx, prepared.clone());
    });
}

/// The app as `evolite --screen <preset> --lang <lang>` starts it — the demo core, dark,
/// 1024×768 — once the core's first snapshot is on screen. Keep the turn to the end of the
/// test: `let (_turn, mut kit) = …` (not `_`).
pub(super) fn demo_app(preset: &str, lang: &str) -> (MutexGuard<'static, ()>, Kit) {
    demo_app_with_args(preset, lang, &[])
}

pub(super) fn demo_app_with_args(
    preset: &str,
    lang: &str,
    extra: &[&str],
) -> (MutexGuard<'static, ()>, Kit) {
    let turn = take_turn();
    let args: Vec<String> = ["--screen", preset, "--lang", lang]
        .iter()
        .chain(extra.iter())
        .map(|s| s.to_string())
        .collect();
    // This machine's last network chosen is not the test's.
    let launch = Launch::from_args_with(&args, |_| None);
    assert!(
        matches!(launch.core, crate::cli::CoreChoice::Mock),
        "a preset opens the demo"
    );
    let mut kit = Harness::builder()
        .with_size(egui::vec2(1024.0, 768.0))
        .build_eframe(|cc| App::with_art(cc, launch, evolite_core::ArtOptions::off()));
    // The core answers on its own thread.
    wait_for(&mut kit, "first snapshot from the demo core", |kit| {
        kit.state().snapshot.is_some()
    });
    // The app's fonts take effect a frame after they are installed.
    kit.run_steps(3);
    (turn, kit)
}

/// How long a test waits for the demo core, which answers on its own thread. Generous: a check
/// with several builds on the machine can keep that thread off the CPU for seconds.
/// Waits are bounded by time, never by a count of frames: under load a frame takes longer, and
/// a frame without load passes before the core has had a turn.
pub(super) const PATIENCE: Duration = Duration::from_secs(20);

/// A series window's plan is here: its «N records» and its fee («× ≈ …»), which comes after
/// them (: the credits say «calculating…» until then).
pub(super) fn wait_for_plan(kit: &mut Kit, records: &str) {
    wait_for(kit, "the plan", |kit| {
        has_words(kit, records) && has_words(kit, "× ≈")
    });
}

/// Frames, without any input, until `done` (at most `patience`): the core answers on its own
/// thread.
pub(super) fn wait_for_within(
    kit: &mut Kit,
    what: &str,
    patience: Duration,
    done: impl Fn(&Kit) -> bool,
) {
    let started = Instant::now();
    while !done(kit) {
        assert!(started.elapsed() < patience, "no {what}");
        kit.state().core.wait_for_event(Duration::from_millis(5));
        kit.step();
    }
}

/// Frames, without any input, until `done` (at most [`PATIENCE`]): the core answers on its own
/// thread.
pub(super) fn wait_for(kit: &mut Kit, what: &str, done: impl Fn(&Kit) -> bool) {
    wait_for_within(kit, what, PATIENCE, done);
}

/// Wait for the current action to finish, then render from its result. The caller checks
/// the contents of that frame separately, so a wrong result produces a direct assertion.
fn wait_for_frame(kit: &mut Kit, what: &str, current: impl Fn(&Kit) -> bool) {
    wait_for(kit, what, &current);
    let before = kit.ctx.cumulative_pass_nr();
    kit.step();
    assert!(
        kit.ctx.cumulative_pass_nr() > before && current(kit),
        "{what}: result changed before the fresh frame"
    );
}

/// Frames until the demo core has sent nothing new for half a second (at most [`PATIENCE`]):
/// what a screen asked for when it opened has come and is drawn. For a test that reads the
/// screen first and compares it later. Not for the staged first sync, which never
/// stops before it is done.
pub(super) fn settle(kit: &mut Kit) {
    const QUIET: Duration = Duration::from_millis(500);
    let started = Instant::now();
    let mut quiet_since = Instant::now();
    let mut last = kit.state().snapshot.clone();
    while quiet_since.elapsed() < QUIET {
        assert!(
            started.elapsed() < PATIENCE,
            "the demo core never went quiet"
        );
        std::thread::sleep(Duration::from_millis(5));
        kit.step();
        let current = &kit.state().snapshot;
        if current != &last {
            last.clone_from(current);
            quiet_since = Instant::now();
        }
    }
    // Drawn from the last snapshot and laid out.
    kit.run_steps(2);
}

/// Prepare the initial fixture at this viewport, preserving the original observation
/// for a source, transition or geometry the fixture cannot positively identify.
pub(super) fn settled_preset(kit: &mut Kit, preset: &str, size: egui::Vec2) {
    smallest_window::startup_frame(kit, preset, size, settle);
}

/// Puts `edit` into the app (most often its snapshot) and draws, until `frames` frames in a row
/// were drawn from the edited snapshot and the last of them shows `seen` (at most
/// [`PATIENCE`]); `edit` is put in again before each frame.
///
/// A snapshot from the demo core waiting when a frame starts puts the core's own values back over
/// the test's. So the answers that came meanwhile are taken first, as a frame takes them, and
/// only then `edit` is put in: a snapshot can beat it only in the instant between the two, and
/// then the frame does not count. Checks made after the call see a frame drawn from
/// the edit.
pub(super) fn show_edited(
    kit: &mut Kit,
    frames: usize,
    what: &str,
    edit: impl Fn(&mut App),
    seen: impl Fn(&Kit) -> bool,
) {
    let started = Instant::now();
    let mut kept = 0;
    loop {
        let ctx = kit.ctx.clone();
        kit.state_mut().take_events(&ctx);
        edit(kit.state_mut());
        let edited = kit.state().snapshot.clone();
        kit.step();
        kept = if kit.state().snapshot == edited {
            kept + 1
        } else {
            0
        };
        if kept >= frames && seen(kit) {
            return;
        }
        assert!(started.elapsed() < PATIENCE, "not shown: {what}");
        std::thread::sleep(Duration::from_millis(2));
    }
}

/// `frames` frames, each drawn with `edit` put in after the core's answers that came — the
/// way [`show_edited`] puts it in, for a test that counts its frames or acts between them
pub(super) fn draw_edited(kit: &mut Kit, frames: usize, edit: impl Fn(&mut App)) {
    for _ in 0..frames {
        let ctx = kit.ctx.clone();
        kit.state_mut().take_events(&ctx);
        edit(kit.state_mut());
        kit.step();
    }
}

/// The tests' own edits of the snapshot that need not go through [`show_edited`],
/// [`show_wallet_edited`] or [`draw_edited`] — `(file, function, why)`. Empty: every edit does.
const DIRECT_SNAPSHOT_EDITS: &[(&str, &str, &str)] = &[];

/// Guard: a test edits the snapshot only through the helpers above. An
/// edit made once and drawn later is undone by a snapshot the demo core sends meanwhile, and
/// under a loaded check that failed tests at random (and). A new
/// direct edit (`kit.state_mut().snapshot…`) fails here with its file and function; one that
/// must stay goes into [`DIRECT_SNAPSHOT_EDITS`] with its reason, and a listed one gone fails too.
#[test]
fn snapshot_edits_go_through_the_helpers() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/app/ui_tests");
    let needle: String = ["state_mut()", ".snapshot"].concat();
    let binding: String = ["=kit.", "state_mut();"].concat();
    let mut found: Vec<(String, String)> = Vec::new();
    let mut files: Vec<_> = std::fs::read_dir(&dir)
        .expect("the tests' folder")
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "rs"))
        .filter(|p| p.file_name().is_some_and(|n| n != "mod.rs"))
        .collect();
    files.sort();
    for path in files {
        let text = std::fs::read_to_string(&path).expect("a test file");
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        // Without the spaces and line breaks, with where each kept character stood.
        let (compact, at): (String, Vec<usize>) = text
            .char_indices()
            .filter(|(_, c)| !c.is_whitespace())
            .map(|(i, c)| (c, i))
            .unzip();
        let starts: Vec<usize> = compact.char_indices().map(|(i, _)| i).collect();
        let place = |k: usize| {
            let char_no = starts.binary_search(&k).expect("a char boundary");
            enclosing_fn(&text[..at[char_no]])
        };
        for (k, _) in compact.match_indices(&needle) {
            found.push((name.clone(), place(k)));
        }
        // Through a binding (review M1): `let app = kit.state_mut;`, then `app.snapshot` in
        // the same function.
        for (k, _) in compact.match_indices(&binding) {
            let Some(var) = compact[..k]
                .rsplit_once("let")
                .map(|(_, v)| v.trim_start_matches("mut").to_owned())
                .filter(|v| !v.is_empty() && v.chars().all(|c| c.is_alphanumeric() || c == '_'))
            else {
                continue;
            };
            let func = place(k);
            let uses = format!("{var}.snapshot");
            let edits = compact[k..]
                .match_indices(&uses)
                .any(|(j, _)| place(k + j) == func);
            if edits {
                found.push((name.clone(), func));
            }
        }
    }
    let listed: Vec<(String, String)> = DIRECT_SNAPSHOT_EDITS
        .iter()
        .map(|(f, n, _)| (f.to_string(), n.to_string()))
        .collect();
    let new: Vec<_> = found.iter().filter(|f| !listed.contains(f)).collect();
    assert!(
        new.is_empty(),
        "snapshot edited directly — use show_edited / show_wallet_edited / draw_edited, or list it with its reason: {new:?}"
    );
    let gone: Vec<_> = listed.iter().filter(|l| !found.contains(l)).collect();
    assert!(gone.is_empty(), "listed but no longer there: {gone:?}");
}

/// The name of the last `fn` declared in `before`: the function a position is in.
fn enclosing_fn(before: &str) -> String {
    before
        .match_indices("fn ")
        .filter(|(i, _)| *i == 0 || before[..*i].ends_with(char::is_whitespace))
        .last()
        .map(|(i, _)| {
            before[i + 3..]
                .split(|c: char| !(c.is_alphanumeric() || c == '_'))
                .next()
                .unwrap_or_default()
                .to_owned()
        })
        .unwrap_or_default()
}

/// [`show_edited`] for the wallet in the snapshot (none: nothing to edit).
pub(super) fn show_wallet_edited(
    kit: &mut Kit,
    frames: usize,
    what: &str,
    edit: impl Fn(&mut evolite_api::Wallet),
    seen: impl Fn(&Kit) -> bool,
) {
    show_edited(
        kit,
        frames,
        what,
        |app| {
            if let Some(w) = app.snapshot.as_mut().and_then(|s| s.wallet.as_mut()) {
                edit(w);
            }
        },
        seen,
    );
}

/// A test asking for a second turn while it holds the first is told so, not left
/// waiting for itself.
#[test]
fn a_second_turn_in_one_test_panics_saying_why() {
    let _turn = take_turn();
    let again = std::panic::catch_unwind(take_turn).expect_err("a second turn");
    let why = again
        .downcast_ref::<String>()
        .cloned()
        .or_else(|| again.downcast_ref::<&str>().map(|s| s.to_string()))
        .unwrap_or_default();
    assert!(why.contains("drop the previous app (its _turn)"), "{why}");
}

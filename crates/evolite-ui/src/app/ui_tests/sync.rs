//! What the sync says while it runs — a number only for a stage the core can
//! count, and a name for the step after the masternode lists.

use super::{
    Kit, demo_app, draw_edited, has_text, has_words, settled_preset, show_edited, tab_to, wait_for,
    wait_for_frame,
};
use crate::screens::sidebar::RailMark;
use egui_kittest::kittest::{NodeT, Queryable};
use evolite_api::SyncStage;

/// Puts the sync at `stage`, `progress` into what the app shows, draws, and checks `seen` on that
/// same frame — again while it does not hold. The staged first sync of the demo core sends a
/// snapshot every 250 ms tick; under load every frame is longer than a tick: see
/// [`show_edited`].
fn shows_stage(
    kit: &mut Kit,
    stage: SyncStage,
    progress: Option<f32>,
    what: &str,
    seen: impl Fn(&Kit) -> bool,
) {
    show_edited(
        kit,
        1,
        what,
        |app| {
            let sync = &mut app.snapshot.as_mut().expect("a snapshot").sync;
            sync.stage = stage;
            sync.progress = progress;
            sync.core_peers = 3;
            sync.error = None;
            sync.minutes_left = None;
        },
        seen,
    );
}

/// The sync stopped at the filters with «No Core nodes answer», until `seen`.
fn stopped(kit: &mut Kit, what: &str, seen: impl Fn(&Kit) -> bool) {
    show_edited(
        kit,
        1,
        what,
        |app| {
            let sync = &mut app.snapshot.as_mut().expect("a snapshot").sync;
            sync.stage = SyncStage::Filters;
            sync.error = Some("No Core nodes answer".into());
        },
        seen,
    );
}

/// What the sync card in the sidebar says to a screen reader (a label: its words are its value): all of it, as painted.
fn sync_card(kit: &Kit) -> String {
    kit.query_all_by(|n| {
        n.value()
            .is_some_and(|l| l.ends_with("Core nodes") || l.ends_with(" Core"))
    })
    .next()
    .and_then(|n| n.accesskit_node().value())
    .unwrap_or_else(|| panic!("no sync card"))
}

/// A stage the core counts says how far it is; one it cannot count (the masternode
/// lists move only when they are done) says no number — not «0 %», not «100 %».
#[test]
fn the_sync_card_gives_a_percent_only_for_what_is_counted() {
    let (_turn, mut kit) = demo_app("overview", "en");
    full_menu(&mut kit);
    for (stage, progress, said) in [
        (
            SyncStage::Headers,
            Some(0.47),
            "Block headers · 47 % · 3 Core nodes",
        ),
        (
            SyncStage::Masternodes,
            None,
            "Masternode lists · 3 Core nodes",
        ),
        (
            SyncStage::Connecting,
            None,
            "Looking for network nodes · 3 Core nodes",
        ),
    ] {
        shows_stage(&mut kit, stage, progress, said, |k| sync_card(k) == said);
    }
}

/// After the lists come, the card names the step — the quorums are checked — in the
/// interface language, with no «100 %» standing.
#[test]
fn after_the_masternode_lists_the_card_names_the_quorum_check() {
    let (_turn, mut kit) = demo_app("overview", "ru");
    full_menu(&mut kit);
    shows_stage(
        &mut kit,
        SyncStage::Quorums,
        None,
        "the quorum check",
        |k| sync_card(k).starts_with("Проверка кворумов мастернод · "),
    );
    assert!(!sync_card(&kit).contains('%'), "{}", sync_card(&kit));
}

/// On the first sync (onboarding O6): the same — no number and no bar standing for a
/// stage with nothing to count, the number for one that has it. The demo core moves this sync
/// on its own, so each check is made on the frame that shows what the test put in.
#[test]
fn the_first_sync_gives_a_percent_only_for_what_is_counted() {
    let (_turn, mut kit) = demo_app("sync", "en");
    let percent_on_quorums = |k: &Kit| {
        k.query_all_by(|n| {
            n.value()
                .is_some_and(|v| v.starts_with("Checking masternode quorums ·") && v.contains('%'))
        })
        .any(|_| true)
    };
    shows_stage(
        &mut kit,
        SyncStage::Quorums,
        None,
        "the quorum check",
        |k| has_text(k, "Checking masternode quorums"),
    );
    assert!(!percent_on_quorums(&kit), "no percent on the quorum check");
    shows_stage(
        &mut kit,
        SyncStage::Filters,
        Some(0.25),
        "the filters at 25 %",
        |k| has_text(k, "Block filters · 25 %"),
    );
}

/// A window wide enough for the full menu: the card with its words (the rail has the mark
/// alone).
fn full_menu(kit: &mut Kit) {
    kit.set_size(egui::vec2(1280.0, 800.0));
    kit.run_steps(2);
}

/// What the rail's mark showed in the last frame and whether it asked for a frame soon.
fn rail_mark(kit: &Kit) -> (RailMark, bool) {
    crate::screens::sidebar::rail_mark_shown(&kit.ctx).expect("the rail's mark")
}

/// The system's animations on or off, as the app read them (for the next 3 s).
fn system_motion(kit: &mut Kit, on: bool) {
    kit.state_mut().system_motion = Some((std::time::Instant::now(), on));
}

/// What the rail's sync status says to a screen reader.
fn rail_status(kit: &Kit) -> String {
    kit.query_all_by_role(egui::accesskit::Role::Status)
        .next()
        .and_then(|n| n.accesskit_node().value())
        .unwrap_or_else(|| panic!("no sync status in the rail"))
}

/// AC-D1, AC-D2, AC-D5: in the rail (1024 wide) the block moves while sync goes and asks
/// for frames; the reader hears «stage · percent · …»; once done the full logo, still,
/// with no more frames.
#[test]
fn the_rail_mark_moves_while_it_syncs_and_stands_full_when_done() {
    let (_turn, mut kit) = demo_app("overview", "en");
    system_motion(&mut kit, true);
    let moving = |k: &Kit| {
        matches!(
            rail_mark(k),
            (
                RailMark::Block {
                    dim: false,
                    stopped: false,
                    ..
                },
                true
            )
        )
    };
    shows_stage(
        &mut kit,
        SyncStage::Filters,
        Some(0.64),
        "the block moving",
        moving,
    );
    assert_eq!(rail_status(&kit), "Block filters · 64 % · 3 Core nodes");
    // A frame of the harness is 0.25 s of the app's time.
    let before = rail_mark(&kit).0;
    shows_stage(
        &mut kit,
        SyncStage::Filters,
        Some(0.64),
        "the block moved on",
        |k| moving(k) && rail_mark(k).0 != before,
    );
    // Done: the block goes home in 400 ms, then the full logo and no frames.
    shows_stage(&mut kit, SyncStage::Done, Some(1.0), "done", |_| true);
    assert!(
        matches!(rail_mark(&kit), (RailMark::Block { dim: false, .. }, true)),
        "on its way home first: {:?}",
        rail_mark(&kit)
    );
    let mut frames = 0;
    while rail_mark(&kit) != (RailMark::Done, false) {
        frames += 1;
        assert!(frames <= 3, "not done in 400 ms: {:?}", rail_mark(&kit));
        shows_stage(&mut kit, SyncStage::Done, Some(1.0), "done", |_| true);
    }
    // Still from now on: no more frames asked for.
    shows_stage(&mut kit, SyncStage::Done, Some(1.0), "done", |_| true);
    assert_eq!(rail_mark(&kit), (RailMark::Done, false));
    assert!(
        // R-7: the block's number is the advanced user's; «Synced» either way.
        rail_status(&kit).starts_with("Synced"),
        "{}",
        rail_status(&kit)
    );
}

/// AC-D4: the system's animations off — nothing moves and no frames are asked for: «e»
/// at 55 % and the block by the stage's percent; at the end the full logo at once.
#[test]
fn with_the_systems_animations_off_the_rail_mark_stands_still() {
    let (_turn, mut kit) = demo_app("overview", "en");
    system_motion(&mut kit, false);
    let still = (
        RailMark::Block {
            dim: true,
            x: crate::screens::sidebar::block_still(Some(0.64)),
            alpha: 1.0,
            stopped: false,
        },
        false,
    );
    shows_stage(
        &mut kit,
        SyncStage::Filters,
        Some(0.64),
        "still at 60 %",
        |k| rail_mark(k) == still,
    );
    shows_stage(&mut kit, SyncStage::Done, Some(1.0), "done at once", |k| {
        rail_mark(k) == (RailMark::Done, false)
    });
}

/// AC-D3: a stop — the danger block halfway, still; the reader hears why.
#[test]
fn a_stopped_sync_shows_in_the_rail() {
    let (_turn, mut kit) = demo_app("overview", "en");
    system_motion(&mut kit, true);
    stopped(&mut kit, "the stop in the rail", |k| {
        matches!(rail_mark(k), (RailMark::Block { stopped: true, .. }, false))
    });
    assert!(matches!(
        rail_mark(&kit),
        (RailMark::Block { stopped: true, .. }, false)
    ));
    assert_eq!(
        rail_status(&kit),
        "The sync stopped · No Core nodes answer · resync in Settings › Network and nodes"
    );
}

/// Before the first headers, a failed client, a fresh start and the first peers all
/// reach the UI as Connecting. Only the error distinguishes a stop from a search.
#[test]
fn a_retry_clears_the_stop_without_duplicating_the_sync_action() {
    use crate::screens::sidebar::Bar;

    let (_turn, mut kit) = demo_app("settings", "en");
    kit.state_mut().settings.section = crate::screens::settings::Section::Network;
    kit.state_mut().settings.set("advanced", true);
    kit.run_steps(3);

    for (error, peers, said) in [
        (
            Some("No Core nodes answer"),
            0,
            "The sync stopped · No Core nodes answer · resync in Settings › Network and nodes",
        ),
        (None, 0, "Looking for network nodes · 0 Core nodes"),
        (None, 3, "Looking for network nodes · 3 Core nodes"),
    ] {
        // The core can publish the same snapshot again without a user action.
        for _ in 0..2 {
            system_motion(&mut kit, true);
            show_edited(
                &mut kit,
                1,
                said,
                |app| {
                    let sync = &mut app.snapshot.as_mut().expect("a snapshot").sync;
                    sync.stage = SyncStage::Connecting;
                    sync.error = error.map(str::to_owned);
                    sync.core_peers = peers;
                    sync.progress = None;
                    sync.minutes_left = None;
                    sync.platform.clear();
                },
                |_| true,
            );
            assert_eq!(rail_status(&kit), said);
            assert_eq!(
                kit.query_all_by_role(egui::accesskit::Role::Status).count(),
                1
            );
            assert_eq!(super::buttons(&kit, "Sync again"), 1);
            assert!(kit.state().settings.resync.is_none());
            if error.is_some() {
                assert!(matches!(card_now(&kit).bar, Bar::Stopped(_)));
                assert!(matches!(
                    rail_mark(&kit),
                    (RailMark::Block { stopped: true, .. }, false)
                ));
            } else {
                assert_eq!(card_now(&kit).bar, Bar::Running);
                assert!(moving(&kit));
            }
        }
    }
}

/// AC-D6: the full menu keeps its card with its words. AC-D1: its mark moves as
/// the rail's does (it stood still before).
#[test]
fn the_full_menu_keeps_its_sync_card() {
    let (_turn, mut kit) = demo_app("overview", "en");
    system_motion(&mut kit, true);
    full_menu(&mut kit);
    shows_stage(&mut kit, SyncStage::Filters, Some(0.25), "the card", |k| {
        sync_card(k) == "Block filters · 25 % · 3 Core nodes"
    });
    shows_stage(
        &mut kit,
        SyncStage::Filters,
        Some(0.25),
        "the mark moving",
        moving,
    );
    // AC-A4: the wide card is a status, as the rail's (AC-D7 for both).
    assert_eq!(
        kit.query_all_by_role(egui::accesskit::Role::Status).count(),
        1,
        "the card is one status"
    );
}

/// AC-D5: the rail's mark is a Tab stop, and the keyboard's focus shows its words as
/// the pointer does.
#[test]
fn the_keyboard_on_the_rail_mark_shows_its_words() {
    let (_turn, mut kit) = demo_app("overview", "en");
    assert!(!has_text(&kit, "Synced"), "no words before the focus comes");
    tab_to(&mut kit, "Synced");
    kit.run_steps(2);
    assert!(has_text(&kit, "Synced"), "the tooltip's first line");
}

/// What the rail's sync status is to a screen reader as a live region.
fn rail_live(kit: &Kit) -> Option<egui::accesskit::Live> {
    kit.query_all_by_role(egui::accesskit::Role::Status)
        .next()
        .map(|n| n.accesskit_node().live())
}

/// Whether the sidebar asked egui for a frame in the frames just drawn (egui keeps the file of
/// each call to `request_repaint*`).
fn the_sidebar_asks_for_frames(kit: &Kit) -> bool {
    kit.ctx
        .repaint_causes()
        .iter()
        .any(|c| c.file.ends_with("sidebar.rs"))
}

/// The frames themselves, not only the flag — while the block moves the
/// sidebar asks egui for them; once done, home and quiet, it asks for none.
#[test]
fn once_done_the_rail_mark_asks_for_no_frames() {
    let (_turn, mut kit) = demo_app("overview", "en");
    system_motion(&mut kit, true);
    shows_stage(
        &mut kit,
        SyncStage::Filters,
        Some(0.64),
        "the block moving",
        the_sidebar_asks_for_frames,
    );
    // Done: 400 ms home, and the status quiet after its second (a frame of the harness is
    // 0.25 s of the app's time).
    shows_stage(&mut kit, SyncStage::Done, Some(1.0), "done", |_| true);
    let mut frames = 0;
    while rail_mark(&kit) != (RailMark::Done, false)
        || rail_live(&kit) != Some(egui::accesskit::Live::Off)
    {
        frames += 1;
        assert!(frames <= 8, "not home and quiet: {:?}", rail_mark(&kit));
        shows_stage(&mut kit, SyncStage::Done, Some(1.0), "done", |_| true);
    }
    for _ in 0..3 {
        shows_stage(&mut kit, SyncStage::Done, Some(1.0), "done", |_| true);
        assert!(
            !the_sidebar_asks_for_frames(&kit),
            "frames asked for once done: {:?}",
            kit.ctx.repaint_causes()
        );
    }
}

/// The status is polite for a second after a new stage, the end and a stop,
/// and off after it — the percent moving on is not announced.
#[test]
fn the_rail_status_is_polite_for_a_second_after_a_change() {
    use egui::accesskit::Live;
    let (_turn, mut kit) = demo_app("overview", "en");
    system_motion(&mut kit, false);
    let polite = |k: &Kit| rail_live(k) == Some(Live::Polite);
    // Quiet after a second (a frame of the harness is 0.25 s), the percent moving meanwhile.
    let goes_quiet = |kit: &mut Kit, stage: SyncStage, what: &str| {
        for (i, progress) in [0.30, 0.35, 0.40, 0.45, 0.50, 0.55].into_iter().enumerate() {
            shows_stage(kit, stage, Some(progress), what, |_| true);
            if rail_live(kit) == Some(Live::Off) {
                assert!(i >= 2, "{what}: quiet before its second: frame {i}");
                return;
            }
        }
        panic!("{what}: still polite after a second: {:?}", rail_live(kit));
    };
    shows_stage(
        &mut kit,
        SyncStage::Filters,
        Some(0.25),
        "polite at a new stage",
        |k| polite(k) && rail_status(k).starts_with("Block filters"),
    );
    goes_quiet(&mut kit, SyncStage::Filters, "the stage");
    shows_stage(
        &mut kit,
        SyncStage::Done,
        Some(1.0),
        "polite at the end",
        |k| polite(k) && rail_status(k).starts_with("Synced"),
    );
    goes_quiet(&mut kit, SyncStage::Done, "the end");
    // A stop: the same stage with an error.
    stopped(&mut kit, "the stop", |k| {
        rail_status(k).starts_with("The sync stopped")
    });
    assert!(polite(&kit), "polite at a stop: {:?}", rail_live(&kit));
    let mut frames = 0;
    while rail_live(&kit) != Some(Live::Off) {
        frames += 1;
        assert!(frames <= 6, "the stop: still polite after a second");
        draw_edited(&mut kit, 1, |app| {
            if let Some(s) = app.snapshot.as_mut() {
                s.sync.stage = SyncStage::Filters;
                s.sync.error = Some("No Core nodes answer".into());
            }
        });
    }
    assert!(frames >= 2, "the stop: quiet before its second");
}

/// A folder the wallet's database refuses is said in full, in the interface's language,
/// and no resync is offered: it would not help.
#[test]
fn a_refused_folder_is_said_in_words() {
    let text = "Sync cannot start: other users of this computer can write to the folder /home/a. Run chmod go-w '/home/a' in a terminal, and it starts by itself within a minute.";
    let (_turn, mut kit) = demo_app("overview", "en");
    system_motion(&mut kit, true);
    show_edited(
        &mut kit,
        1,
        "the refused folder",
        |app| {
            let sync = &mut app.snapshot.as_mut().expect("a snapshot").sync;
            sync.error = Some("database ancestor /home/a is group/other-writable".into());
            sync.folder_refused = Some(text.into());
        },
        |k| rail_status(k).starts_with("The sync stopped"),
    );
    assert_eq!(rail_status(&kit), format!("The sync stopped · {text}"));
    assert!(
        kit.query_by_label(text).is_some(),
        "the band over the screen"
    );
    let ru = crate::i18n::t_in(crate::i18n::Lang::Ru, text);
    assert!(
        ru.starts_with("Синхронизация не может начаться") && ru.contains("chmod go-w '/home/a'"),
        "{ru}"
    );
}

/// One frame (0.25 s of the app's time) with Core synced and `works` going on Platform.
fn platform_frame(kit: &mut Kit, works: &[evolite_api::PlatformWork]) {
    draw_edited(kit, 1, |app| {
        if let Some(s) = app.snapshot.as_mut() {
            s.sync.stage = SyncStage::Done;
            s.sync.progress = Some(1.0);
            s.sync.error = None;
            s.sync.platform = works.to_vec();
        }
    });
}

fn moving(kit: &Kit) -> bool {
    // Not drawn yet (the first sync's card comes a frame in): not moving.
    let Some(shown) = crate::screens::sidebar::rail_mark_shown(&kit.ctx) else {
        return false;
    };
    matches!(
        shown,
        (
            RailMark::Block {
                dim: false,
                stopped: false,
                ..
            },
            true
        )
    )
}

/// AC-D2, AC-T6: Core synced, Platform work of 1 s moves the mark and asks for frames,
/// in every size: the wide menu, the rail, the low rail without the top logo, the wide low one.
/// The wide card says «Platform» and what goes (: the designer).
#[test]
fn platform_work_moves_the_mark_in_every_size() {
    use evolite_api::PlatformWork::{Identities, Tokens};
    for (w, h) in [
        (1280.0, 800.0),
        (1024.0, 768.0),
        (800.0, 600.0),
        (800.0, 440.0),
        (1440.0, 560.0),
    ] {
        let (_turn, mut kit) = demo_app("overview", "en");
        system_motion(&mut kit, true);
        kit.set_size(egui::vec2(w, h));
        for _ in 0..3 {
            platform_frame(&mut kit, &[]);
        }
        assert_eq!(rail_mark(&kit), (RailMark::Done, false), "{w}×{h}: synced");
        for _ in 0..4 {
            platform_frame(&mut kit, &[Identities, Tokens]);
        }
        assert!(
            moving(&kit),
            "{w}×{h}: moving after 1 s: {:?}",
            rail_mark(&kit)
        );
        if w >= 1280.0 && h >= 640.0 {
            let shown = crate::screens::sidebar::card_shown(&kit.ctx).expect("the card");
            assert_eq!(
                (shown.words.title.as_str(), shown.words.detail.as_str()),
                ("Platform", "identities · tokens"),
                "{w}×{h}: the card's words"
            );
        }
    }
}

/// AC-D3, AC-T6: Platform work of 0.3 s does not move the mark nor ask for frames.
#[test]
fn a_short_platform_work_does_not_move_the_mark() {
    let (_turn, mut kit) = demo_app("overview", "en");
    system_motion(&mut kit, true);
    for _ in 0..3 {
        platform_frame(&mut kit, &[]);
    }
    platform_frame(&mut kit, &[evolite_api::PlatformWork::Credits]);
    for i in 0..8 {
        platform_frame(&mut kit, &[]);
        assert_eq!(rail_mark(&kit), (RailMark::Done, false), "frame {i}");
    }
}

/// AC-D5, AC-T6: the system's animations off — Platform work asks for no frame; the
/// mark is dim, the block at the bar's start.
#[test]
fn with_animations_off_platform_work_leaves_the_mark_dim_and_still() {
    let (_turn, mut kit) = demo_app("overview", "en");
    system_motion(&mut kit, false);
    for _ in 0..4 {
        platform_frame(&mut kit, &[evolite_api::PlatformWork::Tokens]);
    }
    assert_eq!(
        rail_mark(&kit),
        (
            RailMark::Block {
                dim: true,
                x: crate::screens::sidebar::block_still(None),
                alpha: 1.0,
                stopped: false,
            },
            false
        )
    );
}

/// AC-D7, AC-T7: the reader hears «Sync · Platform» when Platform's turn comes, and a
/// second Platform work does not change what it hears.
#[test]
fn the_reader_hears_platform_once_not_each_work() {
    use evolite_api::PlatformWork::{Identities, Names};
    let (_turn, mut kit) = demo_app("overview", "en");
    system_motion(&mut kit, true);
    for _ in 0..4 {
        platform_frame(&mut kit, &[Identities]);
    }
    assert_eq!(rail_status(&kit), "Sync · Platform");
    for _ in 0..2 {
        platform_frame(&mut kit, &[Identities, Names]);
    }
    assert_eq!(rail_status(&kit), "Sync · Platform", "the same name");
}

/// The sync card as the last frame drew it.
fn card_now(kit: &Kit) -> crate::screens::sidebar::CardShown {
    crate::screens::sidebar::card_shown(&kit.ctx).expect("the sync card")
}

/// AC-A7, AC-D2: «syncing → Platform → stopped → synced»: the card, the mark and the
/// words' places stay; only the words and the bar change. In every size of the menu.
#[test]
fn nothing_on_the_sync_card_moves_between_its_states() {
    use crate::screens::sidebar::{Bar, SYNC_LOW, SYNC_RAIL, SYNC_WIDE};
    for (size, height) in [
        (egui::vec2(1280.0, 800.0), SYNC_WIDE),
        (egui::vec2(1440.0, 560.0), SYNC_LOW),
        (egui::vec2(1024.0, 768.0), SYNC_RAIL),
        (egui::vec2(800.0, 440.0), SYNC_LOW),
    ] {
        let (_turn, mut kit) = demo_app("overview", "en");
        system_motion(&mut kit, false);
        kit.set_size(size);
        kit.run_steps(2);
        shows_stage(&mut kit, SyncStage::Filters, Some(0.4), "syncing", |k| {
            card_now(k).bar == Bar::Part(0.4)
        });
        let syncing = card_now(&kit);
        assert_eq!(syncing.card.height(), height, "{size:?}: the card's height");
        assert!(
            (syncing.mark.center().y - syncing.card.center().y).abs() < 0.5,
            "{size:?}: the mark in the middle of the card's height"
        );
        let places = |c: &crate::screens::sidebar::CardShown| {
            (
                c.card,
                c.mark,
                c.bar_rect,
                c.title.as_ref().map(|t| t.1.min),
                c.detail.as_ref().map(|t| t.1.min),
            )
        };
        for _ in 0..5 {
            platform_frame(&mut kit, &[evolite_api::PlatformWork::Identities]);
        }
        let platform = card_now(&kit);
        assert_eq!(platform.bar, Bar::Running, "{size:?}: Platform runs");
        stopped(&mut kit, "stopped", |k| card_now(k).words.stopped);
        let stop = card_now(&kit);
        for _ in 0..3 {
            platform_frame(&mut kit, &[]);
        }
        let done = card_now(&kit);
        assert_eq!(done.bar, Bar::None, "{size:?}: no bar once synced");
        for (name, state) in [
            ("Platform", &platform),
            ("stopped", &stop),
            ("synced", &done),
        ] {
            assert_eq!(
                places(state),
                places(&syncing),
                "{size:?}: {name} moved something"
            );
        }
    }
}

/// AC-A2: a stage's short name fits the card's 156 px whole, never cut, in all 15
/// languages (13 SemiBold); «Stopped» too.
#[test]
fn every_short_stage_name_fits_the_card_in_every_language() {
    let (_turn, mut kit) = demo_app("overview", "en");
    full_menu(&mut kit);
    let font = crate::theme::sans(13.0, crate::theme::Weight::SemiBold);
    let width = |kit: &Kit, text: &str| {
        kit.ctx.fonts_mut(|f| {
            f.layout_no_wrap(text.to_owned(), font.clone(), egui::Color32::WHITE)
                .size()
                .x
        })
    };
    let mut too_long = Vec::new();
    for lang in crate::i18n::Lang::ALL {
        crate::i18n::set(lang);
        let names = [
            SyncStage::Connecting,
            SyncStage::Headers,
            SyncStage::Masternodes,
            SyncStage::Quorums,
            SyncStage::Filters,
            SyncStage::Transactions,
            SyncStage::Platform,
            SyncStage::ChainLock,
            SyncStage::Done,
        ]
        .map(crate::text::sync_short);
        for key in names.iter().copied().chain([tr!("Stopped")]) {
            let name = crate::i18n::t(key).into_owned();
            let w = width(&kit, &name);
            if w > crate::screens::sidebar::WORDS {
                too_long.push(format!("{lang:?} «{name}» {w:.0}"));
            }
        }
    }
    crate::i18n::set(crate::i18n::Lang::En);
    assert!(too_long.is_empty(), "wider than 156: {too_long:?}");
}

/// AC-A2, AC-D1: the longest stop's reason, in de, uk and ar: no letter of the card's
/// words goes past the card (cut with «…»).
#[test]
fn a_long_reason_stays_inside_the_card() {
    for lang in ["de", "uk", "ar", "en"] {
        let (_turn, mut kit) = demo_app("overview", lang);
        full_menu(&mut kit);
        show_edited(
            &mut kit,
            1,
            "a long stop",
            |app| {
                let sync = &mut app.snapshot.as_mut().expect("a snapshot").sync;
                sync.stage = SyncStage::Filters;
                sync.error = Some(
                    "The wallet database refused to open: another evolite window has it, or the disk is full"
                        .into(),
                );
            },
            |k| card_now(k).words.stopped,
        );
        kit.run_steps(1);
        let card = card_now(&kit).card;
        fn walk(shape: &egui::Shape, out: &mut Vec<egui::Rect>) {
            match shape {
                egui::Shape::Text(t) => out.push(t.visual_bounding_rect()),
                egui::Shape::Vec(v) => v.iter().for_each(|s| walk(s, out)),
                _ => {}
            }
        }
        let mut texts = Vec::new();
        // The menu's shapes only, by their clip — no wider than the menu: in this test's
        // right-to-left run the page's words can lie at the card's height and place ('s
        // line of money moved History's down onto it), and they are not the card's.
        for c in
            kit.output().shapes.iter().filter(|c| {
                c.clip_rect.intersects(card) && c.clip_rect.width() < 2.0 * card.width()
            })
        {
            walk(&c.shape, &mut texts);
        }
        // The card's own words: what starts inside it, on its rows.
        let out: Vec<egui::Rect> = texts
            .into_iter()
            .filter(|r| card.y_range().contains(r.center().y))
            .filter(|r| card.x_range().contains(r.left()) || card.x_range().contains(r.right()))
            .filter(|r| !card.expand(0.5).contains_rect(*r))
            .collect();
        assert!(
            out.is_empty(),
            "{lang}: words past the card {card:?}: {out:?}"
        );
    }
}

/// AC-A3, AC-D7: the wide card is a Tab stop too, and the keyboard's focus shows its
/// whole words: the stage's full name with its percent.
#[test]
fn the_keyboard_on_the_wide_card_shows_its_whole_words() {
    let (_turn, mut kit) = demo_app("overview", "en");
    full_menu(&mut kit);
    shows_stage(&mut kit, SyncStage::Quorums, Some(0.45), "quorums", |k| {
        card_now(k).words.title == "Masternode quorums"
    });
    assert!(
        !has_text(&kit, "Checking masternode quorums · 45 %"),
        "no tooltip yet"
    );
    tab_to(&mut kit, "Checking masternode quorums · 45 %");
    kit.run_steps(2);
    assert!(
        has_text(&kit, "Checking masternode quorums · 45 %"),
        "the tooltip's first line"
    );
}

/// AC-A9: synced, the tooltip and the reader say when the tip came; the card does not.
#[test]
fn synced_says_when_the_tip_came_in_the_tooltip_only() {
    let (_turn, mut kit) = demo_app("overview", "en");
    full_menu(&mut kit);
    for _ in 0..3 {
        platform_frame(&mut kit, &[]);
    }
    let at = kit
        .state()
        .snapshot
        .as_ref()
        .and_then(|s| s.sync.tip_at)
        .expect("the demo's tip has a time");
    let when = crate::screens::sidebar::tip_time(at, chrono::Local::now());
    let shown = card_now(&kit);
    assert!(!shown.words.detail.contains("updated"), "not on the card");
    assert!(
        shown.words.tip_detail.ends_with(&format!("updated {when}")),
        "{}",
        shown.words.tip_detail
    );
    assert!(
        kit.query_all_by_role(egui::accesskit::Role::Status)
            .filter_map(|n| n.accesskit_node().value())
            .any(|v| v.ends_with(&format!("updated {when}"))),
        "the reader hears it"
    );
}

/// The first sync's card (O6), as the reader has it: its rect.
fn o6_card(kit: &Kit) -> egui::Rect {
    kit.query_all_by_role(egui::accesskit::Role::Status)
        .next()
        .expect("the first sync's card")
        .rect()
}

/// AC-D1, AC-D5: on the first sync the 48 px mark moves while sync goes, as the menu's
/// and stands full once done; the card keeps its height in every state (the bar's
/// room stays when it goes).
#[test]
fn the_first_sync_s_mark_moves_while_it_syncs_and_stands_when_done() {
    let (_turn, mut kit) = demo_app("sync", "en");
    system_motion(&mut kit, true);
    shows_stage(&mut kit, SyncStage::Filters, Some(0.4), "syncing", moving);
    let (mark, _) = rail_mark(&kit);
    assert!(
        matches!(mark, RailMark::Block { dim: false, .. }),
        "{mark:?}"
    );
    let syncing = o6_card(&kit);
    for _ in 0..4 {
        platform_frame(&mut kit, &[evolite_api::PlatformWork::Identities]);
    }
    assert!(moving(&kit), "Platform moves it too");
    // Done, held against the staged sync's own snapshots until the mark is home (0.4 s).
    show_edited(
        &mut kit,
        1,
        "done: full and still",
        |app| {
            if let Some(s) = app.snapshot.as_mut() {
                s.sync.stage = SyncStage::Done;
                s.sync.progress = Some(1.0);
                s.sync.error = None;
                s.sync.platform.clear();
            }
        },
        |k| rail_mark(k) == (RailMark::Done, false),
    );
    // The height and where it starts: its x may move a few pixels as the screen's width settles
    // (: 5 px once in 3 runs), which is not what AC-D5 is about.
    let done = o6_card(&kit);
    assert_eq!(
        (done.top(), done.height()),
        (syncing.top(), syncing.height()),
        "the card's height stays: {syncing:?} → {done:?}"
    );
}

/// AC-D2: the system's animations off — the mark dim and still, no frames asked for.
#[test]
fn with_animations_off_the_first_sync_s_mark_stands_still() {
    let (_turn, mut kit) = demo_app("sync", "en");
    system_motion(&mut kit, false);
    shows_stage(&mut kit, SyncStage::Filters, Some(0.4), "syncing", |k| {
        crate::screens::sidebar::rail_mark_shown(&k.ctx)
            .is_some_and(|(m, _)| matches!(m, RailMark::Block { dim: true, .. }))
    });
    assert!(!rail_mark(&kit).1, "no frames asked for");
}

/// AC-D6: «Open the wallet» in the middle of a cycle — the menu's mark goes on with the
/// same cycle: one clock for both.
#[test]
fn the_menu_s_mark_goes_on_with_the_first_sync_s_cycle() {
    let (_turn, mut kit) = demo_app("sync", "en");
    system_motion(&mut kit, true);
    shows_stage(&mut kit, SyncStage::Filters, Some(0.4), "syncing", moving);
    let started = crate::screens::sidebar::mark_cycle(&kit.ctx).expect("a cycle runs");
    super::button(&kit, "Open the wallet").click();
    for _ in 0..3 {
        shows_stage(&mut kit, SyncStage::Filters, Some(0.4), "the menu", |k| {
            k.query_all_by_role(egui::accesskit::Role::Status)
                .next()
                .is_some()
        });
    }
    assert!(
        !has_text(&kit, "We verify the network ourselves"),
        "the first sync is left"
    );
    assert_eq!(
        crate::screens::sidebar::mark_cycle(&kit.ctx),
        Some(started),
        "the same cycle goes on"
    );
}

/// The rail's status, by its name (its title and the tooltip's words).
fn status_words(kit: &Kit) -> String {
    kit.query_all_by_role(egui::accesskit::Role::Status)
        .next()
        .and_then(|n| {
            let n = n.accesskit_node();
            n.label().or(n.value()).map(|s| s.to_string())
        })
        .unwrap_or_default()
}

/// SPV item 2a, AC-T2а.2: no new block for 34 minutes — in Russian «Нет новых блоков» and the
/// minutes in their own plural form; for 125 minutes — «Сеть не присылает новых блоков», «больше
/// 2 часов», and where to go.
#[test]
fn no_new_blocks_is_said_in_place_of_synced() {
    let (_turn, mut kit) = demo_app("sync-stale-30", "ru");
    kit.set_size(egui::vec2(1280.0, 900.0));
    wait_for_frame(&mut kit, "the stale chain snapshot", |k| {
        k.state()
            .snapshot
            .as_ref()
            .is_some_and(|s| s.sync.stale_minutes.is_some())
    });
    wait_for(&mut kit, "34 minutes", |k| {
        status_words(k).contains("Новых блоков нет уже 34 минуты.")
    });
    assert!(
        status_words(&kit).starts_with("Нет новых блоков"),
        "{}",
        status_words(&kit)
    );
    drop(kit);
    drop(_turn);
    let (_turn, mut kit) = demo_app("sync-stale-60", "ru");
    kit.set_size(egui::vec2(1280.0, 900.0));
    wait_for_frame(&mut kit, "the stale chain snapshot", |k| {
        k.state()
            .snapshot
            .as_ref()
            .is_some_and(|s| s.sync.stale_minutes.is_some())
    });
    wait_for(&mut kit, "over 2 hours", |k| {
        status_words(k).contains("Новых блоков нет больше 2 часов.")
    });
    let said = status_words(&kit);
    assert!(said.starts_with("Сеть не присылает новых блоков"), "{said}");
    assert!(said.contains("Настройки › Сеть и узлы"), "{said}");
}

/// SPV item 2a: over an hour without a new block, «Check the payment» from Core says so in a
/// line — the button stays on (a warning, not a ban); under an hour, nothing.
#[test]
fn a_core_payment_warns_after_an_hour_without_blocks() {
    let (_turn, mut kit) = demo_app("send-confirm", "en");
    settled_preset(&mut kit, "send-confirm", egui::vec2(1280.0, 1000.0));
    wait_for(&mut kit, "the review", |k| k.state().send.confirming);
    assert!(!has_words(&kit, "No new blocks for over"));
    show_edited(
        &mut kit,
        2,
        "the line",
        |app| {
            if let Some(s) = app.snapshot.as_mut() {
                s.sync.stage = evolite_api::SyncStage::Done;
                s.sync.stale_minutes = Some(125);
            }
        },
        |k| has_words(k, "No new blocks for over 2 hours: the balance"),
    );
}

//! evolite on egui: the wallet screens. The wallet itself is the core (`evolite-core`), which
//! runs in its own thread; this crate shows its snapshots and sends it commands through
//! `evolite-api`, and never holds a key. The core is the real one (testnet; mainnet with
//! `--network mainnet`).
//!
//! `cargo run -- [--data-dir DIR] [--network testnet|mainnet] [--theme dark|light] [--lang CODE]`
//!
//! With the `dev-tools` feature, for screenshots and checks: `--demo` (the mock with the Figma
//! example), `--screen NAME` (a screen in a Figma state, over the mock), `--open NAME` (the same
//! over the real wallet), `--screenshot out.png`, `--window WxH`, `--zoom <f>` (the app drawn f times larger, for 2× marketing shots).
#![allow(
    clippy::print_stdout,
    clippy::print_stderr,
    reason = "an entry point: its own messages before the journal is up and for the command line"
)]
// A release build is a windowed program on Windows: no console opens with it. What it would have
// printed goes to the journal, and a start that fails says so in a message box.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

/// Marks interface text: the literal as it is, in English — the key the catalogs
/// (`locales/<code>.json`) translate and `extract.pl` collects from these marks. The words are
/// translated where they reach the screen ([`i18n::t`]), not here.
macro_rules! tr {
    ($text:literal) => {
        $text
    };
}

/// The snapshot is the demo core's: never in a build without it (the release), where every
/// branch on it goes away.
fn is_demo(snap: &evolite_api::Snapshot) -> bool {
    cfg!(demo_core) && snap.demo
}

// The UI kit (`evolite-ui-kit`) by the names the screens use: `crate::theme`, `crate::i18n` and
// the rest; `components` adds the ones that know the wallet to the kit's.
use evolite_ui_kit::{
    a11y, art, clipboard, focus, format, i18n, icons, rtl, secret_input, secret_words, theme,
};

mod app;
mod backup_file;
mod capture;
mod cli;
mod components;
mod context;
mod crash_reports;
mod csv_export;
mod diagnostics;
mod fiat_lines;
mod links;
mod motion;
mod network_choice;
mod notify;
mod payment_uri;
mod phrase_warning;
mod prefs;
#[cfg(feature = "dev-tools")]
mod presets;
mod private_dir;
mod qr_scan;
mod relaunch;
mod screen_state;
mod screens;
mod secret;
#[cfg(feature = "dev-tools")]
mod shot;
mod text;
mod window;

/// (Пр3): in a build with `dev-tools` only (the screenshot flags, `--open` with a
/// password from the environment, the demo core): the installer's `--pack` finds it in the
/// program and refuses to pack it (`evolite-setup`, `not_a_release`).
#[cfg(feature = "dev-tools")]
#[used]
static DEV_TOOLS_MARK: [u8; 23] = *b"evolite:dev-tools-build";

/// (Review S2): in a build without the real core (`--no-default-features`: the demo core
/// only, made-up money): `--pack` refuses it too.
#[cfg(not(feature = "real"))]
#[used]
static DEMO_CORE_MARK: [u8; 23] = *b"evolite:demo-core-build";

#[cfg(windows)]
fn attach_parent_console() {
    use windows_sys::Win32::System::Console::{ATTACH_PARENT_PROCESS, AttachConsole};
    // SAFETY: attaching to the parent's console before using it.
    unsafe {
        AttachConsole(ATTACH_PARENT_PROCESS);
    }
}

fn main() {
    // The same executable is the picture renderer (`evolite-render`): started with this flag
    // it decodes untrusted pictures for its parent and never opens the wallet or a window.
    if std::env::args().nth(1).as_deref() == Some(evolite_render::worker::FLAG) {
        evolite_render::worker::run();
    }
    let args: Vec<String> = std::env::args().collect();
    if let Some(output) = cli::early_output(&args) {
        // A windowed release may have no console. Keep redirected stdout (e.g. a pipe).
        #[cfg(windows)]
        {
            use windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE;
            use windows_sys::Win32::System::Console::{GetStdHandle, STD_OUTPUT_HANDLE};
            // SAFETY: inspecting the standard output handle without taking ownership.
            let stdout = unsafe { GetStdHandle(STD_OUTPUT_HANDLE) };
            if stdout.is_null() || stdout == INVALID_HANDLE_VALUE {
                attach_parent_console();
            }
        }
        print!("{output}");
        return;
    }
    // A crash with a wallet open leaves no memory dump and no fault box.
    crash_reports::keep_out();
    // (Пр3): a dev-tools build carries its mark, kept by the linker.
    #[cfg(feature = "dev-tools")]
    std::hint::black_box(&DEV_TOOLS_MARK);
    #[cfg(not(feature = "real"))]
    std::hint::black_box(&DEMO_CORE_MARK);
    // A windowed release has no console of its own: what the screenshot tools print goes to
    // the terminal they were started from.
    #[cfg(all(windows, feature = "dev-tools"))]
    if !args.iter().any(|arg| arg == "--qa-login") {
        attach_parent_console();
    }
    #[cfg(feature = "dev-tools")]
    if args.iter().any(|arg| arg == "--list-presets") && !args.iter().any(|arg| arg == "--qa-login")
    {
        print!("{}", presets::markdown());
        return;
    }
    let launch = cli::Launch::checked(&args).unwrap_or_else(|why| {
        eprintln!("{why}");
        std::process::exit(2);
    });
    let lang = launch.lang.unwrap_or_else(i18n::system);
    // A data folder made now is its owner's alone, wherever --data-dir puts it — before the
    // journal below or the core create anything in it. (Without the demo core, the real one is
    // the only choice.) A network's own folder opened as the other network's is refused before
    // anything is made in it (AC-T7).
    #[allow(
        irrefutable_let_patterns,
        reason = "without the demo core CoreChoice has only Real"
    )]
    if let cli::CoreChoice::Real(dir) = &launch.core {
        if network_choice::wrong_folder(dir, launch.network, &cli::base_dir()) {
            window::refuse_wrong_folder(dir, launch.network, lang);
            return;
        }
        let _ = private_dir::create(dir);
    }
    // The journal for problem reports, beside the wallet's files (the demo's in its cache).
    diagnostics::start(&cli::logs_for(&launch.core));
    // QA builds: dash-spv's peer lines, its bans among them, beside the journal (SPV P0).
    #[cfg(feature = "dev-tools")]
    diagnostics::spv_network_log(&cli::logs_for(&launch.core));
    // `--stop-after asset-lock` (dev-tools): a top-up of the Platform address from
    // Core ends the process once its lock is made, before Platform is asked.
    #[cfg(feature = "dev-tools")]
    match launch.dev.stop_after.as_deref() {
        Some("asset-lock") => evolite_core::dev_stop::after_asset_lock(),
        Some(other) => eprintln!("--stop-after: unknown step «{other}» (known: asset-lock)"),
        None => {}
    }
    // `--window 853x533` (dev-tools): a given size in points, smaller than the usual minimum
    // too — how a 1280 × 800 screen at 150 % looks, for screenshots.
    #[cfg(feature = "dev-tools")]
    let window = launch.dev.window;
    #[cfg(not(feature = "dev-tools"))]
    let window: Option<[f32; 2]> = None;
    // `--zoom`: a window drawn larger than the person's is not remembered for the next run.
    #[cfg(feature = "dev-tools")]
    let zoom = launch.dev.zoom;
    #[cfg(not(feature = "dev-tools"))]
    let zoom: Option<f32> = None;
    // The smallest window fits a 1280 × 720 screen at 150 % (853 points wide) and a 1366 × 768
    // one at 150 % (512 high, less the taskbar and the title bar); screens scroll below that
    // height, and below 1280 wide the menu is a rail (responsive spec).
    // After a switch of network: the old window's place and size (AC-T6ж).
    let at = launch.window_at;
    let (size, min) = match (window, at) {
        (Some(size), _) => (size, size),
        (None, Some([_, _, w, h])) => ([w, h], theme::MIN_WINDOW),
        (None, None) => ([1280.0, 800.0], theme::MIN_WINDOW),
    };
    // The last run ended with its window open (a crash, a driver reset): the saved size and the
    // maximized state are dropped, so the window that may have brought it down does not open
    // again at once.
    #[cfg(all(feature = "real", feature = "dev-tools"))]
    let demo_window_dir = matches!(launch.core, cli::CoreChoice::CreditDemo { .. })
        .then(|| cli::cache_for(&launch.core));
    #[cfg(not(all(feature = "real", feature = "dev-tools")))]
    let demo_window_dir: Option<std::path::PathBuf> = None;
    let (mark, crashed) = if demo_window_dir.is_some() {
        (None, false)
    } else {
        window::OpenMark::take(&window::mark_path()).unwrap_or((None, false))
    };
    if crashed {
        window::forget_saved_window(APP_ID);
        evolite_core::diag::record(evolite_core::diag::Record::WindowReset);
    }
    let mut viewport = egui::ViewportBuilder::default()
        .with_title("evolite")
        .with_icon(app_icon())
        .with_inner_size(size)
        .with_min_inner_size(min);
    if let Some([x, y, _, _]) = at {
        viewport = viewport.with_position(egui::pos2(x, y));
    }
    let options = eframe::NativeOptions {
        viewport,
        persistence_path: demo_window_dir,
        // A size asked for is not overridden by the one remembered from the last run, and a
        // zoomed run's window is not remembered.
        persist_window: window.is_none() && at.is_none() && zoom.is_none(),
        renderer: eframe::Renderer::Wgpu,
        wgpu_options: window::wgpu_options(),
        ..Default::default()
    };
    let result = eframe::run_native(
        APP_ID,
        options,
        Box::new(move |cc| Ok(Box::new(app::App::new(cc, launch)?))),
    );
    match result {
        Ok(()) => {
            if let Some(mark) = mark {
                let _ = mark.close();
            }
        }
        // The window never opened: nothing of it to restore, and the person is told why.
        Err(e) => {
            if let Some(mark) = mark {
                let _ = mark.close();
            }
            window::report_start_failure(&e, lang);
            std::process::exit(1);
        }
    }
}

/// The name eframe keeps the window's saved state under.
const APP_ID: &str = "evolite";

/// The window's icon: the brandbook's app icon (`assets/app`, drawn by `examples/app_icon.rs`).
fn app_icon() -> egui::IconData {
    let png = include_bytes!("../assets/app/evolite-app.png");
    let image = image::load_from_memory_with_format(png, image::ImageFormat::Png)
        .expect("the bundled icon")
        .into_rgba8();
    egui::IconData {
        width: image.width(),
        height: image.height(),
        rgba: image.into_raw(),
    }
}

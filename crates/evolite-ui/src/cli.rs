//! The command line: the data folder, the network, the theme and the language. With the
//! `dev-tools` feature also which core and which screen to open (screenshots and checks) and a
//! screenshot to save; without it those flags are not read at all.

#[cfg(any(qa_login, all(test, feature = "dev-tools", feature = "real")))]
pub(crate) mod qa_login;

use crate::screens::Screen;
#[cfg(feature = "dev-tools")]
use crate::screens::onboarding::Onboarding;
#[cfg(all(feature = "real", feature = "dev-tools"))]
use evolite_api::TrainingReply;
use std::path::PathBuf;

const HELP: &str = "Usage: evolite [OPTIONS]

  -h, --help                Show this help and exit
      --version             Show the version and exit
      --data-dir DIR        Use a specific data folder
      --network NETWORK     Select testnet or mainnet (when available)
      --theme THEME         Use dark or light colors
      --lang CODE           Set the interface language for this run
";

#[cfg(feature = "dev-tools")]
const DEV_HELP: &str = "
Developer tools:
      --demo                Open the demo wallet
      --screen NAME         Open a demo screen preset
      --list-presets        List screen presets and exit
      --open NAME           Open a preset over the selected wallet
      --screenshot FILE     Save a PNG screenshot and exit
      --window WxH          Set the window size in points
      --zoom FACTOR         Scale the interface (0.5 to 4)
      --stop-after STEP     Stop after a real wallet operation step (asset-lock)
";

/// Handle informational requests before even reading the last network or choosing a folder.
pub fn early_output(args: &[String]) -> Option<String> {
    let options = args.get(1..)?;
    if options.first().is_some_and(|arg| arg == "--version") {
        return Some(format!("evolite {}\n", env!("CARGO_PKG_VERSION")));
    }
    if !options
        .iter()
        .any(|arg| matches!(arg.as_str(), "-h" | "--help"))
    {
        return None;
    }
    #[cfg(feature = "dev-tools")]
    return Some(format!("{HELP}{DEV_HELP}"));
    #[cfg(not(feature = "dev-tools"))]
    Some(HELP.to_owned())
}

#[derive(Clone)]
pub enum CoreChoice {
    /// The Figma example wallet with a staged sync: screenshots and the demo.
    #[cfg(demo_core)]
    Mock,
    #[cfg(all(feature = "real", feature = "dev-tools"))]
    CreditDemo { dir: PathBuf, reply: TrainingReply },
    /// dash-spv on testnet, files under this directory.
    Real(PathBuf),
}

/// Where pictures drawn by the renderer are kept between runs: the OS's per-user cache folder
/// (it may be emptied at any time; everything there is drawn again).
pub fn cache_dir() -> PathBuf {
    let base = std::env::var_os("LOCALAPPDATA")
        .or_else(|| std::env::var_os("XDG_CACHE_HOME"))
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var_os("HOME").map(|h| {
                let home = PathBuf::from(h);
                if cfg!(target_os = "macos") {
                    home.join("Library").join("Caches")
                } else {
                    home.join(".cache")
                }
            })
        })
        .unwrap_or_else(std::env::temp_dir);
    base.join("evolite")
}

/// The cache of one data folder: pictures one wallet saw are not kept for another
/// folder, and the core empties it when the wallet is deleted. The demo has its own.
pub fn cache_for(core: &CoreChoice) -> PathBuf {
    use sha2::{Digest, Sha256};
    match core {
        #[cfg(demo_core)]
        CoreChoice::Mock => cache_dir().join("demo"),
        #[cfg(all(feature = "real", feature = "dev-tools"))]
        CoreChoice::CreditDemo { dir, .. } => dir.join("credit-demo-cache"),
        CoreChoice::Real(dir) => {
            let dir = std::fs::canonicalize(dir).unwrap_or_else(|_| dir.clone());
            let hash = Sha256::digest(dir.to_string_lossy().as_bytes());
            let short: String = hash[..8].iter().map(|b| format!("{b:02x}")).collect();
            cache_dir().join(format!("data-{short}"))
        }
    }
}

/// The diagnostic journal's folder: `logs` in the data folder, the demo's in its cache.
pub fn logs_for(core: &CoreChoice) -> PathBuf {
    match core {
        #[cfg(demo_core)]
        CoreChoice::Mock => cache_dir().join("demo").join("logs"),
        #[cfg(all(feature = "real", feature = "dev-tools"))]
        CoreChoice::CreditDemo { dir, .. } => dir.join("credit-demo-logs"),
        CoreChoice::Real(dir) => dir.join("logs"),
    }
}

/// A network's own data folder beside the other's, in the OS's per-user data folder (: the
/// switch's target).
pub(crate) fn network_dir(network: evolite_api::Network) -> PathBuf {
    data_dir(None, network)
}

/// Where the real core keeps its files: `--data-dir`, else the OS's per-user data folder —
/// `evolite` for testnet, `evolite-mainnet` for mainnet, so the two never share a folder (inside
/// any folder the core keeps each network's files apart as well).
fn data_dir(arg: Option<&str>, network: evolite_api::Network) -> PathBuf {
    if let Some(dir) = arg {
        return PathBuf::from(dir);
    }
    let base = base_dir();
    match network {
        evolite_api::Network::Testnet => base.join("evolite"),
        evolite_api::Network::Mainnet => base.join("evolite-mainnet"),
    }
}

/// The OS's per-user data folder, which holds the networks' folders and the app's common one.
pub(crate) fn base_dir() -> PathBuf {
    std::env::var_os("APPDATA")
        .or_else(|| std::env::var_os("XDG_DATA_HOME"))
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var_os("HOME").map(|h| {
                let home = PathBuf::from(h);
                if cfg!(target_os = "macos") {
                    home.join("Library").join("Application Support")
                } else {
                    home.join(".local").join("share")
                }
            })
        })
        .unwrap_or_else(|| PathBuf::from("."))
}

/// What the app starts with.
pub struct Launch {
    pub core: CoreChoice,
    #[cfg(any(qa_login, all(test, feature = "dev-tools", feature = "real")))]
    pub qa_password: Option<evolite_api::Password>,
    pub screen: Screen,
    pub dark: bool,
    /// `--lang <code>`: the interface language for this run (screenshots in every language).
    pub lang: Option<crate::i18n::Lang>,
    /// `--network`, else the last network chosen, else testnet (AC-T6а).
    pub network: evolite_api::Network,
    /// The app's common folder: the last network and the app's settings.
    pub app_dir: PathBuf,
    /// Started by a switch of network: a held folder is said as that network open
    /// in another window.
    pub switched: bool,
    /// The old window's place and size, `x, y, w, h` in points, after a switch (AC-T6ж).
    pub window_at: Option<[f32; 4]>,
    /// What `dev-tools` reads besides: the screen preset, the screenshot, the window.
    #[cfg(feature = "dev-tools")]
    pub dev: DevLaunch,
}

/// The flags of the `dev-tools` build.
#[cfg(feature = "dev-tools")]
#[derive(Default)]
pub struct DevLaunch {
    pub open: Option<crate::presets::Open>,
    /// `--screen`'s value: some screens open in a state from Figma (a dialog, a filled form).
    pub preset: Option<String>,
    /// Onboarding steps open filled in as in Figma.
    pub onboarding: Option<Onboarding>,
    /// `connect`: the Apps screen with an App Connect v2 request open.
    pub example_link: Option<&'static str>,
    /// `--screenshot <file.png>`: save the window after a few frames and quit.
    pub screenshot: Option<String>,
    /// `--open <screen>`: the real core with a screen open, for screenshots of the real wallet;
    /// the vault is opened with `EVOLITE_SHOT_PASSWORD` when set, and the shot waits for the
    /// sync. Nothing is sent that changes the wallet.
    pub real_shot: bool,
    /// `--window <W>x<H>`: the window's size in points, for screenshots of small screens.
    pub window: Option<[f32; 2]>,
    /// `--zoom <f>`: the app drawn `f` times larger (0.5 to 4), the layout as at 1×: with
    /// `--window 1280x800 --zoom 2` a screenshot of 2560 × 1600 pixels (marketing shots).
    pub zoom: Option<f32>,
    /// `--stop-after <step>`: the real core ends the process after that step of an operation,
    /// for QA to continue it every time. `main` knows the steps.
    pub stop_after: Option<String>,
}

#[cfg(feature = "dev-tools")]
impl DevLaunch {
    /// Opened with `--screen <name>` (or `--open <name>`).
    /// Only demo launches supply wallet data to a core.
    pub fn scenario(&self) -> Option<evolite_core::scenario::Scenario> {
        if self.real_shot {
            return None;
        }
        self.preset
            .as_deref()
            .and_then(crate::presets::named)
            .and_then(|preset| preset.data)
    }

    pub fn opens(&self, view: crate::presets::Open) -> bool {
        self.open == Some(view)
    }

    pub fn preset(&self, name: &str) -> bool {
        self.preset.as_deref() == Some(name)
    }
}

/// The `--screen` presets that need the in-process training core. Kept here, not in
/// `presets`, because a build without `dev-tools` has no preset table and must refuse them
/// too; a dev-tools test keeps the list equal to the presets that carry a training reply.
#[cfg(any(test, not(all(feature = "real", feature = "dev-tools"))))]
const TRAINING_SCREENS: [&str; 6] = [
    "send-core-unknown",
    "send-credits",
    "send-credits-invalid",
    "send-credits-unknown",
    "send-many",
    "send-many-unknown",
];

/// The `--screen` value when it names a screen of the training core. The builds that have the
/// training core read the screen from the preset table instead.
#[cfg(not(all(feature = "real", feature = "dev-tools")))]
fn training_screen(args: &[String]) -> Option<&str> {
    args.windows(2)
        .find(|pair| pair[0] == "--screen")
        .map(|pair| pair[1].as_str())
        .filter(|name| TRAINING_SCREENS.contains(name))
}

impl Launch {
    /// Validate the offline demo before opening any wallet or starting diagnostics.
    pub fn checked(args: &[String]) -> Result<Self, &'static str> {
        if args
            .iter()
            .any(|arg| arg == "--qa-login" || arg.starts_with("--qa-login="))
        {
            #[cfg(qa_login)]
            return qa_login::checked(args, &base_dir(), std::io::stdin());
            #[cfg(not(qa_login))]
            return Err("QA login requires a QA build.");
        }
        if !args.iter().any(|arg| arg == "--credit-demo") {
            // The six training screens are answered by the in-process peer of a
            // real + dev-tools build. Every other build would ignore `--screen` and open
            // an ordinary wallet under a training flag, so it is refused here, before any
            // profile folder is chosen.
            #[cfg(not(all(feature = "real", feature = "dev-tools")))]
            if training_screen(args).is_some() {
                return Err("The offline training wallet requires a real + dev-tools build.");
            }
            // In a real build without dev-tools `--demo` is not read at all: without this
            // refusal it opens the ordinary wallet.
            #[cfg(all(feature = "real", not(feature = "dev-tools")))]
            if args.iter().any(|arg| arg == "--demo") {
                return Err("The demo wallet requires a dev-tools build.");
            }
            let launch = Self::from_args(args);
            #[cfg(all(feature = "real", feature = "dev-tools"))]
            if matches!(launch.core, CoreChoice::CreditDemo { .. })
                && args
                    .windows(2)
                    .any(|pair| pair[0] == "--network" && pair[1] != "testnet")
            {
                return Err("The offline demo wallet requires testnet.");
            }
            return Ok(launch);
        }
        #[cfg(not(all(feature = "real", feature = "dev-tools")))]
        return Err("The credit demo requires a real + dev-tools build.");
        #[cfg(all(feature = "real", feature = "dev-tools"))]
        {
            let value = |name| {
                let mut matches = args.iter().enumerate().filter(|(_, s)| *s == name);
                let (index, _) = matches.next()?;
                let val = args.get(index + 1)?;
                (matches.next().is_none() && !val.is_empty() && !val.starts_with("--"))
                    .then_some(val.as_str())
            };
            let reply = match value("--credit-demo") {
                Some("confirmed") => TrainingReply::Delivered,
                Some("unknown") => TrainingReply::Lost,
                _ => return Err("Use --credit-demo confirmed or --credit-demo unknown."),
            };
            let dir = value("--data-dir").ok_or("The credit demo requires --data-dir.")?;
            if value("--network") != Some("testnet")
                || args.iter().any(|s| {
                    matches!(
                        s.as_str(),
                        "--demo" | "--open" | "--screen" | "--stop-after"
                    )
                })
            {
                return Err("Use --network testnet and no other wallet mode with the credit demo.");
            }
            let mut launch = Self::from_args_with(args, |_| None);
            launch.core = CoreChoice::CreditDemo {
                dir: dir.into(),
                reply,
            };
            launch.screen = Screen::Send;
            let preset = if reply == TrainingReply::Delivered {
                "send-credits"
            } else {
                "send-credits-unknown"
            };
            launch.dev.preset = Some(preset.into());
            Ok(launch)
        }
    }

    pub fn from_args(args: &[String]) -> Self {
        Self::from_args_with(args, crate::network_choice::read_last)
    }

    /// [`Launch::from_args`] with the last network chosen read by `last` (a test reads none).
    pub fn from_args_with(
        args: &[String],
        last: impl Fn(&std::path::Path) -> Option<evolite_api::Network>,
    ) -> Self {
        let arg = |name: &str| {
            args.iter()
                .position(|a| a == name)
                .and_then(|i| args.get(i + 1))
                .map(String::as_str)
        };
        // `--network`, else the last network chosen, else testnet (the customer's М3).
        let app_dir = crate::network_choice::app_dir(arg("--data-dir"), &base_dir());
        #[cfg(all(feature = "dev-tools", feature = "real"))]
        let training = training_peer(args, arg("--screen")).is_some();
        #[cfg(not(all(feature = "dev-tools", feature = "real")))]
        let training = false;
        let network = if training {
            evolite_api::Network::Testnet
        } else {
            crate::network_choice::start_network(arg("--network"), last(&app_dir))
        };
        // `--Network mainnet` is refused, with why.
        if arg("--network") == Some("mainnet")
            && !crate::network_choice::can_open(evolite_api::Network::Mainnet)
        {
            eprintln!("{}", crate::network_choice::MAINNET_LOCKED_WHY);
        }
        let real = CoreChoice::Real(data_dir(arg("--data-dir"), network));
        #[cfg(feature = "dev-tools")]
        let (core, screen, dev) = dev_args(args, &arg, real);
        #[cfg(all(not(feature = "dev-tools"), feature = "real"))]
        let (core, screen) = (real, Screen::Welcome);
        // Built without the real core: the demo is all there is.
        #[cfg(all(not(feature = "dev-tools"), not(feature = "real")))]
        let (core, screen) = {
            drop(real);
            (CoreChoice::Mock, Screen::Welcome)
        };
        let lang = arg("--lang").and_then(crate::i18n::Lang::from_code);
        #[cfg(feature = "dev-tools")]
        let lang = lang.or_else(|| {
            dev.preset
                .as_deref()
                .and_then(crate::presets::named)
                .and_then(|preset| preset.lang)
                .and_then(crate::i18n::Lang::from_code)
        });
        Self {
            core,
            screen,
            dark: arg("--theme") != Some("light"),
            lang,
            network,
            app_dir,
            #[cfg(any(qa_login, all(test, feature = "dev-tools", feature = "real")))]
            qa_password: None,
            switched: args.iter().any(|a| a == crate::network_choice::SWITCHED),
            window_at: arg(crate::network_choice::WINDOW_AT)
                .and_then(crate::network_choice::window_at),
            #[cfg(feature = "dev-tools")]
            dev,
        }
    }
}

/// Whether the in-process peer will confirm the submitted payment or lose its reply.
#[cfg(all(feature = "dev-tools", feature = "real"))]
fn training_peer(args: &[String], preset: Option<&str>) -> Option<TrainingReply> {
    if args.iter().any(|arg| arg == "--open") {
        return None;
    }
    match preset {
        None | Some("send" | "overview" | "activity") if args.iter().any(|arg| arg == "--demo") => {
            Some(TrainingReply::Delivered)
        }
        _ => preset.and_then(crate::presets::named)?.training_reply,
    }
}

/// `--screen`, `--open`, `--demo`, `--screenshot` and `--window`: the core (the demo for a
/// screen, unless `--open` asks for the real wallet), the screen and its preset.
#[cfg(feature = "dev-tools")]
fn dev_args<'a>(
    args: &'a [String],
    arg: &dyn Fn(&str) -> Option<&'a str>,
    real: CoreChoice,
) -> (CoreChoice, Screen, DevLaunch) {
    // `--open`: a screen as `--screen` opens it, but over the real wallet in `--data-dir`.
    let open = arg("--open");
    let preset = arg("--screen").or(open);
    let entry = preset.and_then(crate::presets::named);
    let screen = entry.map_or(Screen::Welcome, |entry| entry.screen);
    let view = entry.map(|entry| entry.startup).unwrap_or_default();
    // Screenshots of screens show the Figma example, so they take the mock.
    let interactive = args.iter().any(|a| a == "--demo");
    let core = if open.is_none() && (preset.is_some() || interactive) {
        CoreChoice::Mock
    } else {
        real
    };
    #[cfg(feature = "real")]
    let core = if let Some(reply) = training_peer(args, preset) {
        let root = arg("--data-dir").map_or_else(|| base_dir().join("evolite-demo"), PathBuf::from);
        CoreChoice::CreditDemo {
            dir: root.join("interactive-demo"),
            reply,
        }
    } else {
        core
    };
    let dev = DevLaunch {
        open: entry.map(|entry| entry.open),
        preset: preset.map(str::to_owned),
        onboarding: view.onboarding(),
        example_link: view.example_link(),
        screenshot: arg("--screenshot").map(str::to_owned),
        real_shot: open.is_some(),
        window: arg("--window").and_then(|s| {
            let (w, h) = s.split_once('x')?;
            Some([w.parse().ok()?, h.parse().ok()?])
        }),
        zoom: arg("--zoom").and_then(zoom_named),
        stop_after: arg("--stop-after").map(str::to_owned),
    };
    (core, screen, dev)
}

/// `--zoom`'s word: a number from 0.5 to 4; anything else is no zoom.
#[cfg(feature = "dev-tools")]
fn zoom_named(word: &str) -> Option<f32> {
    word.parse::<f32>().ok().filter(|f| (0.5..=4.0).contains(f))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(feature = "dev-tools")]
    use crate::screens::onboarding::Flow;

    #[test]
    fn help_before_startup() {
        let output =
            |args: &[&str]| early_output(&args.iter().map(|s| s.to_string()).collect::<Vec<_>>());
        let help = output(&["evolite", "--help"]).unwrap();
        assert_eq!(output(&["evolite", "-h"]).as_ref(), Some(&help));
        assert_eq!(
            output(&["evolite", "--data-dir", "test-copy", "--help"]).as_ref(),
            Some(&help)
        );
        assert!(help.starts_with("Usage: evolite"));
        let lists = |flag| {
            help.split_whitespace()
                .any(|word| word.trim_end_matches(',') == flag)
        };
        for flag in [
            "-h",
            "--help",
            "--version",
            "--data-dir",
            "--network",
            "--theme",
            "--lang",
        ] {
            assert!(lists(flag), "{flag}");
        }
        for flag in [
            "--demo",
            "--screen",
            "--list-presets",
            "--open",
            "--screenshot",
            "--window",
            "--zoom",
            "--stop-after",
        ] {
            assert_eq!(lists(flag), cfg!(feature = "dev-tools"), "{flag}");
        }
        for internal in [
            evolite_render::worker::FLAG,
            crate::network_choice::SWITCHED,
            crate::network_choice::WINDOW_AT,
            "--qa-login",
            "--credit-demo",
        ] {
            assert!(!help.contains(internal), "{internal}");
        }
        let version = format!("evolite {}\n", env!("CARGO_PKG_VERSION"));
        assert_eq!(output(&["evolite", "--version"]).as_ref(), Some(&version));
        assert_eq!(output(&["evolite", "--version", "--help"]), Some(version));
        assert_eq!(output(&["evolite", "--lang", "ar", "--version"]), None);
        assert_eq!(output(&["evolite", "--data-dir", "test-copy"]), None);
        assert_eq!(output(&["--help", "--helpful"]), None);
    }

    /// `--zoom`: a number from 0.5 to 4, else none — never a 0 or a NaN given to egui.
    #[cfg(feature = "dev-tools")]
    #[test]
    fn the_zoom_flag_takes_a_number_from_half_to_four() {
        assert_eq!(zoom_named("2"), Some(2.0));
        assert_eq!(zoom_named("1.5"), Some(1.5));
        assert_eq!(zoom_named("0.5"), Some(0.5));
        assert_eq!(zoom_named("4"), Some(4.0));
        for bad in ["0", "-1", "4.5", "NaN", "inf", "two", ""] {
            assert_eq!(zoom_named(bad), None, "{bad}");
        }
    }

    #[cfg(feature = "dev-tools")]
    #[test]
    fn preset_names_are_unique() {
        let mut names = std::collections::HashSet::new();
        for name in crate::presets::PRESETS.iter().map(|preset| preset.name) {
            assert!(names.insert(name), "duplicate preset: {name}");
        }
    }

    /// What each preset opens, kept in a file beside this one: the presets move into one table,
    /// and the table must open what the code here did. (`EVOLITE_KEEP_PRESET_SCREENS` set: the
    /// file is written anew instead of compared.)
    #[cfg(feature = "dev-tools")]
    #[test]
    fn every_preset_opens_the_screen_it_did() {
        let now: String = crate::presets::PRESETS
            .iter()
            .map(|preset| preset.name)
            .map(|name| {
                let screen = launch(&format!("--demo --screen {name}")).screen;
                format!("{name}\t{screen:?}\n")
            })
            .collect();
        if std::env::var_os("EVOLITE_KEEP_PRESET_SCREENS").is_some() {
            let file = concat!(env!("CARGO_MANIFEST_DIR"), "/src/presets_screens.txt");
            std::fs::write(file, &now).expect("the file is written");
            return;
        }
        let kept = include_str!("presets_screens.txt").replace("\r\n", "\n");
        assert_eq!(now, kept, "a preset opens another screen than it did");
    }

    #[cfg(feature = "dev-tools")]
    fn preset_failure(
        name: &'static str,
        snapshot: &evolite_api::Snapshot,
    ) -> Option<(&'static str, Vec<evolite_api::snapshot::Problem>)> {
        let problems = evolite_api::snapshot::problems(snapshot);
        (!problems.is_empty()).then_some((name, problems))
    }

    #[cfg(feature = "dev-tools")]
    #[test]
    fn each_preset_produces_a_valid_snapshot() {
        let mut seen = std::collections::HashSet::new();
        let mut failures = Vec::new();
        for preset in crate::presets::PRESETS {
            assert!(seen.insert(preset.name), "duplicate preset {}", preset.name);
            let snapshot = preset.data.unwrap_or_default().snapshot(1_790_000_000);
            if let Some(failure) = preset_failure(preset.name, &snapshot) {
                failures.push(failure);
            }
        }
        assert!(failures.is_empty(), "{failures:?}");
    }

    #[cfg(feature = "dev-tools")]
    #[test]
    fn preset_sweep_reports_an_unlisted_identity_by_preset_name() {
        use evolite_api::snapshot::Problem;
        let preset = crate::presets::named("activity-withdrawal").unwrap();
        let mut snapshot = preset.data.unwrap().snapshot(1_790_000_000);
        assert_eq!(preset_failure(preset.name, &snapshot), None);
        // Keep both credit balances intact so no other invariant can catch the error.
        let wallet = snapshot.wallet.as_mut().unwrap();
        let selected = &wallet.identity.as_ref().unwrap().id;
        let index = wallet
            .identities
            .iter()
            .position(|row| row.id == *selected)
            .unwrap();
        let id = std::mem::replace(&mut wallet.identities[index].id, "unrelated".into());
        assert_eq!(
            preset_failure(preset.name, &snapshot),
            Some(("activity-withdrawal", vec![Problem::IdentityNotListed]))
        );
        snapshot.wallet.as_mut().unwrap().identities[index].id = id;
        assert_eq!(preset_failure(preset.name, &snapshot), None);
    }

    #[cfg(feature = "dev-tools")]
    #[test]
    fn budget_presets_never_install_a_demo_plan_in_a_real_wallet() {
        for name in [
            "budget-vote",
            "budget-proposal-review",
            "budget-proposal-rpc-readonly",
        ] {
            let demo = launch(&format!("--demo --screen {name}"));
            assert_eq!(demo.screen, Screen::Budget);
            assert!(demo.dev.scenario().is_some());
            let real = launch(&format!("--data-dir test-copy --demo --open {name}"));
            assert!(matches!(real.core, CoreChoice::Real(_)));
            assert_eq!(real.screen, Screen::Budget);
            assert!(real.dev.scenario().is_none());
        }
    }

    #[cfg(feature = "dev-tools")]
    #[test]
    fn opening_a_real_wallet_never_selects_demo_data() {
        let demo = launch("--screen coins-many");
        assert!(demo.dev.scenario().is_some());
        let real = launch("--data-dir test-copy --demo --open coins-many");
        assert!(matches!(real.core, CoreChoice::Real(_)));
        assert_eq!(real.screen, demo.screen);
        assert!(real.dev.scenario().is_none());
    }

    #[cfg(feature = "dev-tools")]
    #[test]
    fn overview_with_many_coins_counts_both_identities() {
        let scenario = launch("--screen overview-coins-many")
            .dev
            .scenario()
            .unwrap();
        let snapshot = scenario.snapshot(1_790_000_000);
        assert!(evolite_api::snapshot::problems(&snapshot).is_empty());
        let balances = snapshot.wallet.unwrap().balances;
        assert_eq!(balances.credits, 120_000_000);
        assert_eq!(balances.all_credits, 135_000_000);
        assert_eq!(balances.total(), 14_375_354_420);
    }

    #[cfg(feature = "dev-tools")]
    #[test]
    fn unknown_preset_opens_welcome_without_a_scenario() {
        let demo = launch("--screen no-such-preset");
        let real = launch("--data-dir test-copy --open no-such-preset");
        assert!(matches!(demo.core, CoreChoice::Mock));
        assert!(matches!(real.core, CoreChoice::Real(_)));
        for view in [demo, real] {
            assert_eq!(view.screen, Screen::Welcome);
            assert!(view.dev.open.is_none());
            assert!(view.dev.scenario().is_none());
            assert!(view.dev.onboarding.is_none());
            assert!(view.dev.example_link.is_none());
        }
    }

    #[cfg(feature = "dev-tools")]
    #[test]
    fn every_open_preset_keeps_the_selected_wallet_even_with_demo() {
        for preset in crate::presets::PRESETS {
            let name = preset.name;
            let demo = launch(&format!("--screen {name}"));
            assert_eq!(
                demo.dev.scenario().is_some(),
                preset.data.is_some(),
                "{name}"
            );
            for args in [
                format!("--open {name}"),
                format!("--demo --open {name}"),
                format!("--open {name} --demo"),
            ] {
                let view = launch(&format!("--data-dir test-copy {args}"));
                assert!(
                    matches!(&view.core, CoreChoice::Real(dir) if dir == std::path::Path::new("test-copy")),
                    "{args}"
                );
                assert_eq!(view.screen, preset.screen, "{args}");
                assert_eq!(view.dev.open, Some(preset.open), "{args}");
                assert!(
                    view.dev.real_shot && view.dev.scenario().is_none(),
                    "{args}"
                );
            }
        }
    }

    #[cfg(feature = "dev-tools")]
    #[test]
    fn published_rows_list_every_named_view_once() {
        let table = crate::presets::markdown();
        let rows: Vec<_> = table.lines().skip(4).collect();
        assert_eq!(rows.len(), crate::presets::PRESETS.len());
        for (row, preset) in rows.iter().zip(crate::presets::PRESETS) {
            assert!(row.starts_with(&format!("| `{}` |", preset.name)));
            assert!(row.contains(preset.about));
            assert_eq!(
                *row,
                format!(
                    "| `{}` | `{:?}` | {} |",
                    preset.name, preset.screen, preset.about
                )
            );
        }
    }

    #[cfg(feature = "dev-tools")]
    fn mutates_startup_snapshot(source: &str) -> bool {
        let code: String = source.chars().filter(|c| !c.is_whitespace()).collect();
        code.contains("self.snapshot.as_mut()")
    }

    #[cfg(feature = "dev-tools")]
    #[test]
    fn startup_views_only_read_snapshots() {
        assert!(!mutates_startup_snapshot(include_str!("app/dev.rs")));
        assert!(!mutates_startup_snapshot(
            "let view = self.snapshot.as_ref();"
        ));
        assert!(mutates_startup_snapshot(
            "let edit = self.snapshot.as_mut();"
        ));
        assert!(mutates_startup_snapshot(
            "self\n    .snapshot\n    .as_mut()"
        ));
    }

    fn launch(args: &str) -> Launch {
        let args: Vec<String> = std::iter::once("evolite")
            .chain(args.split_whitespace())
            .map(str::to_owned)
            .collect();
        // The machine's own last choice is not the test's.
        Launch::from_args_with(&args, |_| None)
    }

    #[test]
    fn credit_demo_refuses_ambiguous_or_incomplete_arguments() {
        for args in [
            "--credit-demo",
            "--credit-demo unknown --network testnet",
            "--credit-demo confirmed --data-dir copy --network mainnet",
            "--credit-demo typo --data-dir copy --network testnet",
            "--credit-demo confirmed --data-dir copy --network testnet --open send",
            "--credit-demo confirmed --data-dir copy --network testnet --network mainnet",
        ] {
            let args = args
                .split_whitespace()
                .map(str::to_owned)
                .collect::<Vec<_>>();
            assert!(Launch::checked(&args).is_err(), "{args:?}");
        }
    }

    #[cfg(any(feature = "real", feature = "dev-tools"))]
    #[test]
    fn the_real_core_from_its_folder() {
        assert!(matches!(launch("").core, CoreChoice::Real(_)));
        assert!(matches!(
            launch("--data-dir /tmp/evolite-x").core,
            CoreChoice::Real(dir) if dir == std::path::Path::new("/tmp/evolite-x")
        ));
    }

    /// A release refuses the training mode: without `dev-tools` `--screen` is not read and
    /// `--demo` would open the ordinary wallet under a training flag. `--open` keeps the
    /// real wallet as it was.
    #[cfg(all(not(feature = "dev-tools"), feature = "real"))]
    #[test]
    fn the_release_refuses_the_training_flags() {
        for screen in TRAINING_SCREENS {
            let args = format!("--screen {screen} --data-dir copy --network testnet")
                .split_whitespace()
                .map(str::to_owned)
                .collect::<Vec<_>>();
            assert!(Launch::checked(&args).is_err(), "{screen}");
        }
        let demo = ["--demo", "--data-dir", "copy", "--network", "testnet"].map(str::to_owned);
        assert!(Launch::checked(&demo).is_err());
        // Not a training screen: the real wallet's usual start, as `from_args` reads it.
        let l = launch("--screen send --open send --screenshot x.png");
        assert!(matches!(l.core, CoreChoice::Real(_)));
        assert_eq!(l.screen, Screen::Welcome);
    }

    /// Built without the real core and without the tools: the demo, from its welcome screen.
    #[cfg(all(not(feature = "dev-tools"), not(feature = "real")))]
    #[test]
    fn without_the_real_core_the_demo() {
        let l = launch("--screen send --data-dir /tmp/x");
        assert!(matches!(l.core, CoreChoice::Mock));
        assert_eq!(l.screen, Screen::Welcome);
    }

    #[cfg(feature = "dev-tools")]
    #[test]
    fn the_demo_for_a_screen_or_when_asked() {
        #[cfg(not(feature = "real"))]
        assert!(matches!(launch("--demo").core, CoreChoice::Mock));
        #[cfg(feature = "real")]
        for args in ["--demo", "--demo --screen send", "--demo --screen activity"] {
            assert!(matches!(
                launch(args).core,
                CoreChoice::CreditDemo {
                    reply: TrainingReply::Delivered,
                    ..
                }
            ));
        }
        assert!(matches!(launch("--screen send").core, CoreChoice::Mock));
        assert!(matches!(launch("--open send").core, CoreChoice::Real(_)));
    }

    #[cfg(feature = "dev-tools")]
    #[test]
    fn static_sweeps_and_training_entries_cover_every_preset() {
        let training = [
            ("send-credits", evolite_api::TrainingReply::Delivered),
            (
                "send-credits-invalid",
                evolite_api::TrainingReply::InvalidProof,
            ),
            ("send-core-unknown", evolite_api::TrainingReply::Lost),
            ("send-credits-unknown", evolite_api::TrainingReply::Lost),
            ("send-many", evolite_api::TrainingReply::Delivered),
            ("send-many-unknown", evolite_api::TrainingReply::Lost),
        ];
        for name in crate::presets::STATIC_NAMES {
            assert!(
                matches!(launch(&format!("--screen {name}")).core, CoreChoice::Mock),
                "{name}"
            );
        }
        assert_eq!(
            crate::presets::STATIC_NAMES.len() + training.len(),
            crate::presets::PRESETS.len()
        );
        for (name, expected) in training {
            assert_eq!(
                crate::presets::named(name).unwrap().training_reply,
                Some(expected)
            );
            let args = [
                "--screen",
                name,
                "--data-dir",
                "test-copy",
                "--network",
                "testnet",
            ]
            .map(str::to_owned);
            let result = Launch::checked(&args);
            #[cfg(feature = "real")]
            assert!(
                matches!(result.unwrap().core, CoreChoice::CreditDemo { reply, .. } if reply == expected)
            );
            #[cfg(not(feature = "real"))]
            assert!(result.is_err());
        }
    }

    /// The six names the command line refuses in a build without the training core are the
    /// presets that carry a training reply: a new one cannot drift from this list.
    #[cfg(feature = "dev-tools")]
    #[test]
    fn the_training_screens_are_the_presets_of_the_training_core() {
        let from_table: Vec<_> = crate::presets::PRESETS
            .iter()
            .filter(|preset| preset.training_reply.is_some())
            .map(|preset| preset.name)
            .collect();
        assert_eq!(from_table.len(), TRAINING_SCREENS.len());
        for name in from_table {
            assert!(TRAINING_SCREENS.contains(&name), "{name}");
        }
    }

    /// `--demo` is the mock in a build with the tools but without the real core.
    #[cfg(all(feature = "dev-tools", not(feature = "real")))]
    #[test]
    fn the_demo_without_the_real_core_stays_the_mock() {
        let args = ["--demo", "--data-dir", "copy", "--network", "testnet"].map(str::to_owned);
        let launch = Launch::checked(&args).unwrap();
        assert!(matches!(launch.core, CoreChoice::Mock));
    }

    /// `--demo` is the interactive training core in a real + dev-tools build.
    #[cfg(all(feature = "real", feature = "dev-tools"))]
    #[test]
    fn the_training_demo_is_accepted_with_the_training_core() {
        let args = ["--demo", "--data-dir", "copy", "--network", "testnet"].map(str::to_owned);
        let launch = Launch::checked(&args).unwrap();
        assert!(matches!(launch.core, CoreChoice::CreditDemo { .. }));
    }

    #[cfg(all(feature = "real", feature = "dev-tools"))]
    #[test]
    fn credit_demo_normal_entry_is_isolated_from_the_selected_wallet() {
        let args = ["--demo", "--data-dir", "test-copy"].map(str::to_owned);
        let launch = Launch::from_args_with(&args, |_| panic!("read the wallet's network"));
        assert_eq!(launch.network, evolite_api::Network::Testnet);
        assert!(
            matches!(launch.core, CoreChoice::CreditDemo { dir, reply: TrainingReply::Delivered }
            if dir == PathBuf::from("test-copy").join("interactive-demo"))
        );
        let wrong_network = ["--demo", "--network", "mainnet"].map(str::to_owned);
        assert!(Launch::checked(&wrong_network).is_err());
        let open = ["--open", "send-credits", "--data-dir", "test-copy"].map(str::to_owned);
        let launch = Launch::checked(&open).unwrap();
        assert!(launch.dev.real_shot);
        assert!(
            matches!(launch.core, CoreChoice::Real(dir) if dir.as_path() == std::path::Path::new("test-copy"))
        );
    }

    #[cfg(any(feature = "real", feature = "dev-tools"))]
    #[test]
    fn mainnet_only_when_asked_and_in_its_own_folder() {
        use evolite_api::Network;
        assert_eq!(launch("").network, Network::Testnet);
        assert_eq!(launch("--network testnet").network, Network::Testnet);
        assert_eq!(
            launch("--network main").network,
            Network::Testnet,
            "only the exact word"
        );
        // `--Network mainnet` is refused while mainnet is locked.
        assert_eq!(
            launch("--network mainnet").network,
            if crate::network_choice::MAINNET_LOCKED {
                Network::Testnet
            } else {
                Network::Mainnet
            }
        );
        let (main, test) = (network_dir(Network::Mainnet), network_dir(Network::Testnet));
        assert_ne!(main, test, "mainnet never shares testnet's folder");
        assert!(main.ends_with("evolite-mainnet"));
        // A folder given by hand is used as it is; inside, each network has its own files.
        assert!(matches!(
            launch("--network mainnet --data-dir /tmp/x").core,
            CoreChoice::Real(dir) if dir == std::path::Path::new("/tmp/x")
        ));
    }

    /// `--Stop-after asset-lock` reaches `main` with the real core; nothing without it.
    #[cfg(feature = "dev-tools")]
    #[test]
    fn a_stop_after_a_step_is_read() {
        let l = launch("--data-dir /tmp/x --stop-after asset-lock");
        assert!(matches!(l.core, CoreChoice::Real(_)));
        assert_eq!(l.dev.stop_after.as_deref(), Some("asset-lock"));
        assert_eq!(launch("--data-dir /tmp/x").dev.stop_after, None);
    }

    #[cfg(feature = "dev-tools")]
    #[test]
    fn screens_and_presets() {
        let l = launch("--screen shield --theme light");
        assert_eq!(l.screen, Screen::Shielded);
        assert!(l.dev.preset("shield") && !l.dev.preset("gift") && !l.dark);
        let l = launch("--screen connect");
        assert_eq!(
            (l.screen, l.dev.example_link),
            (Screen::Apps, Some("dashpay://connect?v=2&n=t&r=AQ"))
        );
        // A value of another flag is not a preset.
        assert!(!launch("--data-dir shield").dev.preset("shield"));
        assert_eq!(
            launch("--screen dashpay").screen,
            Screen::Onboarding(Flow::DashPay)
        );
        let l = launch("--screen identity-unfinished --lang ar");
        assert_eq!(
            (l.screen, l.lang),
            (Screen::Identity, Some(crate::i18n::Lang::Ar))
        );
    }
}

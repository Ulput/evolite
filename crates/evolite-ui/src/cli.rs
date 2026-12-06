//! The command line: the data folder, the network, the theme and the language. With the
//! `dev-tools` feature also which core and which screen to open (screenshots and checks) and a
//! screenshot to save; without it those flags are not read at all.

use crate::screens::Screen;
#[cfg(feature = "dev-tools")]
use crate::screens::onboarding::Onboarding;
use std::path::PathBuf;

#[derive(Clone)]
pub enum CoreChoice {
    /// The Figma example wallet with a staged sync: screenshots and the demo.
    #[cfg(demo_core)]
    Mock,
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
        CoreChoice::Real(dir) => dir.join("logs"),
    }
}

/// A network's own data folder beside the other's, in the OS's per-user data folder (FEAT-0037: the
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
    pub screen: Screen,
    pub dark: bool,
    /// `--lang <code>`: the interface language for this run (screenshots in every language).
    pub lang: Option<crate::i18n::Lang>,
    /// `--network`, else the last network chosen, else testnet (FEAT-0037, AC-T6а).
    pub network: evolite_api::Network,
    /// The app's common folder: the last network and the app's settings (FEAT-0037).
    pub app_dir: PathBuf,
    /// Started by a switch of network (FEAT-0037): a held folder is said as that network open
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
    /// for QA to continue it every time (BUG-160). `main` knows the steps.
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

impl Launch {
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
        // `--network`, else the last network chosen, else testnet (FEAT-0037, the customer's М3).
        let app_dir = crate::network_choice::app_dir(arg("--data-dir"), &base_dir());
        let network = crate::network_choice::start_network(arg("--network"), last(&app_dir));
        // TECH-mainnet-lock: `--network mainnet` is refused, with why.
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
            switched: args.iter().any(|a| a == crate::network_choice::SWITCHED),
            window_at: arg(crate::network_choice::WINDOW_AT)
                .and_then(crate::network_choice::window_at),
            #[cfg(feature = "dev-tools")]
            dev,
        }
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
    let core = if open.is_none() && (preset.is_some() || args.iter().any(|a| a == "--demo")) {
        CoreChoice::Mock
    } else {
        real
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
    use crate::presets::NAMES;

    #[cfg(feature = "dev-tools")]
    #[test]
    fn preset_names_are_unique() {
        let mut names = std::collections::HashSet::new();
        for name in NAMES {
            assert!(names.insert(name), "duplicate preset: {name}");
        }
    }

    /// What each preset opens, kept in a file beside this one: the presets move into one table,
    /// and the table must open what the code here did. (`EVOLITE_KEEP_PRESET_SCREENS` set: the
    /// file is written anew instead of compared.)
    #[cfg(feature = "dev-tools")]
    #[test]
    fn every_preset_opens_the_screen_it_did() {
        let now: String = NAMES
            .iter()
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
    #[test]
    fn each_preset_produces_a_valid_snapshot() {
        let mut seen = std::collections::HashSet::new();
        let mut failures = Vec::new();
        for preset in crate::presets::PRESETS {
            assert!(seen.insert(preset.name), "duplicate preset {}", preset.name);
            let snapshot = preset.data.unwrap_or_default().snapshot(1_790_000_000);
            let problems = evolite_api::snapshot::problems(&snapshot);
            if !problems.is_empty() {
                failures.push((preset.name, problems));
            }
        }
        assert!(failures.is_empty(), "{failures:?}");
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
    fn published_rows_list_every_named_view_once() {
        let table = crate::presets::markdown();
        let rows: Vec<_> = table.lines().skip(4).collect();
        assert_eq!(rows.len(), crate::presets::PRESETS.len());
        for (row, preset) in rows.iter().zip(crate::presets::PRESETS) {
            assert!(row.starts_with(&format!("| `{}` |", preset.name)));
            assert!(row.contains(preset.about));
        }
    }

    #[cfg(feature = "dev-tools")]
    #[test]
    fn startup_views_only_read_snapshots() {
        let code: String = include_str!("app/dev.rs")
            .chars()
            .filter(|c| !c.is_whitespace())
            .collect();
        assert!(!code.contains("self.snapshot.as_mut()"));
    }

    fn launch(args: &str) -> Launch {
        let args: Vec<String> = std::iter::once("evolite")
            .chain(args.split_whitespace())
            .map(str::to_owned)
            .collect();
        // The machine's own last choice is not the test's.
        Launch::from_args_with(&args, |_| None)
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

    /// The release reads no screenshot flags: `--screen` and `--demo` open the real wallet's
    /// usual start, as if they were not there.
    #[cfg(all(not(feature = "dev-tools"), feature = "real"))]
    #[test]
    fn the_release_ignores_the_tool_flags() {
        let l = launch("--screen send --demo --screenshot x.png");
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
        assert!(matches!(launch("--demo").core, CoreChoice::Mock));
        assert!(matches!(launch("--screen send").core, CoreChoice::Mock));
        assert!(matches!(launch("--open send").core, CoreChoice::Real(_)));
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
        // TECH-mainnet-lock: `--network mainnet` is refused while mainnet is locked.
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

    /// BUG-160: `--stop-after asset-lock` reaches `main` with the real core; nothing without it.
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

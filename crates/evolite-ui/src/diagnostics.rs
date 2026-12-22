//! The window's part of the journal ([`evolite_core::diag`]): it starts it, writes down what
//! the app is and where it runs, panics with their stack, screens and long frames.

use evolite_core::diag::{self, Build, Record};
use std::path::Path;

/// The commit this build is from (`build.rs`).
pub const COMMIT: &str = env!("EVOLITE_COMMIT");

pub fn profile() -> &'static str {
    if cfg!(debug_assertions) {
        "debug"
    } else {
        "release"
    }
}

/// Starts the journal in `dir` and catches panics into it (the default report still follows).
pub fn start(dir: &Path) {
    diag::init(dir);
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let message = info
            .payload()
            .downcast_ref::<&str>()
            .map(|s| s.to_string())
            .or_else(|| info.payload().downcast_ref::<String>().cloned())
            .unwrap_or_default();
        diag::record_now(Record::Panic {
            location: info.location().map(|l| l.to_string()).unwrap_or_default(),
            message,
            backtrace: std::backtrace::Backtrace::force_capture().to_string(),
        });
        previous(info);
    }));
}

/// The file beside the journal's that [`spv_network_log`] writes.
#[cfg(feature = "dev-tools")]
pub const SPV_NETWORK_LOG: &str = "spv-network.log";

/// dev-tools only: the variable whose filter replaces the peer lines of [`SPV_NETWORK_LOG`]
/// (trace; the architect's recipe, `docs/tasks/reviews/.md`).
#[cfg(feature = "dev-tools")]
pub const SPV_LOG: &str = "EVOLITE_SPV_LOG";

/// dev-tools only (QA builds; SPV P0): dash-spv's own lines about its peers —
/// `dash_spv::network` at info and above, a ban and its reason among them («Manually banning
/// peer … invalid block headers: …») — appended to [`SPV_NETWORK_LOG`] in the journal's folder
/// `dir`, one plain line each. The release installs no `tracing` subscriber, so there they go
/// nowhere. Those lines name peers' addresses, which the journal itself never holds.
#[cfg(feature = "dev-tools")]
pub fn spv_network_log(dir: &Path) {
    let Some(subscriber) = spv_network_subscriber(dir) else {
        return;
    };
    // Already set (a second call): the first stays.
    let _ = tracing::subscriber::set_global_default(subscriber);
}

#[cfg(feature = "dev-tools")]
fn spv_network_subscriber(dir: &Path) -> Option<impl tracing::Subscriber + Send + Sync> {
    // `EVOLITE_SPV_LOG`'s filter when it is set (one QA run's trace), else the
    // peer lines.
    let only_network = custom_spv_filter().unwrap_or_else(|| {
        tracing_subscriber::filter::Targets::new()
            .with_target("dash_spv::network", tracing::Level::INFO)
            // The header sync's own warnings and errors (a lost drain, a restart of
            // its pipeline), which the peer lines alone did not show.
            .with_target("dash_spv::sync::block_headers", tracing::Level::WARN)
    });
    spv_network_subscriber_with_targets(dir, only_network)
}

#[cfg(feature = "dev-tools")]
fn spv_network_subscriber_with_targets(
    dir: &Path,
    only_network: tracing_subscriber::filter::Targets,
) -> Option<impl tracing::Subscriber + Send + Sync> {
    use tracing_subscriber::filter::{FilterExt, filter_fn};
    use tracing_subscriber::layer::SubscriberExt;
    let _ = std::fs::create_dir_all(dir);
    let file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(dir.join(SPV_NETWORK_LOG))
        .ok()?;
    let lines = tracing_subscriber::fmt::layer()
        .with_ansi(false)
        .with_writer(std::sync::Mutex::new(file));
    use tracing_subscriber::Layer;
    // The SDK's retries for a node behind, counted for the journal's pool_pass.
    let stale = tracing_subscriber::filter::Targets::new()
        .with_target("dash_sdk::sync", tracing::Level::WARN);
    diag::count_stale_retries();
    Some(
        tracing_subscriber::registry()
            .with(lines.with_filter(
                only_network.and(filter_fn(|meta| safe_network_target(meta.target()))),
            ))
            .with(StaleRetries.with_filter(stale)),
    )
}

/// Even a blanket trace must exclude transport credentials and wallet events.
/// The SDK logs peer identities on contact scans, replies and recovery paths.
#[cfg(feature = "dev-tools")]
fn safe_network_target(target: &str) -> bool {
    // The SDK also logs the identity on a stale proof, outside platform-wallet.
    !target.starts_with("dash_sdk::platform::dashpay")
        && !target.starts_with("dash_sdk::platform::private_document")
        && !matches!(
            target.split("::").next(),
            Some("ureq" | "ureq_proto" | "ureq-proto" | "platform_wallet" | "platform-wallet")
        )
}

/// (Dev-tools): counts the SDK's «retrying request» lines whose error is a node
/// behind (`StaleNode`) into [`diag::stale_retry`]; writes nothing.
#[cfg(feature = "dev-tools")]
struct StaleRetries;

#[cfg(feature = "dev-tools")]
impl<S: tracing::Subscriber> tracing_subscriber::Layer<S> for StaleRetries {
    fn on_event(&self, event: &tracing::Event<'_>, _: tracing_subscriber::layer::Context<'_, S>) {
        if stale_retry_line(event) {
            diag::stale_retry();
        }
    }
}

/// Whether `event` is the SDK's «retrying request» for a node behind.
#[cfg(feature = "dev-tools")]
fn stale_retry_line(event: &tracing::Event<'_>) -> bool {
    #[derive(Default)]
    struct Fields {
        message: String,
        error: String,
    }
    impl tracing::field::Visit for Fields {
        fn record_debug(&mut self, field: &tracing::field::Field, value: &dyn std::fmt::Debug) {
            match field.name() {
                "message" => self.message = format!("{value:?}"),
                "error" => self.error = format!("{value:?}"),
                _ => {}
            }
        }
    }
    let mut fields = Fields::default();
    event.record(&mut fields);
    fields.message.contains("retrying request") && fields.error.contains("StaleNode")
}

/// The system's name and version, e.g. ("windows", "10.0.26200").
pub fn os() -> (&'static str, String) {
    (std::env::consts::OS, os_version())
}

#[cfg(windows)]
fn os_version() -> String {
    // RtlGetVersion tells the truth; GetVersionEx answers 6.2 to an app without a manifest.
    #[repr(C)]
    struct OsVersionInfo {
        size: u32,
        major: u32,
        minor: u32,
        build: u32,
        platform: u32,
        service_pack: [u16; 128],
    }
    #[link(name = "ntdll")]
    unsafe extern "system" {
        fn RtlGetVersion(info: *mut OsVersionInfo) -> i32;
    }
    let mut info = OsVersionInfo {
        size: size_of::<OsVersionInfo>() as u32,
        major: 0,
        minor: 0,
        build: 0,
        platform: 0,
        service_pack: [0; 128],
    };
    // SAFETY: a structure of the documented layout with its size set, written by the call.
    if unsafe { RtlGetVersion(&mut info) } == 0 {
        format!("{}.{}.{}", info.major, info.minor, info.build)
    } else {
        String::new()
    }
}

#[cfg(target_os = "macos")]
fn os_version() -> String {
    std::process::Command::new("sw_vers")
        .arg("-productVersion")
        .output()
        .ok()
        .and_then(|o| String::from_utf8(o.stdout).ok())
        .map(|s| s.trim().to_owned())
        .unwrap_or_default()
}

#[cfg(not(any(windows, target_os = "macos")))]
fn os_version() -> String {
    std::fs::read_to_string("/proc/sys/kernel/osrelease")
        .map(|s| s.trim().to_owned())
        .unwrap_or_default()
}

/// The start record.
pub fn build(
    language: &'static str,
    dark: bool,
    scale: f32,
    network: evolite_api::Network,
    own_node: bool,
    demo: bool,
) -> Build {
    let (os, os_version) = os();
    Build {
        version: env!("CARGO_PKG_VERSION"),
        commit: COMMIT,
        profile: profile(),
        os,
        os_version,
        language,
        theme: if dark { "dark" } else { "light" },
        scale,
        network: match network {
            evolite_api::Network::Testnet => "testnet",
            evolite_api::Network::Mainnet => "mainnet",
        },
        own_node,
        demo,
        features: if cfg!(feature = "dev-tools") {
            "dev-tools"
        } else {
            ""
        },
        spv_log: spv_log_kind(),
    }
}

/// What `spv-network.log` holds, for the journal's start line ([`Build::spv_log`]).
fn spv_log_kind() -> &'static str {
    #[cfg(feature = "dev-tools")]
    return if custom_spv_filter().is_some() {
        "custom"
    } else {
        "network"
    };
    #[cfg(not(feature = "dev-tools"))]
    "none"
}

/// dev-tools only (trace): the `tracing` filter `EVOLITE_SPV_LOG` gives, in the
/// `target=level,…` form (e.g. `dash_spv=debug,key_wallet_manager=debug`); `None` when it is
/// not set or does not parse.
#[cfg(feature = "dev-tools")]
fn custom_spv_filter() -> Option<tracing_subscriber::filter::Targets> {
    std::env::var(SPV_LOG).ok()?.parse().ok()
}

/// A screen's name for the journal.
pub fn screen_name(screen: crate::screens::Screen) -> &'static str {
    use crate::screens::Screen::*;
    match screen {
        Welcome => "welcome",
        Unlock => "unlock",
        Overview => "overview",
        Send => "send",
        Receive => "receive",
        Activity => "activity",
        Identity => "identity",
        Contacts => "contacts",
        Shielded => "shielded",
        Apps => "apps",
        Collection => "collection",
        Tokens => "tokens",
        TokenPage => "token_page",
        Masternodes => "masternodes",
        Budget => "budget",
        Proposals => "proposals",
        Workshop => "workshop",
        Settings => "settings",
        CreateIdentity => "create_identity",
        IdentityKeys => "identity_keys",
        Onboarding(_) => "onboarding",
        #[cfg(feature = "dev-tools")]
        Probe => "probe",
    }
}

/// Screens and long frames, as the window goes.
#[derive(Default)]
pub struct FrameWatch {
    screen: Option<&'static str>,
    last_slow: Option<std::time::Instant>,
    /// When the screen shown was opened, a wheel turned since, and the scroll causes told.
    opened: Option<std::time::Instant>,
    wheel_here: bool,
    told: Vec<&'static str>,
    /// The person scrolled this screen (wheel, drag, keys): a shift since is theirs.
    own_scroll: bool,
    /// The shift of this screen is told.
    shift_told: bool,
}

/// How long after a screen opens its scroll input goes to the journal.
const SCROLL_WATCH: std::time::Duration = std::time::Duration::from_secs(1);

thread_local! {
    /// The main scroll area's offset from its top, as the screen drawn last reported it.
    static SCREEN_OFFSET: std::cell::Cell<f32> = const { std::cell::Cell::new(0.0) };
}

/// The screen's main scroll area is `y` points below its top. Called once a frame by the
/// screens that have one; a number in a cell, nothing allocated.
pub fn screen_offset(y: f32) {
    SCREEN_OFFSET.with(|o| o.set(y));
}

/// The kinds of input in a frame that can scroll a screen.
#[derive(Clone, Copy, Debug, Default)]
pub struct ScrollInput {
    /// A wheel event in this frame.
    pub raw_wheel: bool,
    /// Scroll egui hands out this frame, from the wheel's smoothing.
    pub smooth_wheel: bool,
    pub drag: bool,
    pub accesskit_scroll: bool,
    pub accesskit_focus: bool,
    /// Tab, an arrow, Page Up or Down, Home, End or Space.
    pub key: bool,
    /// Text typed, pasted or deleted: a focused field then scrolls to its cursor.
    pub text: bool,
    /// Our code asked for a scroll (`scroll_to_me`, `scroll_to_rect`, [`ask_scroll`]). Set by
    /// [`Self::of_frame`].
    pub scroll_asked: bool,
    /// A text field with focus took text, and so scrolls to its cursor. Set by
    /// [`Self::of_frame`].
    pub typing: bool,
}

pub use evolite_ui_kit::scroll::ask_scroll;

impl ScrollInput {
    /// This frame's input, with the scrolls our code or a focused field asked for since the last.
    pub fn of_frame(ctx: &egui::Context) -> Self {
        let mut seen = ctx.input(Self::of);
        seen.scroll_asked = evolite_ui_kit::scroll::take_asked(ctx);
        seen.typing = seen.text && ctx.memory(|m| m.focused().is_some());
        seen
    }

    pub fn of(i: &egui::InputState) -> Self {
        use egui::accesskit::Action;
        let mut seen = Self {
            smooth_wheel: i.smooth_scroll_delta != egui::Vec2::ZERO,
            drag: i.pointer.is_decidedly_dragging(),
            ..Default::default()
        };
        for event in &i.events {
            match event {
                egui::Event::MouseWheel { .. } => seen.raw_wheel = true,
                egui::Event::AccessKitActionRequest(request) => match request.action {
                    Action::Focus => seen.accesskit_focus = true,
                    Action::ScrollIntoView
                    | Action::ScrollDown
                    | Action::ScrollUp
                    | Action::ScrollLeft
                    | Action::ScrollRight
                    | Action::ScrollToPoint
                    | Action::SetScrollOffset => seen.accesskit_scroll = true,
                    _ => {}
                },
                egui::Event::Key {
                    key, pressed: true, ..
                } => {
                    use egui::Key::*;
                    if matches!(
                        key,
                        Tab | ArrowUp | ArrowDown | PageUp | PageDown | Home | End | Space
                    ) {
                        seen.key = true;
                    }
                    if matches!(key, Backspace | Delete) {
                        seen.text = true;
                    }
                }
                egui::Event::Text(_) | egui::Event::Paste(_) => seen.text = true,
                _ => {}
            }
        }
        seen
    }
}

impl FrameWatch {
    pub fn screen(&mut self, name: &'static str) {
        self.screen_at(name, std::time::Instant::now());
    }

    fn screen_at(&mut self, name: &'static str, now: std::time::Instant) {
        if self.screen != Some(name) {
            self.screen = Some(name);
            self.opened = Some(now);
            self.wheel_here = false;
            self.told.clear();
            self.own_scroll = false;
            self.shift_told = false;
            SCREEN_OFFSET.with(|o| o.set(0.0));
            diag::record(Record::Screen { name });
        }
    }

    /// The input of this frame that can scroll the screen, to the journal while it is
    /// new, each cause once.
    pub fn scroll_input(&mut self, seen: ScrollInput) {
        let Some(screen) = self.screen else {
            return;
        };
        for cause in self.new_causes(seen, std::time::Instant::now()) {
            diag::record(Record::ScrollMoved { screen, cause });
        }
    }

    /// The causes in `seen` not told yet for this screen, while it is in its first second.
    fn new_causes(&mut self, seen: ScrollInput, now: std::time::Instant) -> Vec<&'static str> {
        if self
            .opened
            .is_none_or(|at| now.duration_since(at) >= SCROLL_WATCH)
        {
            return Vec::new();
        }
        if seen.raw_wheel {
            self.wheel_here = true;
        }
        if seen.raw_wheel || seen.drag || seen.key {
            self.own_scroll = true;
        }
        let causes = [
            (seen.raw_wheel, "wheel"),
            // Smoothing of a turn that began before the screen opened.
            (seen.smooth_wheel && !self.wheel_here, "wheel_before"),
            (seen.drag, "drag"),
            (seen.accesskit_scroll, "accesskit_scroll"),
            (seen.accesskit_focus, "accesskit_focus"),
            (seen.key, "key"),
            (seen.scroll_asked, "scroll_asked"),
            (seen.typing, "typing"),
        ];
        let mut new = Vec::new();
        for (on, cause) in causes {
            if on && !self.told.contains(&cause) {
                self.told.push(cause);
                new.push(cause);
            }
        }
        new
    }

    /// The screen's main area left its top by itself while new: to the journal, once.
    pub fn scroll_offset(&mut self) {
        let Some(screen) = self.screen else {
            return;
        };
        let offset = SCREEN_OFFSET.with(std::cell::Cell::get);
        if let Some(px) = self.shift(offset, std::time::Instant::now()) {
            diag::record(Record::ScrollShift { screen, px });
        }
    }

    /// The points to tell for `offset`: in the screen's first second, before the person scrolled
    /// it, a whole point or more, once a visit.
    fn shift(&mut self, offset: f32, now: std::time::Instant) -> Option<u32> {
        let new = self
            .opened
            .is_some_and(|at| now.duration_since(at) < SCROLL_WATCH);
        if !new || self.own_scroll || self.shift_told || offset < 1.0 {
            return None;
        }
        self.shift_told = true;
        Some(offset.round() as u32)
    }

    /// A frame of `took`: noted past 250 ms, once in 10 s at most.
    pub fn frame(&mut self, took: std::time::Duration) {
        let slow = took >= std::time::Duration::from_millis(250);
        let quiet = self
            .last_slow
            .is_none_or(|at| at.elapsed() >= std::time::Duration::from_secs(10));
        if slow && quiet {
            self.last_slow = Some(std::time::Instant::now());
            diag::record(Record::SlowFrame {
                ms: took.as_millis() as u64,
            });
        }
    }
}

/// The contacts whose «cannot pay by DashPay yet» was told to the journal in this run.
static CHANNEL_BROKEN_TOLD: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());

/// R-6: Send refuses a contact with a broken payment channel before anything
/// reaches the core, so the journal hears it from here — `contact_channel_broken`, no name, no
/// id — once per contact in a run, not every frame it is shown. Whether it was written now.
pub fn channel_broken_shown(identity_id: &str) -> bool {
    let mut told = CHANNEL_BROKEN_TOLD
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    if told.iter().any(|id| id == identity_id) {
        return false;
    }
    told.push(identity_id.to_owned());
    drop(told);
    diag::record(Record::ContactChannelBroken);
    true
}

#[cfg(test)]
mod tests {
    #[cfg(feature = "dev-tools")]
    #[test]
    fn custom_network_logging_excludes_rpc_transport_metadata() {
        assert!(super::safe_network_target("dash_spv::network"));
        for target in ["ureq", "ureq::run", "ureq_proto::client", "ureq-proto"] {
            assert!(!super::safe_network_target(target));
        }
    }

    #[cfg(feature = "dev-tools")]
    #[test]
    #[allow(
        clippy::cognitive_complexity,
        reason = "tracing's macros expand into branches (over 30 on Linux and macOS); a test"
    )]
    fn verbose_spv_trace_does_not_write_rpc_fields_or_private_contacts() {
        let logs = std::env::temp_dir().join(format!(
            "evolite-rpc-trace-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir(&logs).unwrap();
        let targets =
            tracing_subscriber::filter::Targets::new().with_default(tracing::Level::TRACE);
        let subscriber = super::spv_network_subscriber_with_targets(&logs, targets).unwrap();
        tracing::subscriber::with_default(subscriber, || {
            tracing::info!(target: "dash_spv::network", "safe-control");
            tracing::warn!(target: "ureq", header = "private-marker");
            tracing::info!(target: "ureq::run", "private-marker");
            tracing::debug!(target: "ureq_proto::client", "private-marker");
            tracing::trace!(target: "ureq-proto", "private-marker");
            tracing::warn!(target: "platform_wallet::wallet::identity::network::private_contact_requests", sender = "private-marker");
            tracing::trace!(target: "platform_wallet::wallet::shielded", "private-marker");
            tracing::error!(target: "platform-wallet", "private-marker");
            tracing::debug!(target: "dash_sdk::platform::dashpay::private_contact_request", identity = "private-marker");
            tracing::warn!(target: "dash_sdk::platform::private_document_scan", "private-marker");
        });
        let file = logs.join(SPV_NETWORK_LOG);
        let report = std::fs::read_to_string(&file).unwrap();
        std::fs::remove_file(file).unwrap();
        std::fs::remove_dir(logs).unwrap();
        assert!(report.contains("safe-control"));
        assert!(!report.contains("private-marker"));
    }

    use super::*;

    /// R-6: the refusal on Send is written once per contact in a run.
    #[test]
    fn a_broken_channel_is_told_once_per_contact() {
        assert!(channel_broken_shown("bug231-test-a"));
        assert!(
            !channel_broken_shown("bug231-test-a"),
            "the next frames say nothing"
        );
        assert!(
            channel_broken_shown("bug231-test-b"),
            "another contact is its own line"
        );
    }

    /// A screen that leaves its top by itself in its first second is told once, with how
    /// far; not when the person scrolled it, not after that second, not a stray fraction.
    #[test]
    fn a_screen_that_moves_by_itself_while_new_is_told_once() {
        let t0 = std::time::Instant::now();
        let at = |ms| t0 + std::time::Duration::from_millis(ms);
        let mut watch = FrameWatch::default();
        watch.screen_at("activity", t0);
        assert_eq!(watch.shift(0.4, at(10)), None, "a fraction");
        assert_eq!(watch.shift(78.4, at(50)), Some(78));
        assert_eq!(watch.shift(90.0, at(60)), None, "once");
        watch.screen_at("overview", at(100));
        assert_eq!(watch.shift(40.0, at(1_200)), None, "after a second");
        watch.screen_at("identity", at(1_300));
        let turned = ScrollInput {
            raw_wheel: true,
            ..Default::default()
        };
        watch.new_causes(turned, at(1_310));
        assert_eq!(
            watch.shift(120.0, at(1_320)),
            None,
            "the person scrolled it"
        );
    }

    /// In a screen's first second each kind of scroll input is told once; a turn of the
    /// wheel from before it opened is told apart from one on it; after that second, nothing.
    #[test]
    fn scroll_input_is_told_once_each_in_a_screens_first_second() {
        let t0 = std::time::Instant::now();
        let at = |ms| t0 + std::time::Duration::from_millis(ms);
        let mut watch = FrameWatch::default();
        watch.screen_at("activity", t0);
        let smooth = ScrollInput {
            smooth_wheel: true,
            ..Default::default()
        };
        assert_eq!(watch.new_causes(smooth, at(50)), ["wheel_before"]);
        assert!(watch.new_causes(smooth, at(80)).is_empty(), "once");
        let turned = ScrollInput {
            raw_wheel: true,
            smooth_wheel: true,
            key: true,
            ..Default::default()
        };
        assert_eq!(watch.new_causes(turned, at(100)), ["wheel", "key"]);
        // P3: our scroll requests and typing are told apart.
        let asked = ScrollInput {
            scroll_asked: true,
            typing: true,
            ..Default::default()
        };
        assert_eq!(watch.new_causes(asked, at(120)), ["scroll_asked", "typing"]);
        let late = ScrollInput {
            drag: true,
            ..Default::default()
        };
        assert!(
            watch.new_causes(late, at(1_200)).is_empty(),
            "after a second"
        );
        watch.screen_at("identity", at(1_300));
        let turned_here = ScrollInput {
            raw_wheel: true,
            smooth_wheel: true,
            ..Default::default()
        };
        assert_eq!(
            watch.new_causes(turned_here, at(1_350)),
            ["wheel"],
            "a turn on this screen is no turn from before"
        );
        assert_eq!(watch.new_causes(smooth, at(1_400)), Vec::<&str>::new());
    }

    #[test]
    fn knows_the_system_and_the_build() {
        let (os, version) = os();
        assert!(!os.is_empty());
        if cfg!(windows) {
            assert!(version.starts_with("10."), "{version}");
        }
        assert!(!COMMIT.is_empty());
    }

    /// SPV P0: in a dev-tools build the file appears beside the journal and gets
    /// dash-spv's network lines, a ban among them, and nothing from other targets.
    #[cfg(feature = "dev-tools")]
    #[test]
    #[allow(
        clippy::cognitive_complexity,
        reason = "tracing's macros expand into branches (over 30 on Linux and macOS); a test"
    )]
    fn spv_network_lines_go_to_their_file_beside_the_journal() {
        let logs = std::env::temp_dir()
            .join(format!("evolite-spv-network-{}", std::process::id()))
            .join("logs");
        let _ = std::fs::remove_dir_all(&logs);
        let subscriber = super::spv_network_subscriber(&logs).expect("the file opens");
        tracing::subscriber::with_default(subscriber, || {
            tracing::info!(
                target: "dash_spv::network::manager",
                "Manually banning peer 1.2.3.4:9999 - reason: invalid block headers: test"
            );
            tracing::debug!(target: "dash_spv::network::manager", "below info");
            tracing::warn!(target: "dash_spv::sync", "another target");
            tracing::warn!(
                target: "dash_spv::sync::block_headers::manager",
                "restarting the header pipeline"
            );
            tracing::info!(target: "dash_spv::sync::block_headers::manager", "a header info");
        });
        let written = std::fs::read_to_string(logs.join(super::SPV_NETWORK_LOG)).unwrap();
        assert!(
            written.contains("Manually banning peer 1.2.3.4:9999"),
            "{written}"
        );
        assert!(written.contains("invalid block headers"), "{written}");
        assert!(!written.contains("below info"), "{written}");
        assert!(!written.contains("another target"), "{written}");
        // The header sync's warnings, not its info.
        assert!(
            written.contains("restarting the header pipeline"),
            "{written}"
        );
        assert!(!written.contains("a header info"), "{written}");
        assert_eq!(written.lines().count(), 2, "two lines: {written}");
        let _ = std::fs::remove_dir_all(logs.parent().unwrap());
    }
}

#[cfg(all(test, feature = "dev-tools"))]
mod stale_retry_tests {
    use super::*;

    /// The SDK's «retrying request» for a node behind counts once; one for another
    /// error, or another line, does not.
    #[test]
    fn the_sdks_retries_for_a_node_behind_are_counted() {
        use tracing_subscriber::layer::SubscriberExt;
        diag::count_stale_retries();
        let _ = diag::take_stale_retries();
        let subscriber = tracing_subscriber::registry().with(StaleRetries);
        tracing::subscriber::with_default(subscriber, || {
            let stale = "ExecutionError { inner: StaleNode(Height { expected_height: 9 }) }";
            tracing::warn!(target: "dash_sdk::sync", retry = 1, error = ?stale, "retrying request");
            let other = "ExecutionError { inner: Proof(QuorumKeyUnavailable) }";
            tracing::warn!(target: "dash_sdk::sync", retry = 1, error = ?other, "retrying request");
            tracing::warn!(target: "dash_sdk::sync", error = ?stale, "request failed, retrying");
        });
        assert_eq!(diag::take_stale_retries(), Some(1));
        assert_eq!(diag::take_stale_retries(), Some(0), "taken");
    }
}

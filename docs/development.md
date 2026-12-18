# Development

For working on evolite: build speed, the screenshot tools, tests and how the code is laid out.
Building and running for a user is in the README. The design is in the Figma file
"evolite — UI/UX".

## Build speed

Debug info for dependencies is turned off and `rust-lld` does the linking
(`.cargo/config.toml`); it is worth excluding the `target` and `%USERPROFILE%\.cargo` folders
from Windows Defender scanning. `cargo run -p evolite-ui --example app_icon` rebuilds the app icon
from its SVG.

`--render-worker` is a flag of the app for itself: it starts itself with it as the sandboxed
picture renderer (`docs/renderer.md`).

## Screenshots and checks: the `dev-tools` feature

The tools for screenshots are left out of the release build; `--features dev-tools` puts them in.
Without it these flags are not read at all, and `--screen` or `--demo` start the usual wallet.

```
cargo run --bin evolite --features dev-tools -- --demo                             # the demo wallet with the example from the mockups
cargo run --bin evolite --features dev-tools -- --screen overview --theme light    # a screen from the mockups on the demo wallet
cargo run --bin evolite --features dev-tools -- --screen send --lang ar --screenshot send.png   # a screenshot, then exit
cargo run --bin evolite --features dev-tools -- --open activity --data-dir <folder> --screenshot a.png   # the real wallet, read only
```

`--bin evolite` is needed: the workspace has several binaries and no default one.

- `--demo` — the demo core with the example from the mockups.
- `--screen <name>` — a screen in its mockup state; always on the demo wallet.
- `--open <name>` — the same screen over the real wallet in `--data-dir`, read only: nothing is
  sent that changes it, no settings are written. The vault opens with the password from
  `EVOLITE_SHOT_PASSWORD`; the shot waits for the sync and `EVOLITE_SHOT_SETTLE` seconds more
  (15 by default).
- `--screenshot <file.png>` — save the window once everything is drawn, then exit.
- `--window <W>x<H>` — the window size in points, for screenshots of small screens.
- `--zoom <f>` — the app drawn `f` times larger (0.5 to 4) with the layout as at 1×:
  `--window 1280x800 --zoom 2` saves a 2560 × 1600 shot.
- `--stop-after <step>` — the real core ends the process after that step of an operation, for
  QA to continue it after a restart (`asset-lock`, BUG-160).

Screens: `welcome`, `overview`, `send`, `receive`, `activity`, `identity`, `create-identity`,
`contacts`, `shielded`, `apps`, `collection`, `settings`, `probe` (a check of writing systems);
with dialogs and states open — for example `send-confirm`, `activity-card`,
`identity-unfinished`, `add-contact`, `shield`, `connect`, `gift`, `phrase`,
`appearance`, `about`, `report`, `wallets`, `wallet-menu`, `wallet-switch`; onboarding steps —
`create`, `verify`, `password`, `restore`, `dashpay`, `sync`. The full list is
`cli::PRESETS` in `crates/evolite-ui/src/cli.rs`: the Tab sweep goes through it, and a test fails
for a preset the code knows that is not in it. An unknown name opens Welcome.

Screenshots are not kept in git: the app takes them itself (`--screen … --screenshot …`).

## Tests

For an isolated UI test edit after a full green check, run
`bash /c/reps/tools/check-branch.sh --affected-from <full-green-sha> --target-dir <role-target> -j 2`
from the committed task worktree with current dev merged. The checker compares both trees, requires
the original full report, and writes a separate affected report after verifying the selected test
names. Use the usual merge command. It rechecks the baseline and revision at admission. Shared
helpers, unknown files, changes to product code and dependencies still need a full check.

```
cargo t                                         # all tests: cargo test --workspace (an alias)
cargo t --features evolite-ui/dev-tools         # the same with the screenshot tools and the demo core
cargo test -p evolite-ui --no-default-features --features dev-tools   # only the interface on the demo wallet, seconds
cargo t live_real_send -- --ignored --nocapture # one live test on testnet
```

`--no-default-features` alone builds the demo-only app as well (the demo is its only core); with
`dev-tools` the tests of the flags and presets and the picture path through the renderer run too.

Run tests with `cargo t` (the whole workspace) and pick them by name: building a single package
(`-p`) enables a different set of features in its dependencies, and then almost the whole
Platform stack is rebuilt. Live tests (`#[ignore]`) go to testnet and take the phrase and the
names of test identities from `.env.test.local` (template: `.env.test.example`; the file never
goes into git). They run on a copy of a "warm" wallet in `%TEMP%\evolite-live-warm`: restoring the
phrase creates it once (about 10 minutes), and each test on a copy only catches up with new
blocks.

### What CI checks

`.github/workflows/ci.yml` runs on every pull request to `dev` or `master`, on every push to them
and by hand (`workflow_dispatch`). Each check is a command you can run here as it is; the Rust
release is the one in `rust-toolchain.toml` (rustup picks it up), so a new stable release does not
change what CI says. Live tests (`#[ignore]`) never run in CI.

Checks, each running its commands in this order:

| Check | Commands |
|---|---|
| `linux` | `cargo fmt --all --check` |
| | `bash scripts/internal-doc-refs.sh` (no new pointers at the team's working papers in the code, see below) |
| | `cargo clippy --workspace --all-targets --locked --features evolite-ui/dev-tools -- -D warnings` |
| | `bash scripts/release-deps-guard.sh` (dpp's validation turned on by dash-sdk alone, no network or TLS under jsonschema; all six release targets) |
| | `cargo deny --all-features --locked check` (`deny.toml`: RustSec advisories, licences, sources; jsonschema only under dpp with `draft202012` only; all six release targets) |
| | `cargo machete` (no dependency that no crate uses) |
| | `cargo test --workspace --locked` |
| | `cargo test --workspace --locked --features evolite-ui/dev-tools` |
| | `umask 0002 && cargo test --workspace --locked private_folders` (Linux and macOS: the folders evolite makes pass the check of the wallet's database, BUG-94) |
| | `cargo check -p evolite-ui --no-default-features --features dev-tools --locked` (in its own `CARGO_TARGET_DIR`: `-p` builds other features of the dependencies) |
| `windows` | `cargo test --workspace --locked` |
| | `cargo test --workspace --locked --features evolite-ui/dev-tools` |
| | `cargo clippy --workspace --all-targets --locked -- -D warnings` (the code under `cfg(windows)`) |
| `macos` | `cargo test --workspace --locked --no-fail-fast` |
| | `cargo test --workspace --locked --features evolite-ui/dev-tools --no-fail-fast` |
| | `umask 0002 && cargo test --workspace --locked private_folders` |
| | `cargo clippy --workspace --all-targets --locked -- -D warnings` (the code under `cfg(target_os = "macos")`) |
| `coverage` | on pushes to `dev` and by hand only, beside the others: `cargo llvm-cov --workspace --locked --features evolite-ui/dev-tools --no-report --no-fail-fast`, then the report — see "Test coverage" |

Security checks, besides `cargo deny` and `cargo machete` in `linux`:

| Workflow | What it checks |
|---|---|
| `nightly.yml`, job `security` | `cargo deny --all-features --locked check` and `cargo audit` (the advisory exceptions are read from `deny.toml` for both) against the current `Cargo.lock` nightly; a new RustSec advisory is caught without waiting for a push |
| `codeql.yml` | GitHub Code Scanning (CodeQL for Rust, `security-and-quality` queries) on pushes to `dev`/`master`, pull requests, nightly schedule (analyzes `dev`) and by hand; alerts go to Security → Code scanning and pull requests |
| `dependency-review.yml` | on pull requests to `dev`/`master`: fails on added dependencies with a known vulnerability of moderate severity or higher and comments the summary |
| `scorecard.yml` | OpenSSF Scorecard weekly on the default branch (and on pushes to `master`): supply-chain and CI/CD practices; SARIF goes to code scanning |
| `ci.yml` job `workflows` (`zizmor`), `build.yml` (`ci/binary-deps.py`, `scripts/check-windows-imports.ps1`) | workflow security (injections, permissions, unpinned actions), the system DLL allowlist and the static Windows runtime |

GitHub's own Dependabot alerts and security updates, secret scanning and push protection are repository settings (Security → Code security), not workflow files; they must be kept enabled there.

The lints are set once for the workspace (`[workspace.lints]` in `Cargo.toml`, thresholds in
`clippy.toml`): clippy's default set plus a few rules of ours, each with its reason in
`Cargo.toml` — `dbg!`, `todo!`, `unimplemented!` and an `unsafe` block without a `// SAFETY:`
comment are errors; `println!`/`eprintln!` outside `main.rs`, a function over 150 lines or over
30 of cognitive complexity are warnings; `unwrap`/`expect` in `evolite-core`, `evolite-chain` and
`evolite-local`, and indexing in `evolite-chain/src/platform` and `evolite-render` (bytes from
outside) are warnings. Tests are exempt from unwrap, expect, indexing and printing. Every warning
is an error in CI. When a lint is wrong for one place, allow it on that item only, with the reason
in it (an `allow` without a reason is a Must on review):

```rust
#[allow(
    clippy::too_many_arguments,
    reason = "the fields of the transition as Platform defines it; a struct would only rename them"
)]
fn sign_transition(/* … */) {}
```

The `allow`s that came with these rules (TECH-quality-stage1) say «split it / check its bounds
when this function next changes»: whoever changes such a function next does that and removes the
line.

Before handing a branch over, besides clippy and the tests, run the two dependency checks CI runs
(`cargo install --locked cargo-deny@0.22.2 cargo-machete@0.10.1` once):

```
cargo deny --all-features check   # advisories, licences, sources, bans (deny.toml)
cargo machete                     # unused dependencies; a false one goes to [package.metadata.cargo-machete] with why
```

A new advisory that has no fix yet goes to `[advisories] ignore` with its reason and a review
date; a new licence is a decision (the lead's), not a line added to turn CI green.

Mutants of the branch's changed functions run apart from the full check, at night or when a
branch is handed over: `bash /c/reps/tools/mutants-branch.sh --target-dir <your dir>` from the
worktree's root (`cargo install --locked cargo-mutants@27.1.0` once). It runs
`cargo mutants --in-diff` against dev (`.cargo/mutants.toml` says what is left out) and writes the
mutants no test catches to `docs/tasks/checks/<branch>-<commit>-mutants.txt`. At this stage they
do not make anything red: read them, and add the test that catches the ones that matter. It is
not a step of `check-branch.sh` because one mutant of `evolite-ui` takes about half an hour with
its baseline build and tests.

A new Rust release is taken on purpose, in a small pull request of its own: `channel` in
`rust-toolchain.toml` (and the release in `linux-check/Dockerfile`), with the fixes its new
lints ask for.

### Test coverage

How much of the code the tests run, by crate — a baseline: nothing fails on the numbers. CI's
`coverage` check measures every push to `dev`; the run's page has the lines by crate, and the
artifact `coverage` the whole report: `coverage-summary.txt`, `coverage-production.txt`,
`coverage.json`, `coverage-html/` (open `coverage-html/html/index.html`). Locally, with
[cargo-llvm-cov](https://github.com/taiki-e/cargo-llvm-cov) 0.9.2 and the toolchain's
`llvm-tools-preview` component (installing either asks the customer first):

```sh
cargo llvm-cov --workspace --locked --features evolite-ui/dev-tools --no-report --no-fail-fast
cargo llvm-cov report --json --output-path coverage.json --ignore-filename-regex '(^|/)(vendor|\.cargo|\.rustup)/'
python3 scripts/coverage-summary.py coverage.json --modules 20
```

`--no-fail-fast` keeps the other test binaries' profiles when one binary has a failure; the CI
coverage job also skips the known timing flake `credit_demo::training_identity_can_be_made_without_a_name`
(`-- --skip …`), which still runs in the ordinary test jobs. The instrumented build lives in
`<target>/llvm-cov-target`, beside the ordinary one: count on its size on a full disk.
`evolite-ui`'s line is apart — its code is mostly drawn, and kittest runs it on the demo core.
`--modules N` lists the N least covered files of the core and the chain with 50 lines or more:
where untested paths are likely.

The all-lines baseline keeps its format for history. A derived production-only view is written
to `coverage-production.txt` in the same artifact and can be printed locally with:

```sh
python3 scripts/coverage-summary.py coverage.json --production --source-root . --sha "$(git rev-parse HEAD)" --modules 20
```

`--production` rescans the checkout at `--source-root` (the measured revision), excludes inline
`#[cfg(test)]` modules and items (including `all(test, ...)` forms) and test-only
`#[cfg(test)] mod ...;` module files from both lines and functions, and lists `#[ignore]` tests
separately; ignored live tests are never run. The report is derived by recalculating lines and functions from
llvm-cov JSON function regions with the excluded lines removed, so it is not an arithmetically
subtracted variant of `coverage-summary.txt`; it records the SHA, artifact path, source root,
ignored tests and excluded ranges. The scan fails if a covered source file is missing or the
JSON lacks function regions.

CI runs on Ubuntu 24.04, so Windows-only blocks (`#[cfg(windows)]` in setup, render and
memlock) and Unix-only blocks differ from a local Windows run; compare runs from the same
platform and feature set. `scripts/test_coverage_summary.py` checks the script in the coverage
job.

### Comments and task ids

The task cards are outside git and the public repository, so a comment says why in its own words:
no `BUG-…`, `FEAT-…`, `SEC-…`, `SYNC-…`, `TECH-…` or `PV…` in a comment of `crates/`. The id
goes into the commit message and the handoff.

- A test's name says the behaviour; it keeps no task id.
- Guard: `crates/evolite-common/src/task_ids_guard.rs` — `cargo t no_task_id_in_the_comments`
  fails on an id in a comment of `crates/` (Rust and TOML; strings and code are not read). No
  crate is exempt.

Comments in the code do not point at the team's working papers (`docs/tasks`, `docs/team`,
`docs/design`, `docs/analysis`, `docs/architecture`, reviews, handoffs, `decisions.md`, `QUEUE.md`,
`TEAM.md`): they are not in the repository, so the comment itself says what the code does and why.
Docs that are in git (`docs/development.md`, `docs/verify.md`, `docs/installer.md`) may be named.
`bash scripts/internal-doc-refs.sh` checks it: a new pointer is an error; the ones that were there
before the rule are counted a file a line in `scripts/internal-doc-refs.allow`, which only shrinks.
Only comment lines are read (the first non-space is `//`, `/*`, `*` or `#`): code lines, string
literals, fixtures and a comment trailing code on the same line are not matched, so write the
comment on its own line. `bash scripts/internal-doc-refs.sh --self-test` checks the guard in a
temporary repository. A task's number alone (`BUG-.`, `FEAT-.`) is not such a pointer and is not
checked here.

## Architecture

The interface and the wallet exchange the types defined in
`evolite-api`.

| Crate | What is inside | What is not there |
|---|---|---|
| `crates/evolite-api` | Commands (`Command`), answers (`Event`), a snapshot of everything the screens show (`Snapshot`). Amounts are in duffs, times in Unix seconds. The phrase and the password have their own types: they are never printed and are wiped (`zeroize`). | Logic, and a type for a private key: keys never leave the core. |
| `crates/evolite-common` | What every part of the core shares, with no Platform stack: the network this process runs on, the diagnostic journal, the rules of names, payment notes and phrases, which balances a line of history moves. | The wallet's files, the chain. |
| `crates/evolite-coinjoin` | CoinJoin, phase A (FEAT-0030): denominations, rounds of mixing, which transactions are mixing ones — to show and spend coins mixed elsewhere. Depends only on `dashcore` (R-1). | Mixing itself (phase B). |
| `crates/evolite-memlock` | The open wallet's phrase and seed in memory locked in RAM, out of the page and hibernation files (SEC-5). The one core crate with `unsafe`. | Anything else. |
| `crates/evolite-art` | NFT pictures and avatars for the core: asks the sandboxed renderer, keeps what it drew. | Decoding: that is `evolite-render`, in its own process. |
| `crates/evolite-demo` | The demo core: the example wallet from Figma behind the same commands. | Keys, the network. |
| `crates/evolite-local` | The files of a wallet's folder: the vault, the list of wallets, what the wallet did, notes, the small JSON files. | The chain, Platform. |
| `crates/evolite-chain` | dash-spv, platform-wallet and dash-sdk behind our wrappers: the chain and its sync, the store, identities, DashPay, the pool, NFTs, apps, and turning what they report into what the screens show. | The operations and the core's state. |
| `crates/evolite-core` | The wallet on its own thread. `Core::real` (`real/`): the wallet's state and its operations (payments, identities, DashPay, the pool, apps), over `evolite-chain` and `evolite-local`. `Core::mock`, from `evolite-demo`, — the demo with the example from the mockups. | egui. |
| `crates/evolite-render` | The renderer for untrusted pictures (SVG with SMIL and CSS animation, PNG, JPEG, GIF, WebP, GLB) in a separate sandboxed process — `docs/renderer.md`. | Keys, the network, the user's files. |
| [`crates/evolite-ui-kit`](../crates/evolite-ui-kit/src/lib.rs) | Shared egui components, theme, fonts, icons, accessibility, localization and right-to-left layout. Start here to reuse or customize a widget across screens. | Screen-specific state and wallet operations. |
| `crates/evolite-ui` | Screens in egui (the `evolite` binary) and the renderer without window code (`evolite-renderer`, placed alongside). | Keys, the network, the wallet's files on disk. |
| `crates/evolite-setup` | The installer and uninstaller (`evolite-setup`, `docs/installer.md`), its own crate since 2026-12-02. It takes the app's theme, fonts, i18n and right-to-left modules from `evolite-ui-kit` by `#[path]`; its catalogs are in `crates/evolite-setup/locales`. | The wallet: it only copies and removes the program. |

Dependencies point one way: `evolite-ui` → `evolite-core` → `evolite-chain` → `evolite-local`;
`evolite-chain` also takes `evolite-art`, `evolite-render` and `evolite-coinjoin`; `evolite-core`
takes `evolite-memlock` (with `real`); `evolite-art` and `evolite-demo` take `evolite-render`;
`evolite-common` and `evolite-api` are at the bottom. `evolite-ui` uses `evolite-ui-kit` for shared presentation code.

A screen receives `Ctx` — the latest snapshot, the time and a place for commands. Commands go to
the core after the frame, answers arrive as events and wake the interface; a frame never waits for
the network.

Features: `real` (default) — the real core; without it (`--no-default-features`) only the demo is
built, and everything builds in seconds. `pool` (default in `evolite-ui`) — the private pool:
Orchard proofs are a noticeable part of a clean build. `dev-tools` (`evolite-ui`, off by
default) — the screenshot flags, the mockup presets, the script probe and the demo core beside the
real one; the release and the installer are built without it. In `evolite-core` the demo core is
the `demo` feature, which `dev-tools` turns on, with `dev-stops` (`evolite-core`, `evolite-chain`:
`--stop-after`). `evolite-chain` has `test-support` for the core's tests (never in the app).

### Interface

- egui / eframe **0.36** — the same line as Dash Evo Tool.
- `crates/evolite-ui-kit` — the UI kit from Figma, its own crate: buttons, cards, fields,
  toggles, notices, dialogs, rows (`components/`), with `theme`, `icons`, `i18n`, `format`, `rtl`,
  `a11y`, `focus` and the clipboard. Almost everything is drawn by hand with `Painter`. It knows no
  screen and no core: the components that know the wallet (a payment's flow and password, the
  identities to choose from, a History line, the network and status chips, the QR scanner) stay in
  `evolite-ui/src/components`, which re-exports the kit, so a screen writes `crate::components`
  and `crate::theme` either way. Its test hooks (one language per test thread, the clipboard
  muted) are the `test-hooks` feature, which only evolite-ui's tests turn on.
- `screens/` — one file per screen; large ones get a folder (`onboarding/`, `settings/`,
  `send/`, `identity/`).
- `i18n/` (in the kit) and `locales/` (in evolite-ui) — localisation. The source language of the interface is English:
  strings are marked with the `tr!("…")` macro, and the English text is the key.
  `perl crates/evolite-ui/locales/extract.pl` collects the keys from the `tr!` marks into
  `locales/_keys.json`. The catalogs `locales/<code>.json` cover 14 languages, `ru.json` among
  them (there is no `en.json`); a test checks that every catalog covers every key. The languages'
  own names are in `locales/languages.json`. Plurals: `plural(n, tr!("payment"), tr!("payments"))`
  gives the key `"{} payment|{} payments"`, translated by CLDR plural category. Until a language
  is chosen the interface is in English; at start-up it takes the system language or the one
  from the settings. Arabic gets a mirrored frame (`rtl.rs`) and its own text order.
- `theme.rs` — colours from the Figma variables (Light / Dark); the Inter, JetBrains Mono,
  Noto Sans Arabic and Devanagari fonts ship with the app (`assets/fonts`, OFL licences alongside).
  Chinese, Japanese, Korean and the rarer Latin letters come from the system's fonts, found by
  file name in its font folders on Windows, macOS and Linux (Segoe UI / Helvetica / DejaVu,
  Microsoft YaHei / PingFang / Noto Sans CJK and the like; `theme::system_font`).
- `icons.rs` — icons and the logo from SVG (`assets/icons`), recoloured for the theme.

## Third-party licences

The release carries the notices of the crates whose licences ask for them. Besides the fonts
(`assets/fonts`, OFL), these are listed here until the release has its own list:

- `rqrr` — reading QR codes from a picture (FEAT-0006): MIT OR Apache-2.0, and ISC for the
  code ported from quirc (© Daniel Beer). The ISC notice goes into the release's licences.
- `rfd` (MIT), `arboard` with `image-data` and `wl-clipboard-rs` (MIT OR Apache-2.0), `image`
  with JPEG (`zune-jpeg`) and BMP (MIT OR Apache-2.0) — the file dialog, a picture from the
  clipboard and from a file.

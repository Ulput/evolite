<p align="center">
  <img src="docs/assets/evolite-logo.svg" alt="evolite" width="360">
</p>

# evolite

A light, **non-custodial** Dash wallet for Core and Platform, written in Rust with **egui**. The
recovery phrase and the keys exist only on your computer, encrypted with your password: no server
holds them, and nobody but you can move the funds. Everything the network sends is verified on
this computer: block headers and filters, ChainLocks and InstantLocks (BLS against its own
masternode lists), and Platform answers against GroveDB proofs.

**A testnet demo**: the coins are worth nothing. Mainnet is locked until the build on Dash
Platform 5.1 (protocol 15) has been checked on mainnet; for now evolite runs on testnet only.

## What it does

- **Core** (dash-spv):
  - receiving and sending (InstantSend, otherwise ChainLock), also one payment to several
    recipients, with a choice of which coins to spend;
  - history with fees, filters, totals and CSV export, a full card for each operation and a
    tax category for it;
  - past addresses, an address book, a payment request with a label, QR codes read from a picture
    or the clipboard, amounts in a fiat currency (optional);
  - a stuck payment can be broadcast again; the fee can be chosen (Advanced);
  - your own node instead of DNS seeds.
- **CoinJoin**: coins mixed by CoinJoin elsewhere (for example in DashPay) are shown apart and can
  be spent on their own; a mixing day is one line in History. evolite does not start mixing
  by itself yet.
- **Platform** (protocol 15; protocol 14 is still read):
  - identities from the phrase (DIP-13): discovery, creation through an asset lock that resumes
    after an interruption, private creation from the shielded pool by default, several
    identities to choose from;
  - DPNS names, contested names with the vote followed to its result, username search with
    suggestions;
  - an identity's keys: who owns each, disable, replace or add;
  - credits, a Platform address, top-ups, withdrawals and transfers.
- **Tokens**: see, receive and send Dash Platform tokens, claim distributions, buy at a token's
  price, and the issuer's actions (mint, burn, freeze, pause, price, settings).
- **DashPay**: contacts and contact requests (with search), a profile with an avatar, payments to
  addresses derived from a contact's key, importing a DashPay wallet on restore.
- **Private pool** (Orchard): shield into the pool, transfer inside it, unshield to your Core
  balance, to Platform or to an identity.
- **Apps**: sign in to Dash Platform apps with App Connect v2 (`dashpay://connect`), with a
  spending limit and an expiry; a list of connected apps to renew or disconnect. Testnet only
  for now.
- **NFTs**: the Collection shows NFTs of the open evolite standard from all your identities,
  pictures checked against their hash and drawn by a separate process with no access to the
  keys; the Workshop (Advanced) creates collections, models and series to sell or give.
- **Simple and Advanced**: chosen at first start and changed in Settings. Simple speaks plainly
  (a payment is «Done»); Advanced shows InstantLock and ChainLock, full identifiers, keys and
  coins, and adds the BIP-39 passphrase, an account's xpub, signing and verifying a message.
- **Several wallets**: each has its own phrase, password, history and settings; switching takes
  the password and no restart.
- **Security**: the phrase is encrypted with the password (Argon2id + AES-256-GCM), auto-lock
  (also Ctrl+L), one password counter for unlocking and payments with a pause after five wrong
  passwords, an encrypted backup file (also once a week), one running copy of the app per data
  folder, a phrase on the clipboard stays out of the Windows clipboard history and is cleared
  after 60 seconds.
- **Interface**: dark and light themes, 15 languages (Arabic right to left), system notifications
  on Windows, "Report a problem" by email with a journal free of personal data.

On mainnet, once it is open, Apps and payments from a Platform address stay off at first.

## Download

Installers for Windows, Linux and macOS (x86_64 and ARM64) are on the
[Releases](https://github.com/Ulput/evolite/releases) page, with their SHA-256 sums. They are not
code-signed: Windows SmartScreen warns about an unknown publisher, and on macOS open the
installer with right-click → Open.

Check the installer before you install it: [docs/verify.md](docs/verify.md) says how.

The testnet demos (`v1.0.0-demo.1`, `v1.0.0-demo.2`) are **not signed**: compare your installer's
SHA-256 with `SHA256SUMS` on the release page. That shows the download is whole, not who made it.
From the beta on, `SHA256SUMS` is signed with minisign by one of the evolite release keys (either
is valid). The keys are published here and in docs/verify.md with that release:

```
main:   <published with the first signed release>
backup: <published with the first signed release>
```

## Building

Rust through rustup: `rust-toolchain.toml` pins the release, and rustup installs it (MSVC on
Windows). And protoc 25 or newer (CI uses 32.0) in `PATH`: `dapi-grpc` and `tenderdash-proto`
generate code with it during the build.

```
winget install Google.Protobuf      # Windows
brew install protobuf               # macOS
```

On Linux take the archive from github.com/protocolbuffers/protobuf (releases): Debian and Ubuntu
ship 3.21, too old. protoc elsewhere than `PATH`: set `PROTOC` to its full path. More in
`docs/platform.md`.

Cargo takes Platform (dashpay/platform, tag v5.1.0) and rust-dashcore (tag v0.46.1, with evolite's
own patches in `vendor/rust-dashcore`) from GitHub. On Windows, Platform's repository has paths
longer than 260 characters, and cargo unpacks it only with long paths turned on in git, once per
machine:

```
git config --global core.longpaths true
```

```
cargo build --release --bin evolite --bin evolite-renderer
```

The installer for Windows, Linux and macOS is built from the same workspace: `docs/installer.md`,
"Building a release".

## Running

```
cargo run --bin evolite                                # the real wallet, testnet; data in %APPDATA%\evolite
cargo run --bin evolite -- --data-dir <folder>         # another data folder
cargo run --bin evolite -- --theme light --lang en     # theme and language for this run
```

Flags of the app: `--data-dir <folder>`, `--network testnet|mainnet`, `--theme dark|light`,
`--lang <code>` (`ru`, `en`, `uk`, `de`, `es`, `fr`, `pt-BR`, `id`, `tr`, `vi`, `zh-Hans`, `ja`,
`ko`, `hi`, `ar`).

`--network mainnet` is ignored for now: mainnet is locked until the Platform 5.1 check, so evolite
opens the network used last (testnet, unless the data folder is already on mainnet, which opens
as before in its own folder `evolite-mainnet`). The reason is printed to the console only.

## Documentation

- `docs/development.md` — for working on evolite: build speed, the screenshot tools
  (`dev-tools`), tests, the crates and the interface code.
- `docs/platform.md` — the Platform and rust-dashcore stack, what the machine needs, trust in
  quorum keys.
- `docs/platform-wallet.md` — how the core uses platform-wallet: identities, credits, DashPay,
  NFTs.
- `docs/renderer.md` — the sandboxed picture renderer.
- `linux-check/` — building, testing and taking screenshots on Linux in Docker.
- `docs/verify.md` — how to check an installer before installing it
  ([по-русски](docs/verify.ru.md)).
- `docs/installer.md` — the installer and uninstaller on Windows, Linux and macOS, and which
  architectures are built where (`.github/workflows/build.yml`).

## License

evolite is released under the MIT License: see [`LICENSE`](LICENSE).

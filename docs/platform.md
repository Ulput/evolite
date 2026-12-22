# Dash Platform in evolite: the stack

The pins are in the root `Cargo.toml`: dashpay/platform tag `v5.1.0` (`3dce832`, Dash Platform
5.1) and the rust-dashcore it pins, tag `v0.46.1` (`3905d948`). Testnet runs Platform protocol 15,
mainnet 14; the core reads both. How the core uses them: `docs/platform-wallet.md`.

## How it is built

- `dash-sdk` (features `dpns-contract`, `dashpay-contract`, `app-connect-contract` and `wallet`,
  without default features —
  they bring mocks and test vectors) + `dapi-grpc` with the `client` feature (only dash-sdk's
  default features enable it).
- `platform-wallet` + `dpp` with the `ed25519-dalek` feature: platform-wallet uses
  `dpp::ed25519_dalek` but does not enable the feature — in their workspace a neighbouring crate
  enables it.
- **evolite's copy of two rust-dashcore crates.** `dash-spv` and `key-wallet-manager` come from
  `vendor/rust-dashcore` (`[patch."https://github.com/dashpay/rust-dashcore"]` in the root
  `Cargo.toml`): the tag's files with evolite's 7 patches on top. Each patch — why, tests,
  mutants, when to remove it — is in `vendor/rust-dashcore/EVOLITE.md`. Every other
  rust-dashcore crate comes from the tag. The patches stay evolite's: no PR goes upstream (the
  customer, 2026-11-27).
- X11 is Rust (`dash-pow`, dashpay/base-sdk), no C compiler needed; the root `Cargo.toml` builds
  it optimised in debug too (`[profile.dev.package.dash-pow]`).

## What the machine needs

- **The Rust release of `rust-toolchain.toml`**; rustup picks it up.
- **protoc 25 or newer** — `dapi-grpc` and `tenderdash-proto` generate code during the build and
  find protoc as prost does: the `PROTOC` environment variable, else `protoc` in `PATH`.
  `tenderdash-proto` refuses versions below 25; CI uses 32.0, as Platform's CI does.
- **Long paths.** The Platform repository has paths longer than 260 characters (rs-sdk's test
  vectors). On Windows cargo unpacks its git dependency only with
  `git config --global core.longpaths true` (cargo's libgit2 reads the key; the system
  `LongPathsEnabled` setting is not needed). The build directory must be short too (blake3
  silently fails in deeply nested folders).

## Trust: quorum keys

Platform proofs are verified with quorum BLS keys. evolite takes them from its own dash-spv
(`crates/evolite-chain/src/spv/provider.rs`, `SpvContextProvider`): verified masternode lists, no
HTTPS service to trust. The system contracts (DPNS, DashPay, Withdrawals, AppConnect) come from
`dpp` at the network's protocol version; other contracts the SDK fetches itself, with proofs, and
after the ones it registered the provider asks the network's contract cache kept on this computer
(`platform/contracts`, `contracts.db`, FEAT-0031 C5).

## Networks and protocol versions

Testnet runs Platform protocol 15, mainnet 14; this build knows both
(`evolite_chain::network::version_known`). A network on a protocol newer than the build knows is
said as «evolite is out of date» (`ReadFailure::NewerProtocol`), not as a failed read.

Mainnet is locked until the 5.1 check on mainnet (TECH-mainnet-lock):
`network_choice::MAINNET_LOCKED` in `crates/evolite-ui/src/network_choice.rs`. `can_open` keeps a
first entry into mainnet shut: the switch and Settings › Network say why (`MAINNET_LOCKED_WHY`);
`--network mainnet` has no effect — the run opens the last network chosen (mainnet only if the
data folder was already on it, else testnet) and prints the reason to the console. A data folder
already on mainnet keeps working.

### Masternode polls

The wallet uses the same proved Platform protocol and activation timer for polls and
other version-gated features. Polls stay hidden until protocol 15. The proof-enabled
SDK obtains the DecisionProposals contract and the wallet checks its id before
registration. A cached contract cannot enable polls on protocol 14.

A question is advisory. Publishing it requires the identity’s HIGH key, the wallet
password and explicit confirmation of a non-refundable 0.5 DASH fund plus the
network fee. The wallet saves the owner and transaction hash in local history,
together with an encrypted copy of the signed transaction and its original terms.
A separate durable update marks the attempt as possibly sent before the first
broadcast. A crash before that update leaves a preparation that can be replaced
by a new, explicitly authorized question.

After that update, even a crash just before the first network call leaves a hold.
Open Polls and choose **Send again** to review the saved terms and absolute deadline,
confirm the fund and enter the password. This retransmits the same bytes with the
original nonce and signature. It never signs a replacement. No automatic resend
occurs. The original deadline must still fit the network’s creation window.

Opening or refreshing the list checks the exact transaction. Proved execution
updates one history entry with the fund and fee. Proved rejection records only the
fee. Neither a timeout nor a node reporting an unknown hash releases the hold.
If the proof never arrives, new questions by that identity remain blocked, even
after the resend window closes. Older records with only a hash can be checked but
cannot be retransmitted. Other identities remain available.

Voting attempts and receipts stay in the encrypted voting journal. The wallet can
check a pending transaction after reopening or from the poll’s results, including
after Platform removes individual answers at closing. Closing disables new votes.
An absent answer alone leaves the result unknown.

## Moving the pins

The last move (PV15, November 2026) took the stack to Platform `v5.1.0` / rust-dashcore
`v0.46.1`: the decisions are in `docs/tasks/reviews/PV15-*.md`. Dark Gravity Wave is checked
upstream (#1304); evolite keeps a test of it, no patch. On each move:

- port or drop each patch of `vendor/rust-dashcore/EVOLITE.md` (its section says when it goes);
- run the upgrade checklist there (the spent rows of `core_utxos`, the copied
  `into_exhausted_error` text);
- `scripts/release-deps-guard.sh` must stay green on all six targets.

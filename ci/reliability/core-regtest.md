# Verified Dash Core regtest

The Ubuntu job runs on pull requests and every nightly, including a previously
green commit. It never uses a cached node verdict. Run the workflow only after
reviewing its bootstrap in a protected context. The two jobs calling it need
read-only repository access. Do not grant pull requests secrets or write access.

## Admission

The workflow **cannot establish its own authority**. Require independent approval
of the caller and reusable workflow outside the PR. Protect the `core-regtest`
environment and review the exact workflow, target, and reference revisions before
approving a run. Configure three non-secret variables there.

* `CORE_TRUST_REVISION` selects the exact reviewed 40-hex commit in this repository.
  It includes the verifier, both Python probes, reviewed workflow files, worker
  source, shared fixtures and the approved public trust bundle. An unreviewed PR
  SHA, mutable branch, tag or cache is not a suitable trust root.
* `CORE_GRANT_ORIGIN` is the independently authenticated HTTPS origin of the
  delivery authority. `CORE_GRANT_TLS_PIN` is its independently verified curl
  public-key pin. Do not use credentials in this URL. A missing grant, TLS error,
  expired decision, or unavailable authority blocks the run.

## Reference 24.0.7

The [release](https://github.com/dashpay/dash/releases/tag/v24.0.7) is pinned to
commit `2bd3a73303ad5c34259afbc540f37671098443dd`. The current approval runs
from 2026-12-22 00:00 UTC until **2027-01-21 00:00 UTC**, subject to immediate
revocation. The decision and certificate evidence hashes are in `ci/core-trust`.
Only public metadata is checked in. The release signature and the first manifest
signature bind Pasta's signing subkey ending in 2E3224B3 to the primary ending in
ABE87984. The second manifest signature is knst's. Both cover the identical
SHA384 cleartext envelope. Both must produce identical verified plaintext.
Use the GitHub release manifest, not the single-signature torrent variant.

* Linux x86_64 archive, 67,828,311 bytes,
  `7bf05f38125ed778b9423f8a624573e47b913f71b40680a1c8bb3a29dbd2c9a0`.
* Local cross-check only, Windows win64.zip, 64,271,829 bytes,
  `2f2cb181b7b7f4d9eb2c27c7d9c93183958434cf88ed4902bd363fde45ea617c`.
  It cannot replace the Linux artifact in CI.

For the initial review, all three builder certificates were matched to their
respective Keybase profiles. Both signed lists (all and noncodesigned) from
each builder matched both archive entries at
[the pinned Guix revision](https://github.com/dashpay/guix.sigs/tree/d2f79052372bebe4481545e619c0f49e099eea84/24.0.7).
The GitHub account key ending in BE236099 is different from thephez's Guix
key ending in 6F491072 and is not authorized to sign this attestation.
The full Pasta certificate includes unrelated expired subkeys. After checking
self-signatures, bindings, lifetimes and revocations, export only the selected
signing subkey and primary. Never ignore expiration or revocation status on
the actual verification keyring.

The fetcher checks the decision digest and approval window before obtaining
the pinned public inputs. It uses separate empty GnuPG homes, checks certificate
bytes before import and verifies the exact exported ring digests. An unfamiliar
certificate or different export blocks execution. Each run verifies the archive
signature, both manifest signers and independent all.SHA256SUMS signatures from
knst and thephez. Renew the pins and decision only after repeating independent
review of current public certificates and release provenance. A frozen keyring
alone cannot detect subsequent revocation.

The operator serves a fresh non-cacheable JSON record at
`/<run_id>-<run_attempt>-<profile>.json` per profile (`native`, `shared`).
Use exactly the fields `status`, `id`, `decision_sha256`, `trust_revision`,
`target_sha`, `run` (filename without extension), `mode` (`pr` or `nightly`),
`issued_at` and `expires_at` (Unix seconds inside the decision interval).
Only `ACTIVE` is accepted. Never reuse an attempt. On revocation withdraw the
records, cancel running jobs immediately and invalidate prior evidence. The
supervisor refreshes the record during execution, checks it before each RPC
and checks it again after cleanup. Polling alone cannot revoke an in-flight call.

## Execution

Run `bash ci/reliability/core-job.sh` from the exact read-only reference, with
its sibling detached `candidate` checkout and the environment shown in
`.github/workflows/core-regtest.yml`. Use a disposable Ubuntu 24.04 x86_64
runner with Git, curl, Docker, rustup, gpg, gpgv and Python 3.12. The script downloads
only pinned public inputs for the node and its admission. It checks size
and SHA-256, verifies both manifest signatures, the detached archive signature and
two independent Guix signatures, and checks their exact target entries before extracting only
dashd and dash-cli. The build container fetches ordinary build dependencies
separately. There is no host Cargo cache or writable candidate checkout.

The supervisor starts two independent private datadirs and loopback RPC servers
in succession. Neither node has peers. The published binary lacks the optional
RPC miner. Use getblocktemplate and submitblock on the private regtest chain.
The node checks proof of work and every transaction. Only high-hash allows a new
nonce. Check each resulting tip, height and complete transaction list.
Native registration, service, registrar,
revocation and a second voting provider exercise the actual SML. The ordinary
payment, collateral/DAO and vote probes pass only the private case input to the
exact ignored Rust worker in separate networkless containers. Core observations
and the expected projection stay outside. A timeout is never a negative control.
The controlled miner-signalled profile tests two-party shared registration,
reward and registrar updates, dissolution and refunds. It does not certify
native EHF. Neither profile simulates an active quorum.

Only fixed stages, hashes, durations, counts and exit codes are reported.
There is no raw RPC or worker log artifact. Keep the two JSON reports and final
process status together. An incomplete report, missing group, failed cleanup,
failure (1), or blocked prerequisite (2) excludes acceptance. A selection-only
match cannot prove full wallet admission. Native readiness for shares still
requires both actual EHF signals. Do not turn either gap into a pass.

Offline contract checks are separate. Run each file with `python3 -I -S -B`.

* `ci/reliability/dashcore/test_contract.py`
* `ci/reliability/test_core_job.py`
* `tests/reliability/differential/test_contract.py`
* `tests/reliability/special/test_contract.py`
* `ci/test_nightly_verdict.py` (requires Bash)

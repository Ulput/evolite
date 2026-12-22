# Verified Dash Core regtest

The Ubuntu job runs on pull requests and every nightly, including a previously
green commit. It never uses a cached node verdict. Run the workflow only after
reviewing its bootstrap in a protected context. The two jobs calling it need
read-only repository access. Keep secrets and write access out of pull requests.

## Admission

Create and protect the GitHub environment `core-regtest` **before** enabling the
job. Require independent review for each run and rerun. Prevent self-review
and disable protection bypass.
Do not approve a run if these rules are missing. The job cannot establish or
verify its own reviewer policy.

Set one non-secret environment variable, `CORE_TRUST_REVISION`, to the full
40-hex commit independently reviewed in this repository. Restrict changes to
the environment and this variable. The commit contains the supervisor, both
Python probes, caller and reusable workflows, worker source, shared fixtures
and public trust bundle. Review changes to any of these before updating the
variable. Never select an unreviewed PR revision, a mutable ref or a cache.

Use **No restriction** for deployment branches and tags on this environment,
with the required reviewer above. A `dev`-only rule blocks PR merge refs
(`refs/pull/<number>/merge`). Scheduled runs also use the default branch's
workflow even when testing `dev`. This policy lets other refs request approval,
so reject unexpected callers. Do not put credentials in this environment.

Before approving each attempt, inspect the exact workflow revision, including
the caller and `core-regtest.yml`, against `CORE_TRUST_REVISION`. Check the
target SHA separately. For a PR, review the merge workflow and the PR **head**
as the candidate. For scheduled or manually dispatched nightly runs, verify
the commit resolved by the `which` job. Reject unexpected changes before any
runner starts. An altered workflow could omit its own checks.

After approval, before any checkout, the job checks the caller's repository
and exact workflow path in `github.workflow_ref`. It accepts only this
repository's `.github/workflows/ci.yml` for PRs and `.github/workflows/nightly.yml`
for scheduled or manually dispatched nightly runs. A missing or mismatched
caller blocks the job (exit 2). Confirm the caller context on the first
approved Actions runs for both workflows.

The job then checks out three revisions independently, verifies
their HEADs and clean status, and compares both workflow files byte for byte
with the reviewed copies. It also checks the candidate Rust probe against
the reference. Only the reference launches the supervisor. The fetcher and
supervisor check their inputs against the job's trust and target SHAs, mode
and run ID with attempt number. Each supervisor report also binds the profile.

To withdraw approval, reject pending deployments, cancel affected runs in
GitHub Actions immediately, and invalidate their results. Disable new approvals
until the reference has been reviewed again. Changing the environment variable
alone does not stop running jobs. There is no external polling or immediate
interruption of an in-flight call. The supervisor separately enforces the
release decision's time window before each RPC and after cleanup.

## Reference 24.0.7

The [release](https://github.com/dashpay/dash/releases/tag/v24.0.7) is pinned to
commit `2bd3a73303ad5c34259afbc540f37671098443dd`. The current approval runs
from 2026-12-22 00:00 UTC up to but excluding **2027-01-21 00:00 UTC**.
The decision and certificate evidence hashes are in `ci/core-trust`.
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

## Execution

The approved job runs `bash ci/reliability/core-job.sh` from the read-only
reference with a sibling detached `candidate` checkout. It uses a disposable
Ubuntu 24.04 x86_64 runner with Git, curl, Docker, rustup, gpg, gpgv and
Python 3.12. The script downloads only pinned public inputs for the node
and its admission. It checks size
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
* `ci/reliability/test_core_job.py` (requires Bash for the first workflow step)
* `tests/reliability/differential/test_contract.py`
* `tests/reliability/special/test_contract.py`
* `ci/test_nightly_verdict.py` (requires Bash)

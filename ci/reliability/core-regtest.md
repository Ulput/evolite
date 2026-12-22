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

For initial approval, the customer appoints an owner, an independent reviewer and
a delivery/revocation operator. Confirm each signer's authority, full primary
and signing fingerprints, subkey binding, usage, validity and revocation history
at signing and at review over a previously authenticated independent channel.
Verify the release and the two other builders independently. Only then change
the three signer/keyring pins in `dashcore/release.py` and the decision digest in
`dashcore/admission.py` by separate review. Never copy issuer metadata directly
into trust pins. No secret keys or user wallets belong in either checkout.

The reviewed reference contains `ci/core-trust/decision.json` in the exact
`admission.check_decision` schema, `release.gpg` and `guix-1/`, `guix-2/`, each
with its own minimal public `builder.gpg`, `all.SHA256SUMS` and
`all.SHA256SUMS.asc`. Record the evidence digest for each identity, two
independent approvals, the approved validity interval and Guix revision. Hash
the exact UTF-8 bytes of the final decision. The decision does not reference its
own future Git commit. The live grant binds that commit separately.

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
runner with Git, curl, Docker, rustup, gpgv and Python 3.12. The script downloads
only the pinned release archive and signed manifest for the node. It checks size
and SHA-256, verifies the first complete signed message and two independent
Guix signatures, and checks their exact target entries before extracting only
dashd and dash-cli. The build container fetches ordinary build dependencies
separately. There is no host Cargo cache or writable candidate checkout.

The supervisor starts two independent private datadirs and loopback RPC servers
in succession. Neither node has peers. Native registration, service, registrar,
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

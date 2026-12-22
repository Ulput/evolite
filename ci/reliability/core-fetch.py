"""Fetch pinned public certificates, attestations and release files after admission."""

import hashlib
from pathlib import Path
import subprocess
import sys
from types import SimpleNamespace

sys.path.append(str(Path(__file__).resolve().parent / "dashcore"))
import admission
import release


def fetch(assets, name, size, digest, url=None):
    target = assets / name
    release.require(not target.exists())
    limit = size or 1024 * 1024
    subprocess.run(["/usr/bin/curl", "-q", "--fail", "--silent", "--location",
                    "--proto", "=https", "--proto-redir", "=https", "--max-redirs", "4",
                    "--max-time", "180", "--max-filesize", str(limit), "--output",
                    target, url or release.SOURCE + name], check=True, timeout=190)
    release.require(0 < target.stat().st_size <= limit and (not size or target.stat().st_size == size))
    with target.open("rb") as stream:
        release.require(hashlib.file_digest(stream, "sha256").hexdigest() == digest)


def prepare_bundle(reference, destination, decision):
    # The reviewed records pin both the downloaded certificate bytes and
    # the exact minimal public keyring. Never consult a user's GnuPG home.
    release.require(destination.resolve() != reference.resolve())
    destination.mkdir(mode=0o700)
    release.snapshot(reference / "decision.json", destination / "decision.json",
                     admission.DECISION_SHA256, 65536)
    base = "https://raw.githubusercontent.com/dashpay/guix.sigs/" + release.GUIX_REVISION
    for index, person in enumerate([decision["release"], *decision["builders"]]):
        who = person["identity"]
        folder = destination / ("guix-" + str(index) if index else "release")
        folder.mkdir(mode=0o700)
        key = admission.read_record(reference / (who + ".json"), person["authority_record"])
        release.require(key["identity"] == who and key["primary"] == person["primary"]
                        and key["signer"] == person["signer"])
        fetch(folder, "public.pgp", None, key["source_sha256"],
              f"{base}/builder-keys/{who}.pgp")
        ring = folder / "builder.gpg" if index else destination / "release.gpg"
        for command in (["--import", folder / "public.pgp"],
                        ["--output", ring, "--export-filter", "drop-subkey=fpr != " + person["signer"],
                         "--export", person["primary"]]):
            subprocess.run(["/usr/bin/gpg", "--batch", "--no-options", "--no-autostart",
                            "--homedir", folder, *command], env={"LC_ALL": "C", "HOME": str(folder)},
                           stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL,
                           stderr=subprocess.DEVNULL, timeout=15, check=True)
        release.require(hashlib.sha256(ring.read_bytes()).hexdigest() == person["keyring_sha256"])
        if index:
            for name, field in (("all.SHA256SUMS", "sums_sha256"),
                                ("all.SHA256SUMS.asc", "signature_sha256")):
                fetch(folder, name, None, person[field], f"{base}/{release.VERSION}/{who}/{name}")


def main(argv):
    grant, assets, bundle, trust, target, run, mode = argv
    release.check_pins()
    release.require(admission.digest(admission.DECISION_SHA256))
    decision = admission.read_record(Path(bundle) / "decision.json", admission.DECISION_SHA256)
    admission.check_decision(decision, {})
    args = SimpleNamespace(authorization=Path(grant), trust_revision=trust, sha=target,
                           run=run, mode=mode)
    admission.current(args, decision, {})
    prepare_bundle(Path(bundle), Path(assets).parent / "bundle", decision)
    admission.current(args, decision, {})
    fetch(Path(assets), release.MANIFEST, release.MANIFEST_SIZE, release.MANIFEST_SHA256)
    fetch(Path(assets), release.ARCHIVE + ".asc", release.SIGNATURE_SIZE,
          release.ARCHIVE_SIGNATURE_SHA256)
    admission.current(args, decision, {})
    fetch(Path(assets), release.ARCHIVE, release.ARCHIVE_SIZE, release.ARCHIVE_SHA256)
    admission.current(args, decision, {})


if __name__ == "__main__":
    try:
        main(sys.argv[1:])
    except Exception:
        print("BLOCKED release admission or download EXIT=2")
        sys.exit(2)

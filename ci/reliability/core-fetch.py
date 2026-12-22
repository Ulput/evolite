"""Fetch only the two pinned public release files after independent admission."""

import hashlib
from pathlib import Path
import subprocess
import sys
from types import SimpleNamespace

sys.path.append(str(Path(__file__).resolve().parent / "dashcore"))
import admission
import release


def fetch(assets, name, size, digest):
    target = assets / name
    release.require(not target.exists())
    subprocess.run(["/usr/bin/curl", "-q", "--fail", "--silent", "--location",
                    "--proto", "=https", "--proto-redir", "=https", "--max-redirs", "4",
                    "--max-time", "180", "--max-filesize", str(size), "--output",
                    target, release.SOURCE + name], check=True, timeout=190)
    release.require(target.stat().st_size == size)
    with target.open("rb") as stream:
        release.require(hashlib.file_digest(stream, "sha256").hexdigest() == digest)


def main(argv):
    grant, assets, bundle, trust, target, run, mode = argv
    release.check_pins()
    release.require(admission.digest(admission.DECISION_SHA256))
    decision = admission.read_record(Path(bundle) / "decision.json", admission.DECISION_SHA256)
    admission.check_decision(decision, {})
    args = SimpleNamespace(authorization=Path(grant), trust_revision=trust, sha=target,
                           run=run, mode=mode)
    admission.current(args, decision, {})
    fetch(Path(assets), release.MANIFEST, 3007, release.MANIFEST_SHA256)
    admission.current(args, decision, {})
    fetch(Path(assets), release.ARCHIVE, release.ARCHIVE_SIZE, release.ARCHIVE_SHA256)
    admission.current(args, decision, {})


if __name__ == "__main__":
    try:
        main(sys.argv[1:])
    except Exception:
        print("BLOCKED release admission or download EXIT=2")
        sys.exit(2)

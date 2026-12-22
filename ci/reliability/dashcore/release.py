"""Verify an offline release snapshot before opening its tar stream."""

import hashlib
import re
import shutil
import subprocess
import tarfile
from pathlib import Path


VERSION = "24.0.0"
SOURCE = f"https://github.com/dashpay/dash/releases/download/v{VERSION}/"
ARCHIVE = f"dashcore-{VERSION}-x86_64-linux-gnu.tar.gz"
ARCHIVE_SIZE = 67_629_483
ARCHIVE_SHA256 = "1ffce395e035fb2ee617c92e6eeaab139ca3d10db6f83d4e816136b726512c5e"
MANIFEST = "SHA256SUMS.asc"
MANIFEST_SHA256 = "a75be6c411c4c0bf48bd24c738de1c3fcdbaf74300d1cb4e83af03c60778798b"

# Install the independently authenticated primary fingerprint by reviewed change.
# Neither the release assets nor command-line arguments can supply this pin.
PRIMARY_FINGERPRINT = None
SIGNING_FINGERPRINT = None
KEYRING_SHA256 = None


class Blocked(Exception):
    """A required prerequisite is missing or cannot be authenticated."""


def require(condition):
    if not condition:
        raise Blocked


def snapshot(source, destination, expected, limit):
    require(source.is_file() and not source.is_symlink())
    digest = hashlib.sha256()
    with source.open("rb") as src, destination.open("xb") as dst:
        while chunk := src.read(1024 * 1024):
            limit -= len(chunk)
            require(limit >= 0)
            digest.update(chunk)
            dst.write(chunk)
    require(digest.hexdigest() == expected)


def check_signer(status, primary, signer, signature_class=b"01"):
    # VALIDSIG reports the signing subkey first and its primary key last.
    signatures = []
    for line in status.splitlines():
        fields = line.split()
        require(len(fields) >= 2 and fields[0] == b"[GNUPG:]")
        kind = fields[1]
        require(kind not in {
            b"BADSIG", b"ERRSIG", b"EXPSIG", b"EXPKEYSIG", b"REVKEYSIG",
            b"KEYEXPIRED", b"SIGEXPIRED", b"KEYREVOKED", b"NO_PUBKEY",
            b"NODATA", b"FAILURE", b"ERROR", b"BADARMOR",
        })
        if kind == b"VALIDSIG":
            require(len(fields) == 12 and fields[10] == signature_class)
            require(fields[9] in ((b"8",) if signature_class == b"01" else (b"8", b"9", b"10")))
            signatures.append((fields[2], fields[11]))
    require(signatures == [(signer.encode("ascii"), primary.encode("ascii"))])


def first_message(data):
    # This pinned release appends two other armored signatures. Verify the
    # complete first clearsigned object, without rewriting any signed bytes.
    begin = b"-----BEGIN PGP SIGNATURE-----\n"
    end = b"-----END PGP SIGNATURE-----\n"
    require(data.startswith(b"-----BEGIN PGP SIGNED MESSAGE-----\nHash: SHA256\n\n"))
    require(data.count(begin) == data.count(end) == 3 and data.endswith(end))
    message, _, tail = data.partition(end)
    require(message.count(begin) == 1 and tail.startswith(begin))
    return message + end


def verify_signature(work, keyring, arguments, primary, signer, signature_class):
    result = subprocess.run(
        ["/usr/bin/gpgv", "--homedir", work, "--keyring", keyring.resolve(),
         "--status-fd", "1", *arguments],
        cwd=work, env={"HOME": str(work), "LC_ALL": "C"},
        stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL,
        timeout=30, check=False,
    )
    require(result.returncode == 0)
    check_signer(result.stdout, primary, signer, signature_class)


def verify_manifest(work, keyring):
    signed = work / "release.asc"
    signed.write_bytes(first_message((work / MANIFEST).read_bytes()))
    plaintext = work / "verified-sums"
    verify_signature(work, keyring, ["--output", plaintext, signed],
                     PRIMARY_FINGERPRINT, SIGNING_FINGERPRINT, b"01")
    return plaintext.read_bytes()


def check_entry(plaintext):
    entries = []
    for line in plaintext.splitlines():
        if not line.strip():
            continue
        match = re.fullmatch(rb"([0-9a-f]{64}) [ *]([^\s/\\]+)", line)
        require(match is not None)
        if match[2] == ARCHIVE.encode("ascii"):
            entries.append(match[1])
    require(entries == [ARCHIVE_SHA256.encode("ascii")])


def extract_binaries(archive, work):
    wanted = {f"dashcore-{VERSION}/bin/{name}": name for name in ("dashd", "dash-cli")}
    with tarfile.open(archive, "r|gz") as stream:
        for member in stream:
            if member.name not in wanted:
                continue
            require(member.isfile() and 0 < member.size <= 256 * 1024 * 1024)
            # Never interpret archive paths, links, ownership, or mode bits.
            target = work / wanted[member.name]
            require(not target.exists())
            with stream.extractfile(member) as src, target.open("xb") as dst:
                shutil.copyfileobj(src, dst)
    for name in wanted.values():
        require((work / name).is_file())
        (work / name).chmod(0o700)


def check_pins():
    for pin in (PRIMARY_FINGERPRINT, SIGNING_FINGERPRINT):
        require(pin and re.fullmatch("[0-9A-F]{40}", pin))
    require(KEYRING_SHA256 and re.fullmatch("[0-9a-f]{64}", KEYRING_SHA256))


def verify_release(assets: Path, keyring: Path, work: Path, report):
    report["stage"] = "trust_root"
    check_pins()
    report["stage"] = "keyring_digest"
    trusted = work / "release.gpg"
    snapshot(keyring, trusted, KEYRING_SHA256, 1024 * 1024)
    report["stage"] = "manifest_digest"
    snapshot(assets / MANIFEST, work / MANIFEST, MANIFEST_SHA256, 1024 * 1024)
    report["stage"] = "manifest_signer"
    plaintext = verify_manifest(work, trusted)
    report["stage"] = "manifest_entry"
    check_entry(plaintext)
    report["evidence"]["independently_trusted_release_signature"] = True
    report["stage"] = "archive_digest"
    archive = work / ARCHIVE
    snapshot(assets / ARCHIVE, archive, ARCHIVE_SHA256, 512 * 1024 * 1024)
    report["evidence"]["pinned_sha256_before_unpack"] = True
    return archive

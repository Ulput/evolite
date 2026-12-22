"""Verify an offline release snapshot before opening its tar stream."""

import hashlib
import re
import shutil
import subprocess
import tarfile
from pathlib import Path


VERSION = "24.0.7"
SOURCE = f"https://github.com/dashpay/dash/releases/download/v{VERSION}/"
ARCHIVE = f"dashcore-{VERSION}-x86_64-linux-gnu.tar.gz"
ARCHIVE_SIZE = 67_828_311
ARCHIVE_SHA256 = "7bf05f38125ed778b9423f8a624573e47b913f71b40680a1c8bb3a29dbd2c9a0"
MANIFEST = "SHA256SUMS.asc"
MANIFEST_SHA256 = "211d636a4aa71d9325262c2875a7f8eb8922cb5de307fcea4fcc37a3a38934d6"

ARCHIVE_SIGNATURE_SHA256 = "89017a7d0aa00f2538a43459bcafb62282a6c94f6541a4383f57c8980a155e7e"
MANIFEST_SIZE = 2217
SIGNATURE_SIZE = 309
TAG_COMMIT = "2bd3a73303ad5c34259afbc540f37671098443dd"
GUIX_REVISION = "d2f79052372bebe4481545e619c0f49e099eea84"
PRIMARY_FINGERPRINT = "29590362EC878A81FD3C202B52527BEDABE87984"
SIGNING_FINGERPRINT = "8D2EF4D3ED560BA7A3E1C8DE16A695332E3224B3"
COSIGNER = "15191D05B5CF956FE37C95962176C4A5D01EA524"
KEYRING_SHA256 = "bb64b6930b2484dd3951fb5d4505a915983e557456ae030c5b910946cce12985"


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
            require(fields[9] in ((b"9",) if signature_class == b"01" else (b"8", b"9", b"10")))
            signatures.append((fields[2], fields[11]))
    require(signatures == [(signer.encode("ascii"), primary.encode("ascii"))])


def signed_messages(data):
    # Both signatures cover the same canonical text. The second armor block
    # follows the first directly and has no terminal newline in this release.
    begin = b"-----BEGIN PGP SIGNATURE-----\n"
    end = b"-----END PGP SIGNATURE-----"
    require(data.startswith(b"-----BEGIN PGP SIGNED MESSAGE-----\nHash: SHA384\n\n"))
    require(data.count(begin) == data.count(end) == 2)
    body, first, second = data.split(begin)
    require(first.endswith(end + b"\n") and second.endswith(end))
    return body + begin + first, body + begin + second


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


def verify_manifest(work, keyring, cosigner):
    signed = work / "release.asc"
    first, second = signed_messages((work / MANIFEST).read_bytes())
    signed.write_bytes(first)
    plaintext = work / "verified-sums"
    verify_signature(work, keyring, ["--output", plaintext, signed],
                     PRIMARY_FINGERPRINT, SIGNING_FINGERPRINT, b"01")
    other = work / "cosigner.asc"
    other.write_bytes(second)
    confirmed = work / "cosigned-sums"
    verify_signature(work, cosigner, ["--output", confirmed, other], COSIGNER, COSIGNER, b"01")
    require(confirmed.read_bytes() == plaintext.read_bytes())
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


def verify_release(assets: Path, keyring: Path, work: Path, report, cosigner):
    report["stage"] = "trust_root"
    check_pins()
    report["stage"] = "keyring_digest"
    trusted = work / "release.gpg"
    snapshot(keyring, trusted, KEYRING_SHA256, 1024 * 1024)
    report["stage"] = "manifest_digest"
    snapshot(assets / MANIFEST, work / MANIFEST, MANIFEST_SHA256, 1024 * 1024)
    require((work / MANIFEST).stat().st_size == MANIFEST_SIZE)
    report["stage"] = "manifest_signer"
    plaintext = verify_manifest(work, trusted, cosigner)
    report["stage"] = "manifest_entry"
    check_entry(plaintext)
    report["evidence"]["independently_trusted_release_signature"] = True
    report["stage"] = "archive_digest"
    archive = work / ARCHIVE
    snapshot(assets / ARCHIVE, archive, ARCHIVE_SHA256, 512 * 1024 * 1024)
    require(archive.stat().st_size == ARCHIVE_SIZE)
    report["stage"] = "archive_signature"
    signature = work / (ARCHIVE + ".asc")
    snapshot(assets / signature.name, signature, ARCHIVE_SIGNATURE_SHA256, SIGNATURE_SIZE)
    require(signature.stat().st_size == SIGNATURE_SIZE)
    verify_signature(work, trusted, [signature, archive], PRIMARY_FINGERPRINT,
                     SIGNING_FINGERPRINT, b"00")
    report["evidence"]["archive_signature"] = True
    report["evidence"]["manifest_signatures"] = 2
    report["evidence"]["pinned_sha256_before_unpack"] = True
    return archive

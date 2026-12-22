"""Offline policy checks for a reviewed bundle and a separately delivered live grant."""

import hashlib
import json
import re
import time

import release
from release import Blocked, require


# The trust revision pins the decision; the decision cannot pin its own commit.
DECISION_SHA256 = "a2b3cda04cc3a1053d966ee5cafb45376bccb3f1d10e148ae1e32bbbc92000ca"


def identifier(value):
    return isinstance(value, str) and re.fullmatch("[a-z0-9][a-z0-9_.-]{0,95}", value)


def digest(value):
    return isinstance(value, str) and re.fullmatch("[0-9a-f]{64}", value)


def unique_fields(pairs):
    result = dict(pairs)
    require(len(pairs) == len(result))
    return result


def read_record(path, expected=None):
    require(path.is_file() and not path.is_symlink())
    with path.open("rb") as stream:
        raw = stream.read(65537)
    require(len(raw) <= 65536)
    if expected is not None:
        require(hashlib.sha256(raw).hexdigest() == expected)
    try:
        record = json.loads(raw.decode("utf-8"), object_pairs_hook=unique_fields)
    except (ValueError, RecursionError):
        raise Blocked from None
    require(isinstance(record, dict))
    return record


def check_decision(decision, report):
    report["stage"] = "decision"
    require(set(decision) == {
        "policy", "id", "owner", "reviewer", "delivery", "approval", "review", "valid_from",
        "review_by", "archive", "sha256", "manifest_sha256", "release",
        "guix_revision", "builders",
    })
    require(decision["policy"] == "dash-release-v1" and identifier(decision["id"]))
    require(decision["approval"] == decision["review"] == "APPROVED")
    require(all(identifier(decision[role]) for role in ("owner", "reviewer", "delivery")))
    require(decision["owner"] != decision["reviewer"])
    require(decision["archive"] == release.ARCHIVE and decision["sha256"] == release.ARCHIVE_SHA256)
    require(decision["manifest_sha256"] == release.MANIFEST_SHA256)
    require(type(decision["valid_from"]) is int and type(decision["review_by"]) is int)
    require(0 < decision["valid_from"] < decision["review_by"])
    report["stage"] = "guix_policy"
    require(isinstance(decision["guix_revision"], str)
            and re.fullmatch("[0-9a-f]{40}", decision["guix_revision"]))
    require(decision["guix_revision"] == release.GUIX_REVISION)
    builders = decision["builders"]
    require(isinstance(builders, list) and len(builders) == 2)
    identities, fingerprints, keyrings = set(), set(), set()
    for index, person in enumerate([decision["release"], *builders]):
        fields = {"identity", "authority_record", "primary", "signer", "keyring_sha256"}
        if index:
            fields.update(("sums_sha256", "signature_sha256"))
        require(isinstance(person, dict) and set(person) == fields)
        require(identifier(person["identity"]) and digest(person["authority_record"]))
        require(person["identity"] not in identities)
        identities.add(person["identity"])
        for field in ("primary", "signer"):
            value = person[field]
            require(isinstance(value, str) and re.fullmatch("[0-9A-F]{40}", value))
            require(value not in fingerprints)
        fingerprints.update((person["primary"], person["signer"]))
        require(digest(person["keyring_sha256"]) and person["keyring_sha256"] not in keyrings)
        keyrings.add(person["keyring_sha256"])
        if index:
            require(digest(person["sums_sha256"]) and digest(person["signature_sha256"]))
        else:
            require(person["primary"] == release.PRIMARY_FINGERPRINT)
            require(person["signer"] == release.SIGNING_FINGERPRINT)
            require(person["keyring_sha256"] == release.KEYRING_SHA256)


def current(args, decision, report):
    # This file must be supplied by the live approval authority, outside both
    # checkouts. Withdrawal, replacement or expiration invalidates the run.
    report["stage"] = "authorization"
    grant = read_record(args.authorization)
    require(set(grant) == {"status", "id", "decision_sha256", "trust_revision",
                           "target_sha", "run", "mode", "issued_at", "expires_at"})
    require(grant["status"] == "ACTIVE" and grant["id"] == decision["id"])
    require(grant["decision_sha256"] == DECISION_SHA256)
    require(grant["trust_revision"] == args.trust_revision and grant["target_sha"] == args.sha)
    require(grant["run"] == args.run and grant["mode"] == args.mode)
    report["stage"] = "validity"
    require(type(grant["issued_at"]) is int and type(grant["expires_at"]) is int)
    require(decision["valid_from"] <= grant["issued_at"] <= time.time()
            < grant["expires_at"] <= decision["review_by"])


def verify_builder(directory, person, work):
    work.mkdir(mode=0o700)
    for filename, field in (("builder.gpg", "keyring_sha256"),
                            ("all.SHA256SUMS", "sums_sha256"),
                            ("all.SHA256SUMS.asc", "signature_sha256")):
        release.snapshot(directory / filename, work / filename, person[field], 1024 * 1024)
    sums = work / "all.SHA256SUMS"
    release.verify_signature(work, work / "builder.gpg", [work / "all.SHA256SUMS.asc", sums],
                             person["primary"], person["signer"], b"00")
    release.check_entry(sums.read_bytes())


def prepare(args, work, report):
    report["stage"] = "trust_root"
    release.check_pins()
    require(digest(DECISION_SHA256))
    report["stage"] = "decision"
    decision = read_record(args.bundle / "decision.json", DECISION_SHA256)
    check_decision(decision, report)
    current(args, decision, report)
    report["decision_id"] = decision["id"]
    cosigner = work / "cosigner.gpg"
    co = decision["builders"][0]
    require(co["primary"] == co["signer"] == release.COSIGNER)
    release.snapshot(args.bundle / "guix-1" / "builder.gpg", cosigner, co["keyring_sha256"], 1024 * 1024)
    archive = release.verify_release(args.assets, args.bundle / "release.gpg", work, report, cosigner)
    for number, person in enumerate(decision["builders"], 1):
        name = f"guix-{number}"
        report["stage"] = name
        verify_builder(args.bundle / name, person, work / name)
        report["checks"]["guix_verified"] = number
    current(args, decision, report)
    report["stage"] = "extract"
    release.extract_binaries(archive, work)
    return decision

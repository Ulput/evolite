"""Synthetic contract controls. These cannot produce live-node evidence."""

import hashlib
import io
import json
import os
from pathlib import Path
import sys
import tarfile
import tempfile
from types import SimpleNamespace
import unittest
from unittest.mock import Mock, patch

sys.path.insert(0, str(Path(__file__).resolve().parent))
import admission
import regtest
import release
import run


PRIMARY = "A" * 40
SIGNER = "B" * 40
TIP = "f" * 64


def digest(data):
    return hashlib.sha256(data).hexdigest()


def signature_status(primary=PRIMARY, signer=SIGNER):
    return (f"[GNUPG:] VALIDSIG {signer} 2026-01-01 1 0 4 0 22 9 01 {primary}\n").encode()


class ReleaseContract(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.assets = Path(temp.name)
        self.work = self.assets / "work"
        self.work.mkdir()
        self.keyring = self.assets / "release.gpg"
        self.keyring.write_bytes(b"synthetic")
        self.archive = self.assets / release.ARCHIVE
        with tarfile.open(self.archive, "w:gz") as stream:
            for name in ("dashd", "dash-cli"):
                entry = tarfile.TarInfo(f"dashcore-{release.VERSION}/bin/{name}")
                entry.size = 1
                stream.addfile(entry, io.BytesIO(b"x"))
        checksum = digest(self.archive.read_bytes())
        self.line = f"{checksum}  {release.ARCHIVE}\n".encode()
        self.block = b"-----BEGIN PGP SIGNATURE-----\n\nsynthetic\n-----END PGP SIGNATURE-----\n"
        header = b"-----BEGIN PGP SIGNED MESSAGE-----\nHash: SHA384\n\n"
        self.manifest = self.assets / release.MANIFEST
        self.manifest.write_bytes(header + self.line + self.block + self.block.rstrip(b"\n"))
        (self.assets / (release.ARCHIVE + ".asc")).write_bytes(b"detached")
        self.report = {"evidence": {}, "checks": {}}
        self.enter_patch(patch.multiple(
            release, PRIMARY_FINGERPRINT=PRIMARY, SIGNING_FINGERPRINT=SIGNER,
            KEYRING_SHA256=digest(b"synthetic"), ARCHIVE_SHA256=checksum,
            MANIFEST_SIZE=self.manifest.stat().st_size, ARCHIVE_SIZE=self.archive.stat().st_size,
            COSIGNER="C" * 40, ARCHIVE_SIGNATURE_SHA256=digest(b"detached"), SIGNATURE_SIZE=8,
            MANIFEST_SHA256=digest(self.manifest.read_bytes()),
        ))
        self.args = SimpleNamespace(bundle=self.assets, assets=self.assets, run="attempt-3", mode="pr",
                                    authorization=self.assets / "grant.json",
                                    trust_revision="a" * 40, sha="b" * 40)
        self.decision = {
            "id": "sample", "policy": "dash-release-v1", "approval": "APPROVED",
            "owner": "owner", "reviewer": "reviewer", "delivery": "delivery", "review": "APPROVED",
            "valid_from": 100, "review_by": 500, "archive": release.ARCHIVE,
            "sha256": checksum, "manifest_sha256": release.MANIFEST_SHA256,
            "release": {"identity": "release", "primary": PRIMARY, "signer": SIGNER,
                        "keyring_sha256": digest(b"synthetic"), "authority_record": "a" * 64},
            "guix_revision": release.GUIX_REVISION, "builders": [],
        }
        for index, (primary, signer) in enumerate((("C", "C"), ("E", "F")), 1):
            folder = self.assets / f"guix-{index}"
            folder.mkdir()
            ring = f"synthetic-{index}".encode()
            signature = f"sample-{index}".encode()
            (folder / "builder.gpg").write_bytes(ring)
            (folder / "all.SHA256SUMS").write_bytes(self.line)
            (folder / "all.SHA256SUMS.asc").write_bytes(signature)
            self.decision["builders"].append({
                "identity": folder.name, "primary": primary * 40, "signer": signer * 40,
                "authority_record": str(index) * 64, "keyring_sha256": digest(ring),
                "sums_sha256": digest(self.line), "signature_sha256": digest(signature),
            })
        self.grant = {
            "status": "ACTIVE", "id": "sample", "trust_revision": self.args.trust_revision, "mode": "pr",
            "target_sha": self.args.sha, "run": self.args.run, "issued_at": 150, "expires_at": 400,
        }
        self.pin_decision()
        self.clock = self.enter_patch(patch.object(admission.time, "time", return_value=200))
        self.gpgv = self.enter_patch(patch.object(release.subprocess, "run"))
        self.verdict = Mock(returncode=0, stdout=signature_status())

        def verify(command, **kwargs):
            if command[-1].name == release.ARCHIVE:
                return Mock(returncode=0, stdout=signature_status().replace(b" 01 ", b" 00 "))
            if "--output" not in command:
                index = int(command[-1].parent.name[-1])
                primary, signer = (("C", "C"), ("E", "F"))[index - 1]
                status = signature_status(primary * 40, signer * 40).replace(b" 01 ", b" 00 ")
                return Mock(returncode=0, stdout=status)
            output = command[command.index("--output") + 1]
            output.write_bytes(self.line)
            if command[-1].name == "cosigner.asc":
                return Mock(returncode=0, stdout=signature_status("C" * 40, "C" * 40))
            return self.verdict

        self.gpgv.side_effect = verify

    def pin_decision(self):
        raw = json.dumps(self.decision).encode()
        (self.assets / "decision.json").write_bytes(raw)
        self.enter_patch(patch.object(admission, "DECISION_SHA256", digest(raw)))
        self.grant["decision_sha256"] = digest(raw)
        self.args.authorization.write_bytes(json.dumps(self.grant).encode())

    def enter_patch(self, mock):
        value = mock.start()
        self.addCleanup(mock.stop)
        return value

    def prepare(self):
        admission.prepare(self.args, self.work, self.report)

    def blocked_before_tar(self, stage):
        with patch.object(tarfile, "open") as opened:
            with self.assertRaises(release.Blocked):
                self.prepare()
            opened.assert_not_called()
        self.assertEqual(self.report["stage"], stage)
        self.assertFalse((self.work / "dashd").exists())

    def test_authenticated_snapshot(self):
        self.prepare()
        self.assertEqual(self.gpgv.call_count, 5)
        self.assertEqual(self.report["checks"]["guix_verified"], 2)
        self.assertEqual((self.work / "release.asc").read_bytes(),
                         self.manifest.read_bytes()[:-len(self.block) + 1])
        self.assertTrue(self.report["evidence"]["pinned_sha256_before_unpack"])
        self.assertEqual((self.work / "dashd").read_bytes(), b"x")
        self.assertEqual((self.work / "dash-cli").read_bytes(), b"x")

    def test_missing_trust(self):
        with patch.object(release, "PRIMARY_FINGERPRINT", None):
            self.blocked_before_tar("trust_root")
        self.gpgv.assert_not_called()

    def test_expired_decision_at_review_boundary(self):
        self.grant["expires_at"] = self.decision["review_by"]
        self.pin_decision()
        self.clock.return_value = self.decision["review_by"]
        self.blocked_before_tar("validity")
        self.gpgv.assert_not_called()

    def test_expired_attempt_grant(self):
        self.clock.return_value = self.grant["expires_at"]
        self.blocked_before_tar("validity")

    def test_revoked_revision_after_verification(self):
        verify = self.gpgv.side_effect

        def revoke(*args, **kwargs):
            verdict = verify(*args, **kwargs)
            if self.gpgv.call_count == 5:
                self.grant["status"] = "REVOKED"
                self.args.authorization.write_bytes(json.dumps(self.grant).encode())
            return verdict

        self.gpgv.side_effect = revoke
        self.blocked_before_tar("authorization")
        self.assertEqual(self.report["checks"]["guix_verified"], 2)

    def test_replayed_attempt_grant(self):
        self.args.run = "other-attempt"
        self.blocked_before_tar("authorization")

    def test_wrong_mode_grant(self):
        self.args.mode = "nightly"
        self.blocked_before_tar("authorization")

    def test_missing_live_grant(self):
        self.args.authorization.unlink()
        self.blocked_before_tar("authorization")

    def test_unapproved_independent_review(self):
        self.decision["review"] = "PENDING"
        self.pin_decision()
        self.blocked_before_tar("decision")

    def test_grant_for_other_trust_revision(self):
        self.args.trust_revision = self.args.sha
        self.blocked_before_tar("authorization")

    def test_unpinned_decision(self):
        (self.assets / "decision.json").write_bytes(b"{}")
        self.blocked_before_tar("decision")

    def test_no_independent_reviewer(self):
        self.decision["reviewer"] = self.decision["owner"]
        self.pin_decision()
        self.blocked_before_tar("decision")

    def test_missing_second_guix_attestation(self):
        self.decision["builders"].pop()
        self.pin_decision()
        self.blocked_before_tar("guix_policy")

    def test_release_signer_cannot_count_as_builder(self):
        self.decision["builders"][0]["primary"] = PRIMARY
        self.pin_decision()
        self.blocked_before_tar("guix_policy")

    def test_repeated_builder_cannot_count_twice(self):
        self.decision["builders"][1]["identity"] = self.decision["builders"][0]["identity"]
        self.pin_decision()
        self.blocked_before_tar("guix_policy")

    def test_missing_guix_signature_file(self):
        (self.assets / "guix-2" / "all.SHA256SUMS.asc").unlink()
        self.blocked_before_tar("guix-2")
        self.assertEqual(self.report["checks"]["guix_verified"], 1)

    def test_second_guix_signature_invalid(self):
        verify = self.gpgv.side_effect

        def reject(*args, **kwargs):
            verdict = verify(*args, **kwargs)
            if self.gpgv.call_count == 5:
                verdict.returncode = 1
            return verdict

        self.gpgv.side_effect = reject
        self.blocked_before_tar("guix-2")

    def test_verified_guix_list_disagrees_on_target(self):
        wrong = b"0" * 64 + self.line[64:]
        (self.assets / "guix-1" / "all.SHA256SUMS").write_bytes(wrong)
        self.decision["builders"][0]["sums_sha256"] = digest(wrong)
        self.pin_decision()
        self.blocked_before_tar("guix-1")

    def test_changed_keyring(self):
        self.keyring.write_bytes(b"other")
        self.blocked_before_tar("keyring_digest")
        self.gpgv.assert_not_called()

    def test_missing_archive_signature(self):
        (self.assets / (release.ARCHIVE + ".asc")).write_bytes(b"replaced")
        self.blocked_before_tar("archive_signature")

    def test_release_signer_cannot_replace_cosigner(self):
        verify = self.gpgv.side_effect

        def substitute(command, **kwargs):
            result = verify(command, **kwargs)
            if command[-1].name == "cosigner.asc":
                result.stdout = signature_status()
            return result

        self.gpgv.side_effect = substitute
        self.blocked_before_tar("manifest_signer")

    def test_wrong_detached_signer(self):
        verify = self.gpgv.side_effect

        def substitute(command, **kwargs):
            result = verify(command, **kwargs)
            if command[-1].name == release.ARCHIVE:
                result.stdout = signature_status("C" * 40, "C" * 40).replace(b" 01 ", b" 00 ")
            return result

        self.gpgv.side_effect = substitute
        self.blocked_before_tar("archive_signature")

    def test_changed_manifest(self):
        self.manifest.write_bytes(self.manifest.read_bytes() + b"\n")
        self.blocked_before_tar("manifest_digest")
        self.gpgv.assert_not_called()

    def test_invalid_signature(self):
        self.verdict.returncode = 1
        self.blocked_before_tar("manifest_signer")

    def test_substituted_signer_stops_before_tar(self):
        self.verdict.stdout = signature_status(signer="D" * 40)
        self.blocked_before_tar("manifest_signer")

    def test_wrong_primary_or_signer(self):
        for status in (signature_status("C" * 40), signature_status(signer="D" * 40),
                       signature_status() * 2, b"[GNUPG:] GOODSIG only\n",
                       signature_status() + b"[GNUPG:] REVKEYSIG revoked\n",
                       signature_status() + b"[GNUPG:] EXPKEYSIG expired\n"):
            with self.subTest(), self.assertRaises(release.Blocked):
                release.check_signer(status, PRIMARY, SIGNER)

    def test_duplicate_or_substituted_signed_entry(self):
        for data in (self.line * 2, self.line.replace(b".gz", b".gz.other"),
                     b"0" * 64 + self.line[64:]):
            with self.subTest(), self.assertRaises(release.Blocked):
                release.check_entry(data)

    def test_changed_archive(self):
        self.archive.write_bytes(self.archive.read_bytes() + b"x")
        self.blocked_before_tar("archive_digest")

    def test_archive_link_is_rejected(self):
        with tarfile.open(self.archive, "w:gz") as stream:
            entry = tarfile.TarInfo(f"dashcore-{release.VERSION}/bin/dashd")
            entry.type = tarfile.SYMTYPE
            entry.linkname = "../other"
            stream.addfile(entry)
        with self.assertRaises(release.Blocked):
            release.extract_binaries(self.archive, self.work)


class NodeContract(unittest.TestCase):
    def setUp(self):
        self.report = {"checks": {}, "evidence": {}}
        self.tip = {"chain": "regtest", "blocks": 501, "headers": 501,
                    "bestblockhash": TIP, "initialblockdownload": False}
        self.network = {"version": 240007, "subversion": "/Dash Core:24.0.7/",
                        "networkactive": False, "connections": 0}
        self.rules = {name: {"type": "buried", "active": True, "height": 432}
                      for name in ("dip0003", "v20")}
        for name in ("v24", "evo_shares"):
            self.rules[name] = {"type": "bip9", "active": False, "bip9": {
                "status": "defined", "status_next": "defined", "ehf": True}}
        self.coins = [{"txid": digit * 64, "vout": 0, "confirmations": 120,
                       "spendable": True, "safe": True, "amount": 1} for digit in "12"]
        self.output = {"coinbase": True, "confirmations": 120, "value": 1, "bestblock": TIP}
        self.peers = []
        self.mined = False

    def rpc(self, method, *args, **kwargs):
        if method == "mine_fixture":
            self.mined = True
            return [f"{i:064x}" for i in range(500)] + [TIP]
        return {
            "getblockchaininfo": self.tip if self.mined else dict(self.tip, blocks=0),
            "getnetworkinfo": self.network, "getpeerinfo": self.peers,
            "createwallet": {}, "getnewaddress": "synthetic", "getbestblockhash": TIP,
            "listunspent": self.coins, "gettxout": self.output, "protx": [],
            "getdeploymentinfo": {"deployments": self.rules, "hash": TIP, "height": 501},
        }[method]

    def bootstrap(self, **options):
        regtest.bootstrap(self.rpc, self.report)
        regtest.classify(self.report, shares=options.get("shares", False),
                         valid_nodes=options.get("valid_nodes", False))

    def test_base_fixture_does_not_claim_shares_or_payment(self):
        self.bootstrap()
        self.assertTrue(self.report["evidence"]["mature_inputs"])
        self.assertNotIn("ordinary_payment", self.report["evidence"])
        self.assertFalse(self.report["checks"]["v24_active"])
        self.assertEqual(self.report["checks"]["valid_count"], 0)

    def test_wrong_network(self):
        self.tip["chain"] = "test"
        with self.assertRaises(regtest.Failure):
            self.bootstrap()
        self.assertEqual(self.report["stage"], "network")
        self.assertFalse(self.mined)

    def test_wrong_version(self):
        self.network["version"] = 240001
        with self.assertRaises(regtest.Failure):
            self.bootstrap()
        self.assertEqual(self.report["stage"], "rpc_version")
        self.assertFalse(self.mined)

    def test_no_rpc_by_deadline(self):
        process = Mock()
        process.poll.return_value = None
        rpc = Mock(side_effect=regtest.RpcUnavailable)
        with patch.object(regtest.time, "monotonic", side_effect=[0, 120, 120]), \
                patch.object(regtest.time, "sleep"), self.assertRaises(regtest.Failure):
            regtest.wait_ready(rpc, process, 0)
        rpc.assert_called_once()

    def test_p2p_peer(self):
        self.peers.append({})
        with self.assertRaises(regtest.Failure):
            self.bootstrap()
        self.assertEqual(self.report["stage"], "isolation")

    def test_immature_input(self):
        self.output["confirmations"] = 100
        with self.assertRaises(regtest.Failure):
            self.bootstrap()
        self.assertEqual(self.report["stage"], "mature_inputs")

    def test_spent_input(self):
        self.output = None
        with self.assertRaises(regtest.Failure):
            self.bootstrap()
        self.assertEqual(self.report["stage"], "mature_inputs")

    def test_duplicate_input_does_not_count_twice(self):
        self.coins[1] = self.coins[0]
        with self.assertRaises(regtest.Failure):
            self.bootstrap()
        self.assertEqual(self.report["stage"], "mature_inputs")

    def test_height_does_not_activate_dip3(self):
        self.rules["dip0003"]["active"] = False
        with self.assertRaises(release.Blocked):
            self.bootstrap()
        self.assertEqual(self.report["stage"], "dip0003")

    def test_shares_need_both_ehf_signals(self):
        for name in ("v24", "evo_shares"):
            self.rules[name].update(active=True)
            self.rules[name]["bip9"].update(status="active", status_next="active")
        self.rules["v24"]["bip9"]["ehf_height"] = 10
        self.bootstrap(shares=True)
        self.assertEqual(self.report["stage"], "ehf_activation")
        self.assertEqual(self.report["infrastructure"], "BLOCKED")
        self.assertEqual(self.report["readiness"]["base"], "READY")
        self.assertEqual(self.report["readiness"]["shares"], "BLOCKED")

    def test_empty_list_is_not_an_active_node(self):
        self.bootstrap(valid_nodes=True)
        self.assertEqual(self.report["stage"], "masternodes")
        self.assertEqual(self.report["readiness"]["base"], "READY")
        self.assertEqual(self.report["readiness"]["valid_nodes"], "BLOCKED")

    def test_missing_ehf_preserves_independent_nodes(self):
        del self.rules["evo_shares"]
        regtest.check_deployments(self.rpc("getdeploymentinfo"), self.tip, self.report)
        regtest.check_nodes(Mock(side_effect=[[TIP], [TIP]]), 501, self.report)
        regtest.classify(self.report, shares=True, valid_nodes=True)
        self.assertEqual(self.report["readiness"],
                         {"base": "READY", "valid_nodes": "READY", "shares": "BLOCKED"})

    def test_unavailable_sml_preserves_base(self):
        with patch.object(regtest, "check_nodes", side_effect=regtest.RpcUnavailable):
            self.bootstrap(shares=True, valid_nodes=True)
        self.assertFalse(self.report["checks"]["sml_read"])
        self.assertEqual(self.report["readiness"],
                         {"base": "READY", "valid_nodes": "BLOCKED", "shares": "BLOCKED"})

    def test_inconsistent_ehf_never_grants_shares(self):
        self.rules["v24"]["active"] = True
        self.bootstrap(shares=True)
        self.assertFalse(self.report["checks"]["v24_consistent"])
        self.assertEqual(self.report["readiness"]["shares"], "BLOCKED")
        self.assertEqual(self.report["readiness"]["base"], "READY")

    def test_current_ehf_and_valid_node(self):
        for rule in ("v24", "evo_shares"):
            self.rules[rule].update(active=True)
            self.rules[rule]["bip9"].update(status="active", status_next="active", ehf_height=20)
        regtest.check_deployments(self.rpc("getdeploymentinfo"), self.tip, self.report)
        regtest.check_nodes(Mock(side_effect=[[TIP], [TIP]]), 501, self.report)
        regtest.classify(self.report, shares=True, valid_nodes=True)
        self.assertEqual(self.report["readiness"]["shares"], "READY")
        self.assertEqual(self.report["checks"]["valid_count"], 1)

    def test_inconsistent_masternode_lists(self):
        rpc = Mock(side_effect=[[], [TIP]])
        with self.assertRaises(regtest.Failure):
            regtest.check_nodes(rpc, 501, self.report)


class RunnerContract(unittest.TestCase):
    def setUp(self):
        # Redirect the Ubuntu-only scratch directory in simulated runner tests.
        scratch = patch.object(run, "tempfile")
        scratch.start().TemporaryDirectory.side_effect = lambda **kwargs: tempfile.TemporaryDirectory()
        self.addCleanup(scratch.stop)

    def test_no_rpc_cleans_up_only_the_child(self):
        report = {"checks": {}, "evidence": {}}
        child = Mock(returncode=0)
        child.poll.return_value = None
        version = Mock(returncode=0, stdout=b"Dash Core version v24.0.7\n")
        with tempfile.TemporaryDirectory() as work, \
                patch.object(regtest.socket, "socket") as socket, \
                patch.object(regtest.subprocess, "run", return_value=version), \
                patch.object(regtest.subprocess, "Popen", return_value=child) as start, \
                patch.object(regtest, "wait_ready", side_effect=regtest.Failure), \
                self.assertRaises(regtest.Failure):
            socket.return_value.__enter__.return_value.getsockname.return_value = ("localhost", 1)
            regtest.run_node(Path(work), report, Mock())
        command = start.call_args.args[0]
        for flag in ("-regtest", "-networkactive=0", "-listen=0", "-dnsseed=0",
                     "-fixedseeds=0", "-rpcbind=127.0.0.1", "-rpcallowip=127.0.0.1"):
            self.assertIn(flag, command)
        self.assertEqual(report["stage"], "rpc_ready")
        child.terminate.assert_called_once_with()
        child.wait.assert_called_once_with(timeout=30)
        child.kill.assert_not_called()

    def revision_failure(self, expected, *, trust="a", target="b", tamper=False):
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp).resolve()
            trusted = root / "trusted"
            directory = trusted / run.SOURCE
            directory.mkdir(parents=True)
            for name in run.MODULES:
                (directory / name).write_bytes(b"approved")
            if tamper:
                (directory / "release.py").write_bytes(b"changed")
            candidate = root / "candidate"
            candidate.mkdir()
            args = SimpleNamespace(sha="b" * 40, trust_revision="a" * 40, target_root=candidate)

            def git(path, command, *args):
                if command == "cat-file":
                    return b"approved"
                if args == ("--show-toplevel",):
                    return os.fsencode(path)
                return ((trust if path == trusted else target) * 40).encode()

            with patch.object(run, "context", return_value=args), \
                    patch.object(run, "__file__", str(directory / "run.py")), \
                    patch.object(Path, "cwd", return_value=trusted), \
                    patch.object(run, "git", side_effect=git), \
                    patch.object(admission, "prepare") as prepare:
                result = run.execute([])
            prepare.assert_not_called()
            self.assertEqual((result["infrastructure"], result["stage"]), ("BLOCKED", expected))

    def test_target_cannot_replace_verifier_revision(self):
        self.revision_failure("trust_revision", trust="b")

    def test_changed_verifier_bytes_at_correct_head(self):
        self.revision_failure("trust_revision", tamper=True)

    def test_incorrect_target_head(self):
        self.revision_failure("target_head", target="a")

    def test_revocation_at_handoff_invalidates_all_levels(self):
        args = SimpleNamespace(mode="nightly")

        def revoked(args, decision, report):
            report["stage"] = "authorization"
            raise release.Blocked

        with patch.object(run, "context", return_value=args), \
                patch.object(run, "check_revisions", return_value=Path(run.__file__).resolve().parent), \
                patch.object(admission, "prepare"), patch.object(regtest, "run_node"), \
                patch.object(admission, "current", side_effect=revoked):
            result = run.execute([])
        self.assertTrue(result["checks"]["cleaned"])
        self.assertEqual(result["infrastructure"], "BLOCKED")
        self.assertEqual(result["stage"], "authorization")
        self.assertEqual(set(result["readiness"].values()), {"BLOCKED"})

    def test_error_cleanup_and_redaction(self):
        args = Mock(mode="nightly")
        with patch.object(run, "context", return_value=args), \
                patch.object(run, "check_revisions", return_value=Path(run.__file__).resolve().parent), \
                patch.object(admission, "prepare"), \
                patch.object(regtest, "run_node", side_effect=ValueError("private-marker")) as node:
            result = run.execute([])
        self.assertFalse(node.call_args.args[0].exists())
        self.assertEqual(result["infrastructure"], "FAIL")
        self.assertEqual(result["product"], "UNKNOWN")
        self.assertNotIn("private-marker", json.dumps(result))


if __name__ == "__main__":
    unittest.main()

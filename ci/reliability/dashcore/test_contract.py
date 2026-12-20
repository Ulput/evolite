"""Synthetic contract controls. These cannot produce live-node evidence."""

import hashlib
import io
import json
from pathlib import Path
import sys
import tarfile
import tempfile
import unittest
from unittest.mock import Mock, patch

sys.path.insert(0, str(Path(__file__).resolve().parent))
import regtest
import release
import run


PRIMARY = "A" * 40
SIGNER = "B" * 40
TIP = "f" * 64


def digest(data):
    return hashlib.sha256(data).hexdigest()


def signature_status(primary=PRIMARY, signer=SIGNER):
    return (f"[GNUPG:] VALIDSIG {signer} 2026-01-01 1 0 4 0 22 8 01 {primary}\n").encode()


class ReleaseContract(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.assets = Path(temp.name)
        self.work = self.assets / "work"
        self.work.mkdir()
        self.keyring = self.assets / "synthetic.gpg"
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
        header = b"-----BEGIN PGP SIGNED MESSAGE-----\nHash: SHA256\n\n"
        self.manifest = self.assets / release.MANIFEST
        self.manifest.write_bytes(header + self.line + self.block * 3)
        self.report = {"evidence": {}}
        self.enter_patch(patch.multiple(
            release, PRIMARY_FINGERPRINT=PRIMARY, SIGNING_FINGERPRINT=SIGNER,
            KEYRING_SHA256=digest(b"synthetic"), ARCHIVE_SHA256=checksum,
            MANIFEST_SHA256=digest(self.manifest.read_bytes()),
        ))
        self.gpgv = self.enter_patch(patch.object(release.subprocess, "run"))
        self.verdict = Mock(returncode=0, stdout=signature_status())

        def verify(command, **kwargs):
            output = command[command.index("--output") + 1]
            output.write_bytes(self.line)
            return self.verdict

        self.gpgv.side_effect = verify

    def enter_patch(self, mock):
        value = mock.start()
        self.addCleanup(mock.stop)
        return value

    def prepare(self):
        release.prepare(self.assets, self.keyring, self.work, self.report)

    def blocked_before_tar(self, stage):
        with patch.object(tarfile, "open") as opened:
            with self.assertRaises(release.Blocked):
                self.prepare()
            opened.assert_not_called()
        self.assertEqual(self.report["stage"], stage)
        self.assertNotIn("pinned_sha256_before_unpack", self.report["evidence"])

    def test_authenticated_snapshot(self):
        self.prepare()
        self.gpgv.assert_called_once()
        self.assertEqual((self.work / "release.asc").read_bytes(),
                         self.manifest.read_bytes()[:-2 * len(self.block)])
        self.assertTrue(self.report["evidence"]["pinned_sha256_before_unpack"])
        self.assertEqual((self.work / "dashd").read_bytes(), b"x")
        self.assertEqual((self.work / "dash-cli").read_bytes(), b"x")

    def test_missing_trust(self):
        with patch.object(release, "PRIMARY_FINGERPRINT", None):
            self.blocked_before_tar("trust_root")
        self.gpgv.assert_not_called()

    def test_changed_keyring(self):
        self.keyring.write_bytes(b"other")
        self.blocked_before_tar("keyring_digest")
        self.gpgv.assert_not_called()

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
        self.network = {"version": 240000, "subversion": "/Dash Core:24.0.0/",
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
        if method == "generatetoaddress":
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
        regtest.bootstrap(self.rpc, self.report, shares=options.get("shares", False),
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
        with self.assertRaises(release.Blocked):
            self.bootstrap(shares=True)
        self.assertEqual(self.report["stage"], "ehf_activation")

    def test_empty_list_is_not_an_active_node(self):
        with self.assertRaises(release.Blocked):
            self.bootstrap(valid_nodes=True)
        self.assertEqual(self.report["stage"], "masternodes")

    def test_current_ehf_and_valid_node(self):
        for rule in ("v24", "evo_shares"):
            self.rules[rule].update(active=True)
            self.rules[rule]["bip9"].update(status="active", status_next="active", ehf_height=20)
        regtest.check_deployments(self.rpc("getdeploymentinfo"), self.tip, self.report)
        regtest.check_nodes(Mock(side_effect=[[TIP], [TIP]]), 501, self.report)
        regtest.require_features(self.report, shares=True, valid_nodes=True)
        self.assertEqual(self.report["checks"]["valid_count"], 1)

    def test_inconsistent_masternode_lists(self):
        rpc = Mock(side_effect=[[], [TIP]])
        with self.assertRaises(regtest.Failure):
            regtest.check_nodes(rpc, 501, self.report)


class RunnerContract(unittest.TestCase):
    def test_no_rpc_cleans_up_only_the_child(self):
        report = {"checks": {}, "evidence": {}}
        child = Mock(returncode=0)
        child.poll.return_value = None
        version = Mock(returncode=0, stdout=b"Dash Core version v24.0.0\n")
        with tempfile.TemporaryDirectory() as work, \
                patch.object(regtest.socket, "socket") as socket, \
                patch.object(regtest.subprocess, "run", return_value=version), \
                patch.object(regtest.subprocess, "Popen", return_value=child) as start, \
                patch.object(regtest, "wait_ready", side_effect=regtest.Failure), \
                self.assertRaises(regtest.Failure):
            socket.return_value.__enter__.return_value.getsockname.return_value = ("localhost", 1)
            regtest.run_node(Path(work), report)
        command = start.call_args.args[0]
        for flag in ("-regtest", "-networkactive=0", "-listen=0", "-dnsseed=0",
                     "-fixedseeds=0", "-rpcbind=127.0.0.1", "-rpcallowip=127.0.0.1"):
            self.assertIn(flag, command)
        self.assertEqual(report["stage"], "rpc_ready")
        child.terminate.assert_called_once_with()
        child.wait.assert_called_once_with(timeout=30)
        child.kill.assert_not_called()

    def test_incorrect_target_head(self):
        args = ["--assets", ".", "--keyring", "public.gpg", "--mode", "pr", "--sha", "a" * 40]
        with patch.object(run.platform, "machine", return_value="x86_64"), \
                patch.object(sys, "platform", "linux"), \
                patch.object(run.platform, "freedesktop_os_release", return_value={"ID": "ubuntu"}), \
                patch.object(run.subprocess, "run", return_value=Mock(returncode=0, stdout=b"b" * 40)), \
                patch.object(release, "prepare") as prepare:
            result = run.execute(args)
        prepare.assert_not_called()
        self.assertEqual((result["infrastructure"], result["stage"]), ("BLOCKED", "target_head"))

    def test_error_cleanup_and_redaction(self):
        args = Mock(mode="nightly")
        with patch.object(run, "context", return_value=args), \
                patch.object(release, "prepare"), \
                patch.object(regtest, "run_node", side_effect=ValueError("private-marker")) as node:
            result = run.execute([])
        self.assertFalse(node.call_args.args[0].exists())
        self.assertTrue(node.call_args.kwargs["shares"])
        self.assertEqual(result["infrastructure"], "FAIL")
        self.assertEqual(result["product"], "UNKNOWN")
        self.assertNotIn("private-marker", json.dumps(result))


if __name__ == "__main__":
    unittest.main()

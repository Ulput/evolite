"""Offline checks for the real-node adapter. These never authorize a reference."""

import json
from pathlib import Path
import sys
import tempfile
from types import SimpleNamespace
import unittest
from unittest.mock import Mock, patch

ROOT = Path(__file__).resolve().parents[2]
sys.path.append(str(ROOT / "ci/reliability/dashcore"))
import observations as obs
import regtest
import release
import run


class ProviderError(Exception):
    pass


class Contract(unittest.TestCase):
    def setUp(self):
        self.probe = obs.module("fixture_probe", ROOT / run.PROBES[0])
        self.suite = obs.Suite.__new__(obs.Suite)
        self.suite.args = SimpleNamespace(profile="native")
        self.suite.report = {"stage": "payment", "groups": {}, "checks": {}}
        self.suite.probe = self.probe
        self.suite.special = SimpleNamespace(CheckFailed=ProviderError)
        self.suite.authorize = Mock()

    def test_only_exact_error_is_a_refusal(self):
        refusal = b'{"id":2,"result":null,"error":{"code":-26,"message":"bad-txns-inputs-duplicate"}}'
        with self.assertRaises(self.probe.Rejection) as context:
            obs.decode(refusal, 500, 2, self.probe.Rejection)
        self.assertEqual(context.exception.code, -26)
        for body, status in ((refusal, 200), (refusal.replace(b'"id":2', b'"id":1'), 500),
                             (refusal.replace(b'"id":2', b'"id":2,"id":2'), 500),
                             (refusal.replace(b"-26", b"false"), 500)):
            with self.assertRaises(regtest.Failure):
                obs.decode(body, status, 2, self.probe.Rejection)
        with self.assertRaises(regtest.RpcUnavailable):
            obs.decode(refusal.replace(b"-26", b"-28"), 500, 2, self.probe.Rejection)

    def test_private_rpc_loopback_typed_and_authorized_each_time(self):
        authorize = Mock()
        with tempfile.TemporaryDirectory() as root, patch.object(obs, "HTTPConnection") as http:
            data = Path(root)
            (data / "regtest").mkdir()
            (data / "regtest/.cookie").write_bytes(b"__cookie__:fixture")
            rpc = obs.client(data, 12345, authorize, self.probe.Rejection)
            conn = http.return_value
            reply = conn.getresponse.return_value
            reply.status = 200
            reply.read.return_value = b'{"id":1,"result":0.00000001,"error":null}'
            self.assertEqual(self.probe.duffs(rpc("gettxout", "fixture", 0, "true")), 1)
            http.assert_called_once_with("127.0.0.1", 12345, timeout=30)
            self.assertIs(json.loads(conn.request.call_args.args[2])["params"][2], True)
            authorize.side_effect = release.Blocked
            with self.assertRaises(release.Blocked):
                rpc("getblockcount")
            self.assertEqual(authorize.call_count, 2)
            self.assertEqual(conn.request.call_count, 1)

    def test_transport_timeout_is_never_retried_as_a_refusal(self):
        with tempfile.TemporaryDirectory() as root, patch.object(obs, "HTTPConnection") as http:
            data = Path(root)
            (data / "regtest").mkdir()
            (data / "regtest/.cookie").write_bytes(b"__cookie__:fixture")
            rpc = obs.client(data, 12345, Mock(), self.probe.Rejection)
            http.return_value.request.side_effect = TimeoutError
            with self.assertRaises(regtest.RpcUnavailable):
                self.probe.submit(rpc, b"")
            self.assertEqual(http.return_value.request.call_count, 1)

    def test_explicit_controlled_activation_only(self):
        self.assertEqual(self.suite.options(), [])
        self.suite.args.profile = "shared"
        self.assertEqual(self.suite.options(), [
            "-vbparams=v24:0:999999999999:500:100:80:60:5:0",
            "-vbparams=evo_shares:0:999999999999:500:100:80:60:5:0"])

    def test_projection_failure_and_selection_only_are_distinct(self):
        for failure, result in ((self.probe.Mismatch, "FAIL"), (self.probe.SelectionOnly, "BLOCKED")):
            case = Mock()
            case.verify.side_effect = failure
            with patch.object(obs, "worker", return_value=(0, b"private-marker")):
                self.suite.record("payment", lambda: self.suite.compare(case))
            case.verify.assert_called_once()
            group = self.suite.report["groups"]["payment"]
            self.assertEqual(group["result"], result)
            self.assertTrue(group["node_observed"])
            self.assertNotIn("private-marker", json.dumps(self.suite.report))

    def test_invalid_or_incomplete_roster_never_runs_vote(self):
        self.suite.special.run = Mock(side_effect=ProviderError)
        with patch.object(obs, "wait_index"), patch.object(obs, "synchronize"), \
                patch.object(self.probe, "payment", return_value=Mock()), \
                patch.object(self.probe, "proposal", return_value=(Mock(), "parent")), \
                patch.object(self.probe, "voting") as vote, patch.object(self.suite, "compare"):
            self.suite.measure(Mock())
            vote.assert_not_called()
        groups = self.suite.report["groups"]
        self.assertEqual(groups["special"]["result"], "FAIL")
        self.assertEqual(groups["vote"]["result"], "BLOCKED")
        self.assertEqual(groups["proposal"]["result"], "PASS")
        self.assertEqual(groups["payment"]["result"], "PASS")

    def test_missing_group_or_missing_ehf_cannot_go_green(self):
        report = {"profile": "native", "groups": {}, "infrastructure": "PASS"}
        with self.assertRaises(regtest.Failure):
            obs.verdict(report)
        report["groups"] = {name: {"result": "PASS"} for name in
                            ("payment", "special", "proposal", "roster", "vote")}
        report["infrastructure"] = "BLOCKED"
        obs.verdict(report)
        self.assertEqual(report["infrastructure"], "BLOCKED")
        report["groups"]["payment"]["result"] = "FAIL"
        obs.verdict(report)
        self.assertEqual(report["infrastructure"], "FAIL")

    def test_revocation_invalidates_earlier_observations(self):
        def interrupted(_, report):
            report.update(groups={"vote": {"result": "PASS"}}, evidence={"rpc_ready": True})
            raise PermissionError
        with patch.object(run, "context"), patch.object(run, "trusted_run", side_effect=interrupted):
            report = run.execute([])
        self.assertEqual(report["groups"], {})
        self.assertEqual(report["evidence"], {})
        self.assertFalse(report["finalized"])
        self.assertEqual(report["infrastructure"], "BLOCKED")


if __name__ == "__main__":
    unittest.main()

"""Offline checks for the real-node adapter. These never authorize a reference."""

import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import textwrap
from types import SimpleNamespace
import unittest
from unittest.mock import Mock, patch

ROOT = Path(__file__).resolve().parents[2]
sys.path.append(str(ROOT / "ci/reliability/dashcore"))
import admission
import observations as obs
import regtest
import release
import run


class WorkflowContract(unittest.TestCase):
    repository = "example/wallet"
    pr = "example/wallet/.github/workflows/ci.yml@refs/pull/42/merge"
    nightly = "example/wallet/.github/workflows/nightly.yml@refs/heads/master"

    def setUp(self):
        # Exercise the actual first step without a YAML dependency under python -I -S.
        workflow = (ROOT / ".github/workflows/core-regtest.yml").read_text(encoding="utf-8")
        steps = workflow.split("\n    steps:\n", 1)[1]
        first, following = steps.split("\n      - ", 1)
        self.assertTrue(following.startswith("uses: actions/checkout@"))
        header, script = first.split("\n        run: |\n", 1)
        self.assertIn("shell: bash", header)
        self.assertIn("PR_HEAD: ${{ github.event.pull_request.head.sha }}", header)
        self.script = textwrap.dedent(script)
        self.header = header

    def check_step(self, expected, event="pull_request", mode="pr", caller=pr, **changes):
        env = dict(GITHUB_REPOSITORY=self.repository, GITHUB_EVENT_NAME=event, MODE=mode,
                   TRUST_REVISION="a" * 40, WORKFLOW_SHA="b" * 40, TARGET_SHA="c" * 40,
                   PR_HEAD="c" * 40 if event == "pull_request" else "")
        if caller is not None:
            env["CALLER_REF"] = caller
        env.update(changes)
        result = subprocess.run(["bash", "--noprofile", "--norc", "-c", self.script],
                                env=env, capture_output=True, timeout=10)
        self.assertEqual(result.returncode, expected)
        if expected:
            self.assertIn(b"BLOCKED", result.stdout)

    def test_caller_ref_comes_from_github(self):
        self.assertIn("CALLER_REF: ${{ github.workflow_ref }}", self.header)

    def test_pr_merge_workflow_can_check_a_distinct_head(self):
        self.check_step(0)

    def test_scheduled_and_manual_nightly(self):
        for event in ("schedule", "workflow_dispatch"):
            with self.subTest(event=event):
                self.check_step(0, event, "nightly", self.nightly)

    def test_wrong_or_missing_caller_blocks_before_checkout(self):
        for event, mode, valid, other in (("pull_request", "pr", self.pr, self.nightly),
                                          ("schedule", "nightly", self.nightly, self.pr),
                                          ("workflow_dispatch", "nightly", self.nightly, self.pr)):
            wrong_path = other.split("@")[0] + "@" + valid.split("@")[1]
            for caller in (None, "", wrong_path, valid.replace("example/", "other/"),
                           valid.replace(".yml@", ".yml.bak@"),
                           valid.split("@")[0] + "@", valid.replace(".yml@", ".yml@copy.yml@")):
                with self.subTest(event=event, caller=caller):
                    self.check_step(2, event, mode, caller)

    def test_wrong_event_mode_or_target_blocks_before_checkout(self):
        self.check_step(2, "pull_request", "nightly", self.nightly)
        self.check_step(2, "workflow_dispatch", "pr", self.pr)
        self.check_step(2, "schedule", "pr", self.pr)
        self.check_step(2, "push", "pr", self.pr)
        self.check_step(2, PR_HEAD="d" * 40)
        self.check_step(2, GITHUB_REPOSITORY="")
        for name in ("TRUST_REVISION", "TARGET_SHA", "WORKFLOW_SHA"):
            with self.subTest(name=name):
                self.check_step(2, **{name: "dev"})


class FetchContract(unittest.TestCase):
    def setUp(self):
        self.job = obs.module("core_fetch", ROOT / "ci/reliability/core-fetch.py")
        bundle = ROOT / "ci/core-trust"
        self.decision = admission.read_record(bundle / "decision.json", admission.DECISION_SHA256)
        self.argv = ["assets", str(bundle), "a" * 40, "b" * 40, "42-3", "nightly"]
        self.enterContext(patch.dict(os.environ, TRUST_REVISION="a" * 40, TARGET_SHA="b" * 40,
                                     RUN_ID="42-3", MODE="nightly"))
        self.clock = self.enterContext(patch.object(admission.time, "time"))
        self.clock.return_value = self.decision["valid_from"]
        self.prepare = self.enterContext(patch.object(self.job, "prepare_bundle"))
        self.fetch = self.enterContext(patch.object(self.job, "fetch"))

    def test_reviewed_job_fetches_only_the_expected_release_files(self):
        self.job.main(self.argv)
        self.prepare.assert_called_once()
        self.assertEqual([call.args[1] for call in self.fetch.call_args_list],
                         [release.MANIFEST, release.ARCHIVE + ".asc", release.ARCHIVE])

    def test_wrong_job_inputs_block_before_any_download(self):
        for index, value in ((2, "c" * 40), (3, "d" * 40), (4, "42-2"), (5, "pr")):
            argv = self.argv.copy()
            argv[index] = value
            with self.subTest(index=index), self.assertRaises(release.Blocked):
                self.job.main(argv)
        self.prepare.assert_not_called()
        self.fetch.assert_not_called()

    def test_decision_expiry_blocks_before_and_during_download(self):
        for stage in range(4):
            self.clock.side_effect = [self.decision["valid_from"]] * stage + [self.decision["review_by"]]
            self.prepare.reset_mock()
            self.fetch.reset_mock()
            with self.subTest(stage=stage), self.assertRaises(release.Blocked):
                self.job.main(self.argv)
            self.assertEqual(self.prepare.called, stage > 0)
            self.assertEqual(self.fetch.call_count, (0, 0, 2, 3)[stage])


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

    def test_supervisor_binds_each_profile_to_the_reviewed_attempt(self):
        for profile in ("native", "shared"):
            attempt = "42-3-" + profile
            argv = ["--assets", "assets", "--bundle", "bundle", "--target-root", "candidate",
                    "--trust-revision", "a" * 40, "--sha", "b" * 40, "--mode", "pr",
                    "--run", attempt, "--profile", profile, "--require-valid-nodes", "--require-shares",
                    "--worker", str(Path(__file__).resolve()), "--worker-sha256", "c" * 64,
                    "--image", "sha256:" + "d" * 64]
            report = {}
            with self.subTest(profile=profile), patch.object(sys, "platform", "linux"), \
                    patch.object(run.platform, "machine", return_value="x86_64"), \
                    patch.object(run.platform, "freedesktop_os_release", return_value={"ID": "ubuntu"}), \
                    patch.dict(os.environ, TRUST_REVISION="a" * 40, TARGET_SHA="b" * 40,
                               RUN_ID="42-3", MODE="pr"):
                args = run.context(argv, report)
                admission.check_job(args, report)
                self.assertTrue(args.require_valid_nodes and args.require_shares)
                self.assertEqual((report["profile"], report["run"]), (profile, attempt))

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

    def test_interrupted_run_invalidates_earlier_observations(self):
        def interrupted(_, report):
            report.update(groups={"vote": {"result": "PASS"}}, evidence={"rpc_ready": True})
            raise PermissionError
        with patch.object(run, "context"), patch.object(run, "trusted_run", side_effect=interrupted):
            report = run.execute([])
        self.assertEqual(report["groups"], {})
        self.assertEqual(report["evidence"], {})
        self.assertFalse(report["finalized"])
        self.assertEqual(report["infrastructure"], "BLOCKED")


class TemplateMining(unittest.TestCase):
    def setUp(self):
        self.template = dict(previousblockhash="a" * 64, height=1, bits="207fffff",
                             version=4, curtime=1, transactions=[], coinbase_payload="",
                             coinbasevalue=50, masternode=[], superblock=[])
        self.chain = dict(chain="regtest", bestblockhash="a" * 64, blocks=0)
        self.submissions = []

    def rpc(self, method, *args):
        if method == "submitblock":
            self.submissions.append(bytes.fromhex(args[0]))
            return next(self.replies)
        if method == "getblock":
            tx = self.submissions[-1][81:]
            return {"tx": [obs.blocks.digest(tx)[::-1].hex()]}
        return {
            "getblockchaininfo": self.chain,
            "getnetworkinfo": dict(networkactive=False, connections=0),
            "getpeerinfo": [],
            "getaddressinfo": dict(ismine=True, address="local", scriptPubKey="51"),
            "getblocktemplate": self.template,
            "getblockhash": "b" * 64,
            "getbestblockhash": "b" * 64,
        }[method]

    def test_only_high_hash_retries_and_only_nonce_changes(self):
        self.replies = iter(["high-hash", None])
        self.assertEqual(obs.blocks.mine(self.rpc, 1, "local", 10), ["b" * 64])
        first, second = self.submissions
        self.assertEqual(first[:76] + first[80:], second[:76] + second[80:])
        self.assertNotEqual(first[76:80], second[76:80])

    def test_rejection_or_uncertain_response_never_retries(self):
        for result in ("bad-cb-amount", "duplicate", "inconclusive", False):
            self.submissions.clear()
            self.replies = iter([result, None])
            with self.assertRaises(regtest.Failure):
                obs.blocks.mine(self.rpc, 1, "local", 10)
            self.assertEqual(len(self.submissions), 1)

    def test_never_submit_on_wrong_chain_stale_tip_or_altered_transaction(self):
        for target, key, wrong in ((self.chain, "chain", "test"),
                                   (self.template, "previousblockhash", "c" * 64),
                                   (self.template, "transactions", [{"data": "00", "hash": "0" * 64}])):
            with patch.dict(target, {key: wrong}), self.assertRaises(regtest.Failure):
                obs.blocks.mine(self.rpc, 1, "local", 10)
            self.assertFalse(self.submissions)


if __name__ == "__main__":
    unittest.main()

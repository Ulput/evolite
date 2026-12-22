"""Fixed trusted probes. Only the private input of a single case crosses into T."""

import base64
from decimal import Decimal
import hashlib
from http.client import HTTPConnection, HTTPException
import importlib.util
import json
import os
from pathlib import Path
import re
import select
import signal
import subprocess
import sys
import tempfile
import time
import uuid

import regtest
import blocks
from regtest import expect, RpcUnavailable

METHODS = regtest.RPC_METHODS | {
    "getblocktemplate", "submitblock", "getindexinfo", "mnsync", "getaddressinfo", "decoderawtransaction",
    "signrawtransactionwithwallet", "signmessage", "voteraw", "bls", "sendtoaddress",
    "createrawtransaction", "testmempoolaccept",
}
TEST = "reliability::differential::product_probe"
LIMIT = 8 * 1024
DOCKER = "/usr/bin/docker"


def module(name, filename):
    # The orchestrator has checked these exact bytes against R. No T on sys.path.
    spec = importlib.util.spec_from_file_location(name, Path.cwd() / filename)
    result = importlib.util.module_from_spec(spec)
    sys.modules[name] = result
    spec.loader.exec_module(result)
    return result


def unique(pairs):
    result = dict(pairs)
    expect(len(result) == len(pairs))
    return result


def invalid(_):
    raise regtest.Failure


def decode(raw, status, sequence, rejection):
    reply = json.loads(raw, object_pairs_hook=unique, parse_float=Decimal, parse_constant=invalid)
    expect(type(reply) is dict and type(reply["id"]) is int and reply["id"] == sequence)
    error = reply["error"]
    if error is not None:
        expect(reply["result"] is None and status in (400, 404, 500))
        expect(type(error["code"]) is int and type(error["message"]) is str)
        if error["code"] == -28:  # warming up
            raise RpcUnavailable
        raise rejection(error["code"], error["message"])
    expect(status == 200)
    return reply["result"]


def client(data, port, authorize, rejection):
    sequence = 0

    def rpc(method, *args, timeout=30):
        nonlocal sequence
        authorize()
        if method == "mine_fixture":
            return blocks.mine(rpc, *args, timeout)
        expect(method in METHODS)
        sequence += 1
        # The original CLI probes use textual boolean parameters.
        args = list(args)
        if method in ("gettxout", "protx") and len(args) > 2 and args[2] in ("true", "false"):
            args[2] = args[2] == "true"
        body = json.dumps(dict(id=sequence, method=method, params=args), allow_nan=False)
        conn = HTTPConnection(regtest.HOST, port, timeout=timeout)
        try:
            cookie = (data / "regtest" / ".cookie").read_bytes().strip()
            expect(cookie.startswith(b"__cookie__:"))
            conn.request("POST", "/", body, {
                "Content-Type": "application/json",
                "Authorization": "Basic " + base64.b64encode(cookie).decode("ascii"),
            })
            response = conn.getresponse()
            raw = response.read(4_194_305)
            expect(len(raw) <= 4_194_304)
            return decode(raw, response.status, sequence, rejection)
        except (HTTPException, OSError):
            raise RpcUnavailable from None
        finally:
            conn.close()

    return rpc


def worker(args, payload):
    """Run only the candidate executable. No checkout, datadir, network or host env."""
    with args.worker.open("rb") as binary:
        expect(hashlib.file_digest(binary, "sha256").hexdigest() == args.worker_sha256)
    name = "probe-" + uuid.uuid4().hex
    cmd = [DOCKER, "run", "--pull=never", "--name", name, "--interactive",
           "--network=none", "--read-only", "--cap-drop=ALL", "--security-opt=no-new-privileges",
           "--user=65534:65534", "--pids-limit=32", "--memory=1g", "--cpus=1",
           "--log-driver=none", "--ulimit=core=0", "--ulimit=nofile=64:64",
           "--mount", f"type=bind,src={args.worker},dst=/probe,readonly"]
    for directory in ("/usr/lib", "/lib", "/lib64"):
        cmd += ["--mount", f"type=bind,src={directory},dst={directory},readonly"]
    cmd += [args.image, "/probe", "--ignored", "--exact", TEST, "--nocapture", "--test-threads=1"]
    output = bytearray()
    with tempfile.TemporaryFile() as request:
        request.write(payload)
        request.seek(0)
        deadline = time.monotonic() + 30
        proc = subprocess.Popen(cmd, stdin=request, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL)
        try:
            with proc.stdout as pipe:
                while True:
                    remaining = deadline - time.monotonic()
                    if remaining <= 0 or not select.select([pipe], [], [], remaining)[0]:
                        raise RpcUnavailable
                    part = os.read(pipe.fileno(), LIMIT + 1 - len(output))
                    if not part:
                        break
                    output.extend(part)
                    expect(len(output) <= LIMIT)
            code = proc.wait(timeout=max(0, deadline - time.monotonic()))
        finally:
            if proc.poll() is None:
                proc.kill()
                proc.wait(timeout=5)
            cleanup = subprocess.run([DOCKER, "rm", "-f", name], timeout=15,
                                     stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
            expect(cleanup.returncode == 0)
    expect(code == 0 and output.count(b"running 1 test\n") == 1)
    expect(output.count(TEST.encode()) == 1)
    expect(len(re.findall(rb"(?m)^test result: ok\. 1 passed; 0 failed; 0 ignored;", output)) == 1)
    return code, bytes(output)


def wait_index(rpc):
    deadline = time.monotonic() + 30
    while time.monotonic() < deadline:
        index = rpc("getindexinfo", "txindex").get("txindex", {})
        if index.get("synced") is True and index["best_block_height"] == rpc("getblockcount"):
            return
        time.sleep(0.25)
    raise RpcUnavailable


def synchronize(rpc):
    # No peers on a private regtest chain. Advance Core's own local sync phases,
    # then check the node's state rather than treating an RPC receipt as proof.
    for _ in range(3):
        state = rpc("mnsync", "status")
        if state["IsSynced"] is True and state["IsBlockchainSynced"] is True:
            rpc("getgovernanceinfo")
            return
        rpc("mnsync", "next")
    raise RpcUnavailable


class Suite:
    def __init__(self, args, report, authorize, paths):
        self.args = args
        self.report = report
        self.authorize = authorize
        self.probe = module("trusted_differential", paths[0])
        self.special = module("trusted_special", paths[1])

    def options(self):
        if self.args.profile == "native":
            return []
        return [f"-vbparams={rule}:0:999999999999:500:100:80:60:5:0"
                for rule in ("v24", "evo_shares")]

    def connect(self, data, port):
        return client(data, port, self.authorize, self.probe.Rejection)

    def compare(self, case):
        self.authorize()
        group = self.report["groups"][self.report["stage"]]
        group["node_observed"] = True
        attempt = uuid.uuid4().hex
        code, output = worker(self.args, case.encode(attempt))
        group["worker_exit"] = code
        case.verify(attempt, code, output)

    def record(self, name, operation):
        self.report["stage"] = name
        entry = self.report["groups"][name] = {"result": "BLOCKED"}
        start = time.monotonic()

        def deadline(_signal, _frame):
            raise TimeoutError

        # Only the single-threaded Linux supervisor sets this timer.
        timed = sys.platform == "linux"
        if timed:
            previous = signal.signal(signal.SIGALRM, deadline)
            signal.alarm(180)
        try:
            value = operation()
            entry["result"] = "PASS"
            return value
        except self.probe.SelectionOnly:
            entry["reason"] = "selection_only"
            entry["projection_matched"] = True
        except self.probe.Unavailable:
            entry["reason"] = "prerequisite"
        except self.special.CheckFailed:
            entry.update(result="FAIL", reason="provider")
        except self.probe.Mismatch:
            entry.update(result="FAIL", reason="projection" if "worker_exit" in entry else "node")
        except (self.probe.Rejection, AssertionError, regtest.Failure):
            entry["result"] = "FAIL"
        finally:
            if timed:
                signal.alarm(0)
                signal.signal(signal.SIGALRM, previous)
            entry["duration_ms"] = regtest.elapsed(start)

    def measure(self, rpc):
        def mine(count):
            prior = rpc("getblockcount")
            blocks = rpc("mine_fixture", count, rpc("getnewaddress"), timeout=180)
            expect(len(blocks) == len(set(blocks)) == count and count > 0)
            expect(rpc("getblockcount") == prior + count and blocks[-1] == rpc("getbestblockhash"))
            wait_index(rpc)
            return blocks

        def shared():
            counts = self.special.run_shared(rpc, mine)
            expect(counts == self.special.SHARED_COUNTS)
            self.report["checks"]["shared"] = counts

        def regular():
            result = self.special.run(rpc, mine)
            expect(result["counts"] == self.special.REGULAR_COUNTS)
            self.report["checks"]["special"] = result["counts"]
            return result

        def roster():
            if not prepared:
                raise self.probe.Unavailable
            mine(16)
            registered, valid = self.probe.members(rpc)
            matches = [row for row in valid if row[0] == prepared["protx_hash"]]
            expect(len(matches) == 1 and matches[0][1:4] == (
                prepared["collateral_txid"], prepared["collateral_vout"], prepared["voting_address"]))
            return registered, valid

        def proposal():
            wait_index(rpc)
            synchronize(rpc)
            case, parent = self.probe.proposal(rpc)
            self.compare(case)
            return parent

        def vote():
            if parent is None or before is None:
                raise self.probe.Unavailable
            self.compare(self.probe.voting(rpc, parent, before, prepared["protx_hash"]))

        self.report["stage"] = "txindex"
        wait_index(rpc)
        if self.args.profile == "shared":
            self.record("shared", shared)
            return
        self.record("payment", lambda: self.compare(self.probe.payment(rpc)))
        prepared = self.record("special", regular)
        before = self.record("roster", roster)
        parent = self.record("proposal", proposal)
        self.record("vote", vote)


def verdict(report):
    groups = report["groups"]
    required = {"shared"} if report["profile"] == "shared" else {
        "payment", "special", "roster", "proposal", "vote"}
    expect(set(groups) == required)
    results = [entry["result"] for entry in groups.values()]
    expect(set(results) <= {"PASS", "FAIL", "BLOCKED"})
    report["counts"] = {name: results.count(name) for name in ("PASS", "FAIL", "BLOCKED")}
    report["counts"]["ignored"] = 0
    if "FAIL" in results:
        report.update(stage="comparison", infrastructure="FAIL")
    elif set(results) != {"PASS"} and report["infrastructure"] == "PASS":
        report.update(stage="incomplete", infrastructure="BLOCKED")

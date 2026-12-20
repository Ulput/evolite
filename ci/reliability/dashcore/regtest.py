"""Single-process regtest fixture. Raw RPC results stay inside the fixture."""

import json
import re
import socket
import subprocess
import time
from decimal import Decimal

from release import Blocked, VERSION


HOST = "127.0.0.1"
BLOCKS = 501
RPC_LIMIT = 120
ISOLATION = (
    "-networkactive=0", "-listen=0", "-connect=0", "-maxconnections=0", "-dnsseed=0",
    "-fixedseeds=0", "-discover=0", "-listenonion=0", "-dns=0",
    f"-rpcbind={HOST}", f"-rpcallowip={HOST}",
)
RPC_METHODS = frozenset({
    "getblockcount", "getblockchaininfo", "getnetworkinfo", "getpeerinfo",
    "getdeploymentinfo", "getblockhash", "getbestblockhash", "getblock",
    "createwallet", "getnewaddress", "generatetoaddress", "listunspent", "gettxout",
    "getrawmempool", "getmempoolentry", "getrawtransaction", "gettransaction",
    "sendrawtransaction", "protx", "gobject", "getgovernanceinfo",
})


class Failure(Exception):
    """Observed behavior contradicted a fixture invariant."""


class RpcUnavailable(Exception):
    pass


def expect(condition):
    if not condition:
        raise Failure


def valid_hash(value):
    return isinstance(value, str) and re.fullmatch("[0-9a-f]{64}", value)


def elapsed(start):
    return int((time.monotonic() - start) * 1000)


def wait_ready(rpc, process, start):
    deadline = start + RPC_LIMIT
    while True:
        remaining = deadline - time.monotonic()
        if remaining <= 0 or process.poll() is not None:
            raise Failure
        try:
            height = rpc("getblockcount", timeout=min(remaining, 5))
        except RpcUnavailable:
            time.sleep(max(0, min(0.25, deadline - time.monotonic())))
            continue
        expect(type(height) is int and height >= 0 and time.monotonic() <= deadline)
        return elapsed(start)


def check_network(rpc, report):
    report["stage"] = "network"
    chain = rpc("getblockchaininfo")
    expect(chain["chain"] == "regtest")
    report["checks"]["regtest"] = True
    report["stage"] = "rpc_version"
    network = rpc("getnetworkinfo")
    expect(type(network["version"]) is int and network["version"] == 240000)
    expect(network["subversion"] == f"/Dash Core:{VERSION}/")
    report["checks"]["rpc_version"] = True
    report["stage"] = "isolation"
    expect(network["networkactive"] is False)
    expect(type(network["connections"]) is int and network["connections"] == 0)
    expect(rpc("getpeerinfo") == [])
    report["evidence"]["isolated_regtest"] = True
    return chain


def check_deployments(info, tip, report):
    report["stage"] = "deployment_tip"
    expect(type(info["height"]) is int and info["height"] == tip["blocks"])
    expect(info["hash"] == tip["bestblockhash"])
    rules = info["deployments"]
    checks = report["checks"]
    for rule in ("dip0003", "v20"):
        report["stage"] = rule
        entry = rules[rule]
        expect(entry["type"] == "buried" and type(entry["height"]) is int)
        if entry["active"] is not True or not 0 <= entry["height"] <= info["height"]:
            raise Blocked
        checks[rule + "_active"] = True
    for rule in ("v24", "evo_shares"):
        report["stage"] = rule
        entry = rules[rule]
        state = entry["bip9"]
        expect(entry["type"] == "bip9" and state["ehf"] is True)
        expect(type(entry["active"]) is bool)
        for field in ("status", "status_next"):
            expect(state[field] in ("defined", "started", "locked_in", "active", "failed"))
        expect(entry["active"] == (state["status_next"] == "active"))
        signal = state.get("ehf_height")
        active = (entry["active"] is True and state["status"] == "active"
                  and state["status_next"] == "active" and type(signal) is int
                  and 0 < signal <= info["height"])
        checks[rule + "_active"] = active


def check_inputs(rpc, tip):
    coins = rpc("listunspent", 101)
    seen = set()
    for coin in coins:
        if coin["spendable"] is not True or coin["safe"] is not True:
            continue
        tx, index = coin["txid"], coin["vout"]
        expect(valid_hash(tx) and type(index) is int and index >= 0)
        expect(type(coin["confirmations"]) is int and coin["confirmations"] >= 101)
        expect(type(coin["amount"]) in (int, Decimal) and coin["amount"] > 0)
        output = rpc("gettxout", tx, index, "true")
        expect(isinstance(output, dict) and output["bestblock"] == tip["bestblockhash"])
        expect(output["coinbase"] is True and type(output["value"]) in (int, Decimal))
        expect(type(output["confirmations"]) is int)
        expect(output["confirmations"] == coin["confirmations"] and output["value"] == coin["amount"])
        seen.add((tx, index))
        if len(seen) == 2:
            return
    raise Failure


def check_nodes(rpc, height, report):
    report["stage"] = "masternodes"
    lists = []
    for kind in ("registered", "valid"):
        entries = rpc("protx", "list", kind, "false", height)
        expect(isinstance(entries, list) and all(valid_hash(item) for item in entries))
        expect(len(entries) == len(set(entries)))
        lists.append(set(entries))
    registered, valid = lists
    expect(valid <= registered)
    report["checks"].update(sml_read=True, registered_count=len(registered), valid_count=len(valid))


def require_features(report, shares, valid_nodes):
    checks = report["checks"]
    if shares and not (checks["v24_active"] and checks["evo_shares_active"]):
        report["stage"] = "ehf_activation"
        raise Blocked
    if (valid_nodes or shares) and not checks["valid_count"]:
        report["stage"] = "masternodes"
        raise Blocked


def bootstrap(rpc, report, *, shares, valid_nodes):
    initial = check_network(rpc, report)
    report["stage"] = "chain"
    expect(type(initial["blocks"]) is int and initial["blocks"] == 0)
    start = time.monotonic()
    rpc("createwallet", "fixture")
    destination = rpc("getnewaddress")
    expect(isinstance(destination, str) and destination.isalnum())
    mined = rpc("generatetoaddress", BLOCKS, destination, timeout=180)
    expect(isinstance(mined, list) and len(mined) == BLOCKS)
    expect(all(valid_hash(item) for item in mined) and len(set(mined)) == BLOCKS)
    tip = rpc("getblockchaininfo")
    expect(tip["chain"] == "regtest" and tip["blocks"] == tip["headers"] == BLOCKS)
    expect(tip["bestblockhash"] == mined[-1] and tip["initialblockdownload"] is False)
    report["chain_ms"] = elapsed(start)
    report["evidence"]["chain_created"] = True
    report["stage"] = "mature_inputs"
    check_inputs(rpc, tip)
    report["evidence"]["mature_inputs"] = True
    report["stage"] = "deployments"
    start = time.monotonic()
    check_deployments(rpc("getdeploymentinfo"), tip, report)
    report["activation_ms"] = elapsed(start)
    check_nodes(rpc, tip["blocks"], report)
    require_features(report, shares, valid_nodes)
    report["stage"] = "chain_tip"
    expect(rpc("getbestblockhash") == tip["bestblockhash"])


def run_node(work, report, *, shares=False, valid_nodes=False, exercise=None):
    data = work / "data"
    data.mkdir(mode=0o700)
    env = {"HOME": str(work), "TMPDIR": str(work), "LC_ALL": "C"}
    report["stage"] = "binary_version"
    version = subprocess.run(
        [work / "dashd", "-version"], cwd=work, env=env, timeout=10,
        stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL,
    )
    expect(version.returncode == 0 and version.stdout.splitlines()[0] ==
           f"Dash Core version v{VERSION}".encode())
    report["evidence"]["binary_version"] = True
    report["stage"] = "start"
    with socket.socket() as sock:
        sock.bind((HOST, 0))
        port = sock.getsockname()[1]
    common = ["-regtest", f"-datadir={data}", f"-rpcport={port}"]
    cli = [work / "dash-cli", *common, f"-rpcconnect={HOST}", "-stdin"]

    def rpc(method, *args, timeout=30):
        # dash-cli reads the random cookie from the private data directory.
        # Pass parameters through stdin, including all synthetic identifiers.
        expect(method in RPC_METHODS)
        lines = [str(arg) for arg in args]
        expect(all("\n" not in line and "\r" not in line for line in lines))
        try:
            result = subprocess.run(
                [*cli, method], input="".join(line + "\n" for line in lines).encode(),
                cwd=work, env=env, timeout=timeout, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL,
            )
        except subprocess.TimeoutExpired:
            raise RpcUnavailable from None
        if result.returncode:
            raise RpcUnavailable
        if method in ("getnewaddress", "getbestblockhash", "getblockhash", "sendrawtransaction"):
            return result.stdout.decode("ascii").strip()
        return json.loads(result.stdout, parse_float=Decimal)

    start = time.monotonic()
    process = subprocess.Popen(
        [work / "dashd", *common, *ISOLATION, "-server=1", "-daemon=0", "-printtoconsole=0"],
        cwd=work, env=env, stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL,
        stderr=subprocess.DEVNULL,
    )
    try:
        report["stage"] = "rpc_ready"
        report["rpc_ready_ms"] = wait_ready(rpc, process, start)
        report["evidence"]["rpc_ready"] = True
        bootstrap(rpc, report, shares=shares, valid_nodes=valid_nodes)
        if exercise is not None:
            report["stage"] = "exercise"
            exercise(rpc)
        check_network(rpc, report)
        expect(process.poll() is None)
    finally:
        stage = report["stage"]
        report["stage"] = "shutdown"
        if process.poll() is None:
            process.terminate()
            try:
                process.wait(timeout=30)
            except subprocess.TimeoutExpired:
                process.kill()
                process.wait(timeout=10)
                raise Failure from None
            expect(process.returncode == 0)
        report["stage"] = stage

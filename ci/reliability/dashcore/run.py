"""Run from the target checkout with python3 -I -B and pre-staged local inputs."""

import argparse
import json
import os
from pathlib import Path
import platform
import re
import signal
import subprocess
import sys
import tarfile
import tempfile
import time

sys.path.insert(0, str(Path(__file__).resolve().parent))
import regtest
import release


EXIT = {"PASS": 0, "FAIL": 1, "BLOCKED": 2}


class Parser(argparse.ArgumentParser):
    def error(self, message):
        # Never echo an unrecognized argument or a path into the job log.
        raise release.Blocked


def context(argv, report):
    parser = Parser(add_help=False, allow_abbrev=False)
    parser.add_argument("--assets", required=True, type=Path)
    parser.add_argument("--keyring", required=True, type=Path)
    parser.add_argument("--sha", required=True)
    parser.add_argument("--mode", required=True, choices=("pr", "nightly", "release"))
    parser.add_argument("--require-shares", action="store_true")
    parser.add_argument("--require-valid-nodes", action="store_true")
    args = parser.parse_args(argv)
    release.require(re.fullmatch("[0-9a-f]{40}", args.sha))
    report.update(sha=args.sha, mode=args.mode, stage="platform")
    release.require(platform.machine() == "x86_64" and sys.platform == "linux")
    release.require(platform.freedesktop_os_release().get("ID") == "ubuntu")
    report["stage"] = "target_head"
    head = subprocess.run(
        ["/usr/bin/git", "rev-parse", "--verify", "HEAD"], env={"LC_ALL": "C"},
        stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, timeout=10,
    )
    release.require(head.returncode == 0 and head.stdout.strip() == args.sha.encode())
    return args


def execute(argv, exercise=None):
    start = time.monotonic()
    report = {
        "version": 1, "reference": f"dashd-v{release.VERSION}-linux-x86_64-regtest",
        "sha": None, "mode": None, "stage": "arguments", "infrastructure": "BLOCKED",
        "product": "UNKNOWN", "coverage": "INCOMPLETE", "rpc_ready_ms": None,
        "chain_ms": None, "activation_ms": None, "checks": {}, "evidence": {},
    }
    try:
        args = context(argv, report)
        full = args.mode in ("nightly", "release")
        report["stage"] = "workspace"
        temporary = tempfile.TemporaryDirectory(prefix="core-regtest-")
        try:
            work = Path(temporary.name).resolve()
            release.prepare(args.assets, args.keyring, work, report)
            regtest.run_node(work, report, shares=full or args.require_shares,
                             valid_nodes=full or args.require_valid_nodes, exercise=exercise)
        finally:
            stage = report["stage"]
            report["stage"] = "cleanup"
            report["checks"]["cleaned"] = False
            temporary.cleanup()
            report["checks"]["cleaned"] = True
            report["stage"] = stage
        report["stage"] = "complete"
        report["infrastructure"] = "PASS"
    except (release.Blocked, OSError, subprocess.SubprocessError, tarfile.TarError):
        pass
    except (KeyboardInterrupt, Exception):
        # Only the fixed stage, never RPC payloads, argv, or tracebacks, is public.
        report["infrastructure"] = "FAIL"
    if report["stage"] == "cleanup":
        report["infrastructure"] = "FAIL"
    report["duration_ms"] = regtest.elapsed(start)
    return report


def cancel(signum, frame):
    signal.signal(signum, signal.SIG_IGN)
    raise KeyboardInterrupt


if __name__ == "__main__":
    os.umask(0o077)
    signal.signal(signal.SIGTERM, cancel)
    signal.signal(signal.SIGINT, cancel)
    result = execute(sys.argv[1:])
    print(json.dumps(result, sort_keys=True))
    sys.exit(EXIT[result["infrastructure"]])

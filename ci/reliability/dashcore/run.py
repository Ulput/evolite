"""Run this trusted checkout with python3 -I -S -B, never from a pull request."""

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


EXIT = {"PASS": 0, "FAIL": 1, "BLOCKED": 2}
SOURCE = Path("ci/reliability/dashcore")
MODULES = ("run.py", "admission.py", "release.py", "regtest.py", "observations.py", "blocks.py")
PROBES = ("tests/reliability/differential/core_probe.py", "tests/reliability/special/regtest.py")


def require(condition):
    if not condition:
        raise PermissionError


class Parser(argparse.ArgumentParser):
    def error(self, message):
        # Never echo an unrecognized argument or a path into the job log.
        raise PermissionError


def git(root, *arguments):
    result = subprocess.run(
        ["/usr/bin/git", "--no-replace-objects", "-C", root, *arguments],
        env={"LC_ALL": "C", "GIT_CONFIG_NOSYSTEM": "1", "GIT_NO_LAZY_FETCH": "1"},
        stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, timeout=10,
    )
    require(result.returncode == 0)
    return result.stdout


def check_head(root, expected):
    require(git(root, "rev-parse", "--show-toplevel").rstrip(b"\n") == os.fsencode(root))
    require(git(root, "rev-parse", "--verify", "HEAD").strip() == expected.encode())


def check_revisions(args, report):
    report["stage"] = "trust_revision"
    directory = Path(__file__).resolve().parent
    root = directory.parents[2]
    require(directory == root / SOURCE and root == Path.cwd())
    check_head(root, args.trust_revision)
    # Check bytes against the exact commit, including the launcher. No local
    # packages, native extensions or bytecode may shadow these source files.
    for path in directory.iterdir():
        require(path.is_file() and not path.is_symlink())
        require(path.name in MODULES or path.name == "test_contract.py")
    for filename in MODULES:
        blob = git(root, "cat-file", "blob", f"{args.trust_revision}:{SOURCE}/{filename}")
        require((directory / filename).read_bytes() == blob)
    report["stage"] = "target_head"
    require(args.target_root.is_absolute())
    target = args.target_root.resolve(strict=True)
    require(not target.is_relative_to(root) and not root.is_relative_to(target))
    check_head(target, args.sha)
    if getattr(args, "profile", None):
        for path in (*PROBES, "crates/evolite-chain/src/testdata/shared_dashd.json",
                     "crates/evolite-chain/src/testdata/shared_update.json"):
            src = root / path
            require(src.resolve(strict=True) == src and src.is_file())
            require(src.read_bytes() == git(root, "cat-file", "blob", f"{args.trust_revision}:{path}"))
        for checkout in (root, target):
            require(not git(checkout, "status", "--porcelain", "--untracked-files=all"))
    report["stage"] = "input_isolation"
    for path in (args.assets, args.bundle, args.authorization):
        require(path.is_absolute() and not path.resolve().is_relative_to(target))
    require(not args.authorization.resolve().is_relative_to(root))
    require(not args.authorization.resolve().is_relative_to(args.bundle.resolve()))
    return directory


def context(argv, report):
    parser = Parser(add_help=False, allow_abbrev=False)
    for name in ("assets", "bundle", "authorization", "target-root"):
        parser.add_argument("--" + name, required=True, type=Path)
    parser.add_argument("--sha", required=True)
    parser.add_argument("--trust-revision", required=True)
    parser.add_argument("--run", required=True)
    parser.add_argument("--mode", required=True, choices=("pr", "nightly", "release"))
    parser.add_argument("--require-shares", action="store_true")
    parser.add_argument("--require-valid-nodes", action="store_true")
    parser.add_argument("--profile", choices=("native", "shared"))
    parser.add_argument("--worker", type=Path)
    parser.add_argument("--worker-sha256")
    parser.add_argument("--image")
    args = parser.parse_args(argv)
    if args.profile:
        require(args.worker and args.worker.is_absolute() and args.worker.is_file())
        require(re.fullmatch("[0-9a-f]{64}", args.worker_sha256 or ""))
        require(re.fullmatch("sha256:[0-9a-f]{64}", args.image or ""))
        report.update(profile=args.profile, worker_sha256=args.worker_sha256, groups={})
    for revision in (args.sha, args.trust_revision):
        require(re.fullmatch("[0-9a-f]{40}", revision))
    require(re.fullmatch("[A-Za-z0-9_-]{1,80}", args.run))
    report.update(sha=args.sha, trust_revision=args.trust_revision, run=args.run,
                  mode=args.mode, stage="platform")
    require(platform.machine() == "x86_64" and sys.platform == "linux")
    require(platform.freedesktop_os_release().get("ID") == "ubuntu")
    return args


def trusted_run(args, report):
    directory = check_revisions(args, report)
    report["stage"] = "trusted_imports"
    sys.path.append(str(directory))
    try:
        import admission
        import blocks
        import observations
        import regtest
        import release
    finally:
        sys.path.pop()
    for module in (admission, blocks, observations, release, regtest):
        require(Path(module.__file__).resolve() == directory / (module.__name__ + ".py"))

    full = args.mode in ("nightly", "release")
    report["required"] = {
        "shares": full or args.require_shares,
        "valid_nodes": full or args.require_valid_nodes or args.require_shares,
    }
    report["reference"] = f"dashd-v{release.VERSION}-linux-x86_64-regtest"
    report["stage"] = "workspace"
    temporary = tempfile.TemporaryDirectory(prefix="core-regtest-", dir="/tmp")
    try:
        work = Path(temporary.name)
        decision = admission.prepare(args, work, report)

        def authorize():
            saved_stage = report["stage"]
            admission.current(args, decision, report)
            report["stage"] = saved_stage

        if report.get("profile"):
            suite = observations.Suite(args, report, authorize, PROBES)
            regtest.run_node(work, report, authorize, suite)
        else:
            regtest.run_node(work, report, authorize)
    except (release.Blocked, regtest.RpcUnavailable):
        return
    finally:
        stage = report["stage"]
        report["stage"] = "cleanup"
        report["checks"]["cleaned"] = False
        temporary.cleanup()
        report["checks"]["cleaned"] = True
        report["stage"] = stage

    check_revisions(args, report)
    try:
        admission.current(args, decision, report)
    except release.Blocked:
        return
    if report.get("profile") == "shared":
        # A controlled activation is never evidence for native EHF readiness.
        report["scope"] = "controlled_shared_only"
        report["native_ehf_verified"] = False
        report["stage"] = "controlled_activation"
        if report["groups"].get("shared", {}).get("result") == "PASS":
            report["infrastructure"] = "PASS"
    else:
        regtest.classify(report, **report["required"])
    if report.get("profile"):
        observations.verdict(report)
        report["finalized"] = True


def execute(argv):
    start = time.monotonic()
    report = {
        "version": 2, "reference": None, "sha": None, "trust_revision": None, "run": None,
        "mode": None, "stage": "arguments", "infrastructure": "BLOCKED",
        "product": "UNKNOWN", "coverage": "INCOMPLETE", "rpc_ready_ms": None,
        "chain_ms": None, "activation_ms": None, "checks": {}, "evidence": {},
        "readiness": {"base": "BLOCKED", "valid_nodes": "BLOCKED", "shares": "BLOCKED"},
    }
    try:
        trusted_run(context(argv, report), report)
    except (OSError, subprocess.SubprocessError, tarfile.TarError):
        pass
    except (KeyboardInterrupt, Exception):
        # Only the fixed stage, never RPC payloads, argv, or tracebacks, is public.
        report["infrastructure"] = "FAIL"
    if report["stage"] == "cleanup":
        report["infrastructure"] = "FAIL"
    if "groups" in report and not report.get("finalized"):
        # A revoked grant or a changed checkout invalidates earlier observations.
        report.update(groups={}, finalized=False, evidence={})
    report["duration_ms"] = int((time.monotonic() - start) * 1000)
    return report


def cancel(signum, frame):
    signal.signal(signum, signal.SIG_IGN)
    raise KeyboardInterrupt


if __name__ == "__main__":
    if not (sys.flags.isolated and sys.flags.no_site and sys.dont_write_bytecode):
        sys.exit(EXIT["BLOCKED"])
    os.umask(0o077)
    signal.signal(signal.SIGTERM, cancel)
    signal.signal(signal.SIGINT, cancel)
    result = execute(sys.argv[1:])
    print(json.dumps(result, sort_keys=True))
    sys.exit(EXIT[result["infrastructure"]])

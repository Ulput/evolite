#!/usr/bin/env python3
"""The verdict of the nightly check of dev: GREEN, GREEN-KNOWN or RED.

  python3 ci/nightly-verdict.py --sha SHA --out report.txt [--ci | --no-ci] REPORTS_DIR...

The nightly run is the local full check (check-branch.sh) split over two places: ci.yml already
runs on every push to dev (fmt, clippy with dev-tools and the default one, deny, machete, the
tests on three systems), the nightly jobs run the rest (the class sweeps, the other two clippy,
the demo-only build's command line, the catalogs and the guards). This script reads both:
  - each REPORTS_DIR has steps.tsv («name<TAB>exit code<TAB>seconds<TAB>log») and the logs
    (ci/nightly-step.sh writes them);
  - with --ci, the ci.yml run of the same commit, through the GitHub API (GITHUB_TOKEN,
    GITHUB_REPOSITORY), waited for while it runs.
GREEN-KNOWN: every failure is on ci/known-red.txt (a line not past its date) — the rule of the
local batch verdict; the second half of that rule («red the same way on dev») holds by itself,
this run is dev. A test step that ran no test is red.

The report goes to --out in the format of docs/tasks/checks; the short form to
$GITHUB_STEP_SUMMARY. Exit 0 on GREEN and GREEN-KNOWN, 1 on RED.
"""
import datetime
import json
import os
import pathlib
import re
import subprocess
import sys
import time
import urllib.request

KNOWN = pathlib.Path(__file__).with_name("known-red.txt")
ROOT = pathlib.Path(__file__).resolve().parents[1]
GUARDS = ("internal-doc-refs", "lint-allows", "file-length", "no-todo")
SWEEPS = "tests: class sweeps (ignored)"
CI_WAIT_SECONDS = 90 * 60
CI_POLL_SECONDS = 60

# nextest: «FAIL [   0.156s] ( 3/44) evolite-ui::bin/evolite app::ui_tests::map::a_test»;
# cargo test: «test app::ui_tests::map::a_test ... FAILED».
FAIL_NEXTEST = re.compile(r"\bFAIL \[[^\]]*\]\s+\(\s*\d+/\d+\)\s+\S+\s+(\S+)")
FAIL_CARGO = re.compile(r"\btest (\S+) \.\.\. FAILED")
SUMMARY_NEXTEST = re.compile(
    r"Summary \[ *[0-9]+(?:\.[0-9]+)?s\] +(?P<run>[0-9]+)(?:/(?P<total>[0-9]+))? tests? run: "
    r"(?P<passed>[0-9]+) passed(?: \([0-9]+ (?:slow|flaky|leaky)(?:, [0-9]+ (?:slow|flaky|leaky))*\))?"
    r"(?:, (?P<failed>[0-9]+) failed)?, [0-9]+ skipped"
)
RESULT_CARGO = re.compile(
    r"test result: (ok|FAILED)\. ([0-9]+) passed; ([0-9]+) failed; [0-9]+ ignored"
    r"(?:; [0-9]+ measured; [0-9]+ filtered out(?:; finished in [0-9]+(?:\.[0-9]+)?s)?)?"
)


def known_red():
    """(pattern, bug, until) of every line of the list."""
    out = []
    for line in KNOWN.read_text(encoding="utf-8").splitlines():
        if not line.strip() or line.startswith("#"):
            continue
        parts = line.split("\t")
        if len(parts) >= 3:
            until = datetime.date.fromisoformat(parts[2].strip())
            out.append((parts[0].strip(), parts[1].strip(), until))
    return out


def failed_tests(text):
    names = FAIL_NEXTEST.findall(text) + FAIL_CARGO.findall(text)
    return sorted(set(names))


def counts(text, *, nextest):
    """Each nightly test step runs one nextest selection or one Cargo test binary."""
    summaries = [line.strip() for line in text.splitlines()
                 if line.lstrip().startswith(("Summary [", "test result:"))]
    if len(summaries) != 1:
        return None
    if nextest:
        match = SUMMARY_NEXTEST.fullmatch(summaries[0])
        if not match:
            return None
        run = int(match["run"])
        passed, failed = int(match["passed"]), int(match["failed"] or 0)
        # Skipped tests are outside the selected run. Slow/leaky/flaky are annotations.
        if run != passed + failed or (match["total"] is not None and run != int(match["total"])):
            return None
        return passed, failed
    match = RESULT_CARGO.fullmatch(summaries[0])
    if not match or (match[1] == "ok") != (int(match[3]) == 0):
        return None
    return int(match[2]), int(match[3])


class Step:
    def __init__(self, name, ok, seconds, tests, log_tail, note="", *, invalid=False):
        self.name, self.ok, self.seconds = name, ok, seconds
        self.tests, self.log_tail, self.note = tests, log_tail, note
        self.invalid = invalid


class InvalidReport(ValueError):
    """Only fixed diagnostic strings may be forwarded to the job summary."""


def required_steps(sha):
    """Derive conditional steps from the checked commit, independently of artifacts."""
    head = subprocess.check_output(["git", "rev-parse", "--verify", "HEAD"], cwd=ROOT, text=True).strip()
    if not re.fullmatch(r"[a-f0-9]{40}", sha) or head != sha:
        raise InvalidReport("wrong checkout")
    paths = [f"scripts/{guard}.sh" for guard in GUARDS]
    tracked = subprocess.check_output(
        ["git", "ls-tree", "--name-only", sha, "--", *paths], cwd=ROOT, text=True
    ).splitlines()
    if set(tracked) != {p for p in paths if (ROOT / p).is_file()}:
        raise InvalidReport("incomplete guard checkout")
    return {
        "reports-windows": [
            SWEEPS,
            "clippy: real without the pool",
            "clippy: demo core only",
            "tests: the demo-only build's command line",
        ],
        "reports-linux": [
            "translation keys",
            "duplicate keys in catalogs",
            "ui-tests-for: self-test",
            *(f"guard: {guard}" for guard, path in zip(GUARDS, paths) if path in tracked),
        ],
        "reports-security": [
            "security: cargo-deny (RustSec advisories, licences, sources, bans)",
            "security: cargo-audit (RustSec advisories)",
        ],
    }


def report_steps(directory, names, seen_logs):
    table = directory / "steps.tsv"
    if directory.is_symlink() or table.is_symlink() or not table.is_file():
        raise InvalidReport("missing step table")
    data = table.read_text(encoding="utf-8")
    rows = data.splitlines()
    if not data.endswith("\n") or len(rows) != len(names):
        raise InvalidReport("incomplete step table")
    steps = []
    for index, (line, expected) in enumerate(zip(rows, names), 1):
        name, rc, seconds, log = line.split("\t")
        if name != expected or log != f"{index}.log":
            raise InvalidReport(f"wrong step or log at row {index}")
        if not re.fullmatch(r"0|[1-9][0-9]{0,2}", rc) or int(rc) > 255 or not re.fullmatch(r"[0-9]+", seconds):
            raise InvalidReport(f"invalid step result at row {index}")
        path = directory / log
        if path.is_symlink() or not path.is_file():
            raise InvalidReport(f"missing step log at row {index}")
        info = path.stat()
        identity = (info.st_dev, info.st_ino)
        if identity in seen_logs:
            raise InvalidReport(f"reused step log at row {index}")
        seen_logs.add(identity)
        text = path.read_text(encoding="utf-8", errors="replace")
        if name.startswith("tests:"):
            text = re.sub(r"\x1b\[[0-9;]*m", "", text)
        ok, note = rc == "0", ""
        tests = failed_tests(text) if name.startswith("tests:") or not ok else []
        if name.startswith("tests:"):
            result = counts(text, nextest=name == SWEEPS)
            if not result or sum(result) == 0:
                raise InvalidReport(f"missing test results at row {index}")
            passed, failed = result
            if ok != (failed == 0) or failed != len(tests) or int(rc) >= 126:
                raise InvalidReport(f"inconsistent test results at row {index}")
            note = f"passed {passed} failed {failed}"
        tail = "\n".join(text.splitlines()[-30:])
        steps.append(Step(name, ok, int(seconds), tests, tail, note))
    return steps


def nightly_steps(dirs, sha):
    job = "nightly"
    try:
        jobs = os.environ.get("NIGHTLY_JOBS")
        if (os.environ.get("GITHUB_ACTIONS") == "true" or jobs is not None) and jobs != "success success success":
            raise InvalidReport("missing or unsuccessful nightly jobs")
        plan = required_steps(sha)
        reports = [pathlib.Path(d) for d in dirs]
        if sorted(d.name for d in reports) != sorted(plan):
            raise InvalidReport("wrong job set")
        steps, seen_logs = [], set()
        for directory in reports:
            job = directory.name
            steps.extend(report_steps(directory, plan[job], seen_logs))
        return steps
    except (OSError, ValueError, subprocess.CalledProcessError) as error:
        note = str(error) if isinstance(error, InvalidReport) else "unreadable checkout or step evidence"
        return [Step(job, False, 0, [], "", note, invalid=True)]


def api(path, raw=False):
    req = urllib.request.Request(f"https://api.github.com/repos/{os.environ['GITHUB_REPOSITORY']}{path}")
    req.add_header("Accept", "application/vnd.github+json")
    # Not passed on to the log storage the job logs redirect to.
    req.add_unredirected_header("Authorization", f"Bearer {os.environ['GITHUB_TOKEN']}")
    with urllib.request.urlopen(req, timeout=60) as r:
        body = r.read()
    return body.decode("utf-8", "replace") if raw else json.loads(body)


def ci_steps(sha):
    """The failed steps of the ci.yml run of this commit, with the tests its logs name."""
    waited = 0
    while True:
        runs = api(f"/actions/workflows/ci.yml/runs?head_sha={sha}&per_page=20")["workflow_runs"]
        runs = [r for r in runs if r["event"] in ("push", "workflow_dispatch")]
        if not runs:
            return [Step("ci.yml", False, 0, [], "", f"no run of ci.yml for {sha[:8]}")]
        run = max(runs, key=lambda r: r["created_at"])
        if run["status"] == "completed":
            break
        if waited >= CI_WAIT_SECONDS:
            return [Step("ci.yml", False, waited, [], "", f"still {run['status']} after {waited // 60} min: {run['html_url']}")]
        time.sleep(CI_POLL_SECONDS)
        waited += CI_POLL_SECONDS
    out = []
    for job in api(f"/actions/runs/{run['id']}/jobs?per_page=50")["jobs"]:
        failed = [s["name"] for s in job.get("steps", []) if s.get("conclusion") == "failure"]
        if job["conclusion"] == "success" or (not failed and job["conclusion"] in ("skipped", "neutral")):
            out.append(Step(f"ci {job['name']}", True, 0, [], "", run["html_url"]))
            continue
        try:
            log = api(f"/actions/jobs/{job['id']}/logs", raw=True)
        except Exception as e:  # the log may be gone; the step's name still says what failed
            log = f"(log not read: {e})"
        tests = failed_tests(log)
        tail = "\n".join(l for l in log.splitlines() if "FAIL" in l or "error" in l.lower())[-4000:]
        for i, name in enumerate(failed or [job["conclusion"]]):
            # The job's failed tests go with its first failed step: the log is one for the job.
            out.append(Step(f"ci {job['name']}: {name}", False, 0, tests if i == 0 else [], tail, job["html_url"]))
    return out


def verdict(steps):
    if not steps:
        return "RED", ["no nightly steps"], []
    today = datetime.date.today()
    lines = known_red()
    live = [l for l in lines if l[2] >= today]
    notes = [f"known-red line {p!r} ({b}) is past {u}: remove it or extend it with the customer" for p, b, u in lines if u < today]

    def bug_of(name):
        return next((b for p, b, _ in live if p in name), None)

    unexplained, used = [], set()
    for s in steps:
        if s.invalid:
            unexplained.append(f"{s.name}: {s.note}")
            continue
        if s.ok:
            continue
        for name in s.tests or [s.name]:
            bug = bug_of(name)
            if bug:
                used.add(bug)
            else:
                unexplained.append(f"{s.name}: {name}" if s.tests else f"{s.name} ({s.note or 'failed'})")
    if unexplained:
        return "RED", unexplained, notes
    if used:
        return "GREEN-KNOWN", [f"known red: {', '.join(sorted(used))}"], notes
    return "GREEN", [], notes


def main(argv):
    if not argv or argv[0] in ("-h", "--help") or "--sha" not in argv or "--out" not in argv:
        print(__doc__)
        return 2
    sha = argv[argv.index("--sha") + 1]
    out = pathlib.Path(argv[argv.index("--out") + 1])
    dirs = [a for i, a in enumerate(argv) if not a.startswith("--") and argv[i - 1] not in ("--sha", "--out")]
    steps = nightly_steps(dirs, sha)
    if not any(s.invalid for s in steps):
        if "--ci" in argv:
            steps += ci_steps(sha)
        else:
            steps.append(Step("ci.yml", True, 0, [], "", "not read (--no-ci)"))
    result, why, notes = verdict(steps)

    report = [f"nightly check of {sha}", f"date: {datetime.datetime.now(datetime.timezone.utc):%Y-%m-%d %H:%M} UTC", ""]
    for s in steps:
        if not s.ok:
            report += [f"== {s.name}", s.note, *[f"  FAILED: {t}" for t in s.tests], s.log_tail, ""]
    report.append("== summary")
    for s in steps:
        state = "ok" if s.ok else "FAILED"
        report.append(f"{s.name:<46} {state}  {s.note}  {s.seconds} s".rstrip())
    report += ["", *notes, *why, f"RESULT: {result}"]
    out.write_text("\n".join(report) + "\n", encoding="utf-8")
    print("\n".join(report[-(len(steps) + len(notes) + len(why) + 3):]))

    summary = os.environ.get("GITHUB_STEP_SUMMARY")
    if summary:
        md = [f"## Nightly check of `{sha[:8]}`: **{result}**", ""]
        md += [f"- {w}" for w in why] + [f"- note: {n}" for n in notes]
        md += ["", "| step | result |", "|---|---|"]
        md += [f"| {s.name} | {'ok' if s.ok else 'FAILED'} {s.note} |" for s in steps]
        with open(summary, "a", encoding="utf-8") as f:
            f.write("\n".join(md) + "\n")
    return 0 if result.startswith("GREEN") else 1


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))

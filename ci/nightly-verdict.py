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
import sys
import time
import urllib.request

KNOWN = pathlib.Path(__file__).with_name("known-red.txt")
CI_WAIT_SECONDS = 90 * 60
CI_POLL_SECONDS = 60

# nextest: «FAIL [   0.156s] ( 3/44) evolite-ui::bin/evolite app::ui_tests::map::a_test»;
# cargo test: «test app::ui_tests::map::a_test ... FAILED».
FAIL_NEXTEST = re.compile(r"\bFAIL \[[^\]]*\]\s+\(\s*\d+/\d+\)\s+\S+\s+(\S+)")
FAIL_CARGO = re.compile(r"\btest (\S+) \.\.\. FAILED")
SUMMARY_NEXTEST = re.compile(r"Summary \[[^\]]*\]\s+(\d+)(?:/\d+)? tests? run: (\d+) passed(?: \([^)]*\))?(?:, (\d+) failed)?")
RESULT_CARGO = re.compile(r"test result: \w+\. (\d+) passed; (\d+) failed; (\d+) ignored")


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


def counts(text):
    """(passed, failed) the step's test runner reported, or None when it ran no tests."""
    m = None
    for m in SUMMARY_NEXTEST.finditer(text):
        pass
    if m:
        return int(m.group(2)), int(m.group(3) or 0)
    results = RESULT_CARGO.findall(text)
    if results:
        return sum(int(r[0]) for r in results), sum(int(r[1]) for r in results)
    return None


class Step:
    def __init__(self, name, ok, seconds, tests, log_tail, note=""):
        self.name, self.ok, self.seconds = name, ok, seconds
        self.tests, self.log_tail, self.note = tests, log_tail, note


def nightly_steps(dirs):
    steps = []
    for d in dirs:
        d = pathlib.Path(d)
        table = d / "steps.tsv"
        if not table.exists():
            steps.append(Step(f"nightly: {d.name}", False, 0, [], "", "no steps.tsv: the job did not run"))
            continue
        for line in table.read_text(encoding="utf-8").splitlines():
            name, rc, seconds, log = line.split("\t")
            text = (d / log).read_text(encoding="utf-8", errors="replace")
            ok, note = rc == "0", ""
            c = counts(text)
            if c is not None:
                note = f"passed {c[0]} failed {c[1]}"
            if name.startswith("tests:") and (c is None or c[0] + c[1] == 0):
                ok, note = False, "0 tests"
            tail = "\n".join(text.splitlines()[-30:])
            steps.append(Step(name, ok, int(seconds), failed_tests(text) if not ok else [], tail, note))
    return steps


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
    today = datetime.date.today()
    lines = known_red()
    live = [l for l in lines if l[2] >= today]
    notes = [f"known-red line {p!r} ({b}) is past {u}: remove it or extend it with the customer" for p, b, u in lines if u < today]

    def bug_of(name):
        return next((b for p, b, _ in live if p in name), None)

    unexplained, used = [], set()
    for s in steps:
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
    steps = nightly_steps(dirs)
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

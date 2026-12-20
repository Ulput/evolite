"""Offline regression tests for the nightly report and its shell recorder."""

import contextlib
import datetime
import importlib.util
import io
import os
from pathlib import Path
import subprocess
import tempfile
import unittest
from unittest.mock import patch


HERE = Path(__file__).resolve().parent
SPEC = importlib.util.spec_from_file_location("nightly", HERE / "nightly-verdict.py")
nightly = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(nightly)
SHA = "a" * 40
JOBS = {
    "windows": [
        "tests: class sweeps (ignored)",
        "clippy: real without the pool",
        "clippy: demo core only",
        "tests: the demo-only build's command line",
    ],
    "linux": [
        "translation keys",
        "duplicate keys in catalogs",
        "ui-tests-for: self-test",
        "guard: internal-doc-refs",
    ],
    "security": [
        "security: cargo-deny (RustSec advisories, licences, sources, bans)",
        "security: cargo-audit (RustSec advisories)",
    ],
}
PASS = "test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out\n"
KNOWN = "test fixture::known ... FAILED\ntest result: FAILED. 0 passed; 1 failed; 0 ignored\n"


class Nightly(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name)
        self.out = self.root / "result.txt"
        self.reports = {job: self.root / f"reports-{job}" for job in JOBS}
        self.guards = ["scripts/internal-doc-refs.sh"]
        (self.root / "scripts").mkdir()
        (self.root / self.guards[0]).touch()
        self.head = SHA
        self.write_reports()
        patches = [
            patch.object(nightly, "ROOT", self.root),
            patch.object(nightly.subprocess, "check_output", side_effect=self.git),
            patch.object(nightly, "known_red", return_value=[("fixture::known", "fixture", datetime.date.max)]),
            patch.object(nightly, "ci_steps", return_value=[nightly.Step("ci", True, 0, [], "")]),
            patch.dict(os.environ, GITHUB_ACTIONS="true", NIGHTLY_JOBS="success success success",
                       GITHUB_STEP_SUMMARY=str(self.root / "summary.md")),
        ]
        for item in patches:
            item.start()
            self.addCleanup(item.stop)

    def git(self, args, **kwargs):
        self.assertEqual(kwargs["cwd"], self.root)
        if args == ["git", "rev-parse", "--verify", "HEAD"]:
            return self.head + "\n"
        self.assertEqual(args[:5], ["git", "ls-tree", "--name-only", SHA, "--"])
        self.assertTrue(set(self.guards).issubset(args[5:]))
        return "".join(path + "\n" for path in self.guards)

    def table(self, job):
        return self.reports[job] / "steps.tsv"

    def write_reports(self):
        for job, names in JOBS.items():
            directory = self.reports[job]
            directory.mkdir(exist_ok=True)
            rows = []
            for i, name in enumerate(names, 1):
                text = PASS if name.startswith("tests:") else "ok\n"
                if job == "windows" and i == 1:
                    text = "Summary [ 1.000s] 1 test run: 1 passed, 0 skipped\n"
                (directory / f"{i}.log").write_text(text, encoding="utf-8")
                rows.append(f"{name}\t0\t1\t{i}.log\n")
            self.table(job).write_text("".join(rows), encoding="utf-8")

    def expect(self, result, flag="--ci", jobs=None):
        dirs = self.reports.values() if jobs is None else jobs
        args = ["--sha", SHA, "--out", str(self.out), flag, *map(str, dirs)]
        with contextlib.redirect_stdout(io.StringIO()):
            code = nightly.main(args)
        self.assertEqual(code, 1 if result == "RED" else 0)
        self.assertEqual(self.out.read_text(encoding="utf-8").splitlines()[-1], f"RESULT: {result}")

    def test_complete_reports(self):
        self.expect("GREEN")
        self.expect("GREEN", "--no-ci")

    def test_all_tables_empty(self):
        self.assertEqual(nightly.verdict([])[0], "RED")
        for job in JOBS:
            self.table(job).write_bytes(b"")
        self.expect("RED", "--no-ci")
        self.expect("RED")

    def test_one_empty_table(self):
        self.table("security").write_bytes(b"")
        self.expect("RED")

    def test_missing_required_row_and_clean_repeat(self):
        self.expect("GREEN")
        table = self.table("windows")
        clean = table.read_bytes()
        table.write_bytes(b"".join(clean.splitlines(keepends=True)[:-1]))
        self.expect("RED")
        table.write_bytes(clean)
        self.expect("GREEN")

    def test_duplicate_replaces_required_step(self):
        table = self.table("windows")
        data = table.read_text(encoding="utf-8")
        table.write_text(data.replace(JOBS["windows"][2], JOBS["windows"][1]), encoding="utf-8")
        self.expect("RED")

    def test_missing_report(self):
        self.expect("RED", jobs=list(self.reports.values())[:-1])
        self.table("linux").unlink()
        self.expect("RED")

    def test_failed_recording_fails_job_even_if_table_looks_complete(self):
        directory = self.root / "recording"
        directory.mkdir()
        (directory / "steps.tsv").mkdir()
        recorded = self.record(directory)
        self.assertNotEqual(recorded.returncode, 0)
        self.assertEqual((directory / "1.log").read_text(encoding="utf-8"), "ran\n")
        os.environ["NIGHTLY_JOBS"] = "success failure success"
        self.expect("RED")

    def record(self, directory):
        return subprocess.run(
            ["bash", "nightly-step.sh", "fixture", "bash", "-c", "echo ran; exit 7"],
            cwd=HERE, env={**os.environ, "NIGHTLY_REPORTS": directory.as_posix()},
            capture_output=True, timeout=10, check=False,
        )

    def test_recorded_command_failure_is_left_to_verdict(self):
        directory = self.root / "recording"
        self.assertEqual(self.record(directory).returncode, 0)
        row = (directory / "steps.tsv").read_text(encoding="utf-8")
        self.assertRegex(row, r"^fixture\t7\t[0-9]+\t1\.log\n$")

    def test_known_failure_requires_complete_evidence(self):
        table = self.table("windows")
        data = table.read_text(encoding="utf-8").replace("\t0\t1\t4.log", "\t101\t1\t4.log")
        table.write_text(data, encoding="utf-8")
        (self.reports["windows"] / "4.log").write_text(KNOWN, encoding="utf-8")
        self.expect("GREEN-KNOWN")
        with patch.object(nightly, "known_red", return_value=[("", "all", datetime.date.max)]):
            self.table("linux").write_bytes(b"")
            self.expect("RED")
        self.write_reports()
        self.expect("GREEN")

    def test_known_nextest_failure_cannot_mask_another_failure(self):
        table = self.table("windows")
        data = table.read_text(encoding="utf-8").replace("\t0\t1\t1.log", "\t100\t1\t1.log")
        table.write_text(data, encoding="utf-8")
        log = self.reports["windows"] / "1.log"
        failed = "FAIL [ 0.001s] (1/1) fixture fixture::known\n"
        summary = "Summary [ 1.000s] 1 test run: 0 passed, 1 failed, 0 skipped\n"
        log.write_text(failed + summary, encoding="utf-8")
        self.expect("GREEN-KNOWN")
        log.write_text(failed + summary.replace("1 test run", "2 tests run").replace("1 failed", "2 failed"),
                       encoding="utf-8")
        self.expect("RED")

    def test_partial_or_contradictory_nextest_summary(self):
        log = self.reports["windows"] / "1.log"
        clean = log.read_bytes()
        self.expect("GREEN")
        for outcome in (
            "1/2 tests run: 1 passed, 0 skipped",
            "2 tests run: 1 passed, 0 skipped",
            "1 test run: 2 passed, 0 skipped",
            "2/1 tests run: 2 passed, 0 skipped",
            "0 tests run: 0 passed, 3 skipped",
            "1 test run: 1 passed, 0 skipped, 1 failed",
        ):
            with self.subTest(outcome=outcome):
                log.write_text(f"Summary [ 1.000s] {outcome}\n", encoding="utf-8")
                self.expect("RED", "--no-ci")
        log.write_bytes(clean)
        self.expect("GREEN")

    def test_truncated_ambiguous_or_wrong_runner_output(self):
        log = self.reports["windows"] / "1.log"
        complete = log.read_text(encoding="utf-8")
        for output in ("", "PASS [ 0.003s] (1/1) fixture fixture::case\n", PASS,
                       "Summary [ 1.000s] 1 test run: 1 passed, ", complete * 2,
                       complete + "Summary [ 1.000s] 2 tests run:"):
            with self.subTest(output=output):
                log.write_text(output, encoding="utf-8")
                self.expect("RED")

    def test_nextest_annotations_and_filtered_tests_are_not_extra_runs(self):
        log = self.reports["windows"] / "1.log"
        for summary in (
            "     Summary [ 12.345s] 3 tests run: 3 passed (3 slow), 42 skipped",
            "Summary [1000.000s] 5/5 tests run: 5 passed (3 slow, 1 leaky), 7 skipped",
            "\x1b[32mSummary\x1b[0m [ 1.000s] 1 test run: 1 passed (1 flaky), 0 skipped",
        ):
            with self.subTest(summary=summary):
                log.write_text(summary + "\n", encoding="utf-8")
                self.expect("GREEN")

    def test_cargo_status_must_agree_with_counts_and_exit(self):
        log = self.reports["windows"] / "4.log"
        clean = "test result: ok. 2 passed; 0 failed; 0 ignored; 0 measured; 17 filtered out; finished in 0.01s\n"
        for output in (clean.replace("ok.", "FAILED."), clean.replace("0 failed", "1 failed"),
                       clean.replace("ok.", "unknown."), clean + clean, "test result: ok. 2 passed;"):
            with self.subTest(output=output):
                log.write_text(output, encoding="utf-8")
                self.expect("RED")
        log.write_text(clean, encoding="utf-8")
        self.expect("GREEN")

    def test_partial_nextest_is_never_a_known_failure(self):
        table = self.table("windows")
        data = table.read_text(encoding="utf-8").replace("\t0\t1\t1.log", "\t100\t1\t1.log")
        table.write_text(data, encoding="utf-8")
        log = self.reports["windows"] / "1.log"
        failed = "FAIL [ 0.001s] (2/2) fixture fixture::known\n"
        summary = "Summary [ 1.000s] 2 tests run: 1 passed (1 slow), 1 failed, 80 skipped\n"
        log.write_text(failed + summary, encoding="utf-8")
        self.expect("GREEN-KNOWN")
        log.write_text(failed + summary.replace("2 tests run", "2/3 tests run"), encoding="utf-8")
        self.expect("RED")
        log.write_text(failed + summary, encoding="utf-8")
        self.expect("GREEN-KNOWN")

    def test_no_ci_cannot_replace_missing_step(self):
        table = self.table("security")
        table.write_bytes(table.read_bytes().splitlines(keepends=True)[0])
        self.expect("RED", "--no-ci")

    def test_wrong_job_or_duplicate_directory(self):
        self.expect("RED", jobs=[self.reports["linux"], self.reports["linux"], self.reports["windows"]])
        table = self.table("linux")
        data = table.read_text(encoding="utf-8")
        table.write_text(data.replace(JOBS["linux"][0], JOBS["security"][0]), encoding="utf-8")
        self.expect("RED")

    def test_missing_reused_or_malformed_log(self):
        table = self.table("security")
        data = table.read_text(encoding="utf-8")
        for log in ("1.log", "../reports-linux/2.log", "wrong.log"):
            with self.subTest(log=log):
                table.write_text(data.replace("2.log", log), encoding="utf-8")
                self.expect("RED")
        table.write_text(data, encoding="utf-8")
        (self.reports["security"] / "2.log").unlink()
        self.expect("RED")

    def test_different_names_cannot_reuse_one_file(self):
        log = self.reports["security"] / "2.log"
        log.unlink()
        os.link(self.reports["linux"] / "1.log", log)
        self.expect("RED")

    def test_corrupt_rows_and_test_summary(self):
        table = self.table("linux")
        data = table.read_bytes()
        for bad in (data.rstrip(), data + b"\n", data.replace(b"\t0\t", b"\tx\t"), b"\xff"):
            with self.subTest(data=bad):
                table.write_bytes(bad)
                self.expect("RED")
        table.write_bytes(data)
        for summary in ("", PASS.replace("1 passed", "0 passed"), KNOWN):
            (self.reports["windows"] / "4.log").write_text(summary, encoding="utf-8")
            self.expect("RED")

    def test_wrong_head_or_incomplete_guard_checkout(self):
        self.head = "b" * 40
        self.expect("RED")
        self.head = SHA
        self.guards.append("scripts/no-todo.sh")
        self.expect("RED")
        (self.root / self.guards[-1]).touch()
        self.expect("RED")
        with self.table("linux").open("a", encoding="utf-8") as table:
            table.write("guard: no-todo\t0\t1\t5.log\n")
        (self.reports["linux"] / "5.log").write_text("ok\n", encoding="utf-8")
        self.expect("GREEN")

    def test_job_status_required_in_actions(self):
        for status in ("skipped success success", "success success cancelled", ""):
            os.environ["NIGHTLY_JOBS"] = status
            self.expect("RED")
        del os.environ["NIGHTLY_JOBS"]
        self.expect("RED")


if __name__ == "__main__":
    unittest.main()

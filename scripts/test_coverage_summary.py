"""Regression tests for scripts/coverage-summary.py."""

import contextlib
import importlib.util
import io
import json
from pathlib import Path
import tempfile
import unittest

SCRIPT = Path(__file__).with_name("coverage-summary.py")
SPEC = importlib.util.spec_from_file_location("coverage_summary", SCRIPT)
coverage_summary = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(coverage_summary)


def file_entry(name, lines, functions=(0, 1)):
    return {
        "filename": name,
        "summary": {
            "lines": {"covered": lines[0], "count": lines[1]},
            "functions": {"covered": functions[0], "count": functions[1]},
        },
    }


class CoverageSummaryTests(unittest.TestCase):
    def run_summary(self, data, *args):
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / "coverage.json"
            path.write_text(json.dumps(data), encoding="utf-8")
            out = io.StringIO()
            with contextlib.redirect_stdout(out):
                code = coverage_summary.main(
                    ["coverage-summary.py", str(path), *args]
                )
        return code, out.getvalue()

    def test_paths_are_normalized_before_merge_and_crate_lookup(self):
        normalized = coverage_summary.normalize_path(
            r"crates\evolite-setup\src\..\..\evolite-ui-kit\src\a11y.rs"
        )
        self.assertEqual(normalized, "crates/evolite-ui-kit/src/a11y.rs")
        self.assertEqual(coverage_summary.crate_of(normalized), "evolite-ui-kit")
        windows = coverage_summary.normalize_path(
            r"C:\work\repo\crates\evolite-setup\src\..\..\evolite-ui\src\private_dir.rs"
        )
        self.assertEqual(
            windows, "C:/work/repo/crates/evolite-ui/src/private_dir.rs"
        )
        self.assertEqual(coverage_summary.crate_of(windows), "evolite-ui")
        self.assertEqual(
            coverage_summary.crate_of(
                coverage_summary.normalize_path("crates/./evolite-core//src/./lib.rs")
            ),
            "evolite-core",
        )
        self.assertIsNone(
            coverage_summary.crate_of(
                coverage_summary.normalize_path(r"vendor\rust-dashcore\src\lib.rs")
            )
        )

    def test_duplicate_spellings_and_exports_merge_without_double_counting(self):
        data = {
            "data": [
                {
                    "files": [
                        file_entry(
                            r"crates\evolite-setup\src\main.rs", (1, 2), (0, 1)
                        ),
                        file_entry(
                            r"C:\work\repo\crates\evolite-setup\src\..\..\evolite-ui-kit\src\a11y.rs",
                            (4, 10),
                            (1, 2),
                        ),
                        file_entry(
                            r"C:\work\repo\crates\evolite-ui-kit\src\a11y.rs",
                            (7, 10),
                            (2, 2),
                        ),
                        file_entry(
                            r"C:\work\repo\crates\evolite-core\src\big.rs",
                            (30, 60),
                            (1, 1),
                        ),
                        file_entry(
                            r"C:\work\repo\crates\evolite-setup\src\..\..\evolite-ui\src\private_dir.rs",
                            (1, 4),
                        ),
                        file_entry(
                            r"C:\work\repo\vendor\rust-dashcore\src\lib.rs",
                            (100, 100),
                        ),
                    ]
                },
                {
                    "files": [
                        file_entry(
                            r"C:\work\repo\crates\evolite-ui\src\private_dir.rs",
                            (3, 4),
                            (1, 1),
                        ),
                        file_entry(
                            r"C:\work\repo\crates\evolite-core\src\..\src\big.rs",
                            (31, 60),
                            (1, 1),
                        ),
                        file_entry(
                            r"C:\work\repo\crates\evolite-ui-kit\src/a11y.rs",
                            (5, 10),
                            (2, 2),
                        ),
                    ]
                },
            ]
        }
        code, out = self.run_summary(data, "--modules", "5")
        self.assertEqual(code, 0)
        rows = {
            line.split(" lines ", 1)[0].strip(): line.split(" lines ", 1)[1]
            for line in out.splitlines()
            if " lines " in line
        }
        self.assertEqual(set(rows), {"evolite-setup", "evolite-ui-kit", "evolite-ui", "evolite-core"})
        self.assertTrue(rows["evolite-setup"].startswith("50.0 % (1/2)"))
        self.assertTrue(rows["evolite-ui-kit"].startswith("70.0 % (7/10)"))
        self.assertTrue(rows["evolite-ui-kit"].endswith("functions 100.0 % (2/2)"))
        self.assertTrue(rows["evolite-ui"].startswith("75.0 % (3/4)"))
        self.assertTrue(rows["evolite-core"].startswith("51.7 % (31/60)"))
        self.assertNotIn("11/20", out)
        self.assertIn("- crates/evolite-core/src/big.rs: 51.7 % (31/60)", out)
        self.assertNotIn("rust-dashcore", out)
        self.assertNotIn("C:", out)

        code, markdown = self.run_summary(data, "--markdown")
        self.assertEqual(code, 0)
        self.assertIn("| evolite-ui-kit | 70.0 % (7/10) | 100.0 % (2/2) |", markdown)

    def test_modules_argument_errors_are_reported(self):
        for bad in (["--modules"], ["--modules", "many"], ["--modules", "-1"]):
            with self.subTest(bad=bad):
                err = io.StringIO()
                with contextlib.redirect_stderr(err):
                    code = coverage_summary.main(["coverage-summary.py", "x.json", *bad])
                self.assertEqual(code, 2)
                self.assertIn("--modules", err.getvalue())


if __name__ == "__main__":
    unittest.main()

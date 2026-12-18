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


def function_entry(name, filename, regions, count=1):
    return {
        "name": name,
        "filenames": [filename],
        "regions": regions,
        "count": count,
    }


def region(start_line, end_line, count, kind=0, file_id=0):
    return [start_line, 1, end_line, 1, count, file_id, 0, kind]


def production_data(files, functions=()):
    return {"data": [{"files": files, "functions": list(functions)}]}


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

    def run_production(self, data, root, *args):
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / "coverage.json"
            path.write_text(json.dumps(data), encoding="utf-8")
            out = io.StringIO()
            err = io.StringIO()
            with contextlib.redirect_stdout(out), contextlib.redirect_stderr(err):
                code = coverage_summary.main(
                    [
                        "coverage-summary.py",
                        str(path),
                        "--production",
                        "--source-root",
                        str(root),
                        "--sha",
                        "abc123",
                        *args,
                    ]
                )
        return code, out.getvalue(), err.getvalue()

    def write_source(self, root, rel, lines):
        path = Path(root) / rel
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text("\n".join(lines) + "\n", encoding="utf-8")

    def test_production_view_excludes_inline_test_modules_and_lists_ignored(self):
        source = [
            "pub fn production() {",                # 1
            '    let _ = "brace } inside string";', # 2
            "}",                                    # 3
            "",                                     # 4
            "#[cfg(test)]",                         # 5
            "mod tests {",                          # 6
            "    #[test]",                          # 7
            "    fn unit() {",                      # 8
            "        assert!(true);",               # 9
            "    }",                                # 10
            "",                                     # 11
            '    #[ignore = "live: reads testnet"]',# 12
            "    fn live_case() {",                 # 13
            "        assert!(true);",               # 14
            "    }",                                # 15
            "}",                                    # 16
            "",                                     # 17
            "pub fn after_tests() {",               # 18
            "    1;",                               # 19
            "}",                                    # 20
            "",                                     # 21
            '#[cfg(all(test, feature = "real"))]',  # 22
            "mod real_tests {",                     # 23
            "    fn live_only() {",                 # 24
            "        let _ = 1;",                   # 25
            "    }",                                # 26
            "}",                                    # 27
            "",                                     # 29
            '#[cfg(any(test, feature = "dev-tools"))]', # 29
            "pub fn shared_with_prod() {",           # 30
            "    2;",                               # 31
            "}",                                    # 32
            "",                                     # 33
            "#[cfg(not(test))]",                    # 34
            "pub fn only_prod() {",                 # 35
            "    3;",                               # 36
            "}",                                    # 37
        ]
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            rel = "crates/evolite-api/src/address.rs"
            self.write_source(root, rel, source)
            filename = str(root / rel)
            data = production_data(
                [file_entry(filename, (6, 8), (3, 4))],
                [
                    function_entry("production", filename, [region(1, 2, 2)], 2),
                    function_entry("unit", filename, [region(8, 9, 1)], 1),
                    function_entry("live_case", filename, [region(13, 14, 0)], 0),
                    function_entry("after_tests", filename, [region(18, 19, 0)], 0),
                    function_entry("live_only", filename, [region(24, 25, 0)], 0),
                    function_entry("shared_with_prod", filename, [region(30, 31, 1)], 1),
                    function_entry("only_prod", filename, [region(35, 36, 1)], 1),
                ],
            )
            code, out, err = self.run_production(data, root)
        self.assertEqual(code, 0, err)
        self.assertIn("SHA: abc123", out)
        self.assertIn("Artifact:", out)
        self.assertIn("Ignored tests: 1", out)
        self.assertIn("evolite-api        lines 75.0 % (6/8)", out)
        self.assertIn("functions 75.0 % (3/4)", out)
        self.assertIn(
            "- crates/evolite-api/src/address.rs:12 fn live_case (live: reads testnet)",
            out,
        )
        self.assertIn(
            "- crates/evolite-api/src/address.rs:5-16 #[cfg(test)] mod tests",
            out,
        )
        self.assertIn(
            '- crates/evolite-api/src/address.rs:22-27 #[cfg(all(test, feature = "real"))] mod real_tests',
            out,
        )
        self.assertNotIn("mod real_tests {", out)

    def test_production_view_ignores_cfg_test_on_fields_and_statements(self):
        source = [
            "pub struct State {",                # 1
            "    pub kept: u32,",                # 2
            "    #[cfg(test)]",                  # 3
            "    pub test_only: u32,",           # 4
            "}",                                 # 5
            "pub fn first(flag: bool) {",        # 6
            "    #[cfg(test)]",                  # 7
            "    let _test_value = 1;",          # 8
            "    if flag {",                     # 9
            "        #[cfg(test)]",              # 10
            "        let _ = 2;",                # 11
            "    }",                             # 12
            "    3;",                            # 13
            "}",                                 # 14
            "pub fn second() {",                 # 15
            "    4;",                            # 16
            "}",                                 # 17
            "#[cfg(test)]",                      # 18
            "fn test_only_helper() {}",          # 19
        ]
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            rel = "crates/evolite-api/src/state.rs"
            self.write_source(root, rel, source)
            filename = str(root / rel)
            data = production_data(
                [file_entry(filename, (11, 11), (2, 2))],
                [
                    function_entry("first", filename, [region(6, 14, 1)], 1),
                    function_entry("second", filename, [region(15, 16, 1)], 1),
                    function_entry("helper", filename, [region(19, 19, 0)], 0),
                ],
            )
            code, out, err = self.run_production(data, root)
        self.assertEqual(code, 0, err)
        self.assertIn("evolite-api        lines 100.0 % (11/11)", out)
        self.assertIn("functions 100.0 % (2/2)", out)
        self.assertIn("Excluded: 1 inline test ranges", out)
        self.assertIn("- crates/evolite-api/src/state.rs:18-19 #[cfg(test)] fn", out)

    def test_production_view_excludes_test_only_module_files_and_supports_markdown(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            self.write_source(
                root,
                "crates/evolite-core/src/sub.rs",
                ["pub fn kept() {", "    let _ = 1;", "}", "#[cfg(test)]", "mod tests;"],
            )
            self.write_source(
                root,
                "crates/evolite-core/src/sub/tests.rs",
                ["fn covered_test() {", "    assert!(true);", "}"],
            )
            self.write_source(
                root,
                "crates/evolite-chain/src/chain.rs",
                [
                    "#[cfg(test)]",
                    '#[path = "chain_tests.rs"]',
                    "mod tests;",
                    "pub fn chain_kept() {",
                    "    let _ = 2;",
                    "}",
                ],
            )
            self.write_source(
                root,
                "crates/evolite-chain/src/chain_tests.rs",
                ["fn not_production() {", "    assert!(true);", "}"],
            )
            core_file = str(root / "crates/evolite-core/src/sub.rs")
            core_tests = str(root / "crates/evolite-core/src/sub/tests.rs")
            chain_file = str(root / "crates/evolite-chain/src/chain.rs")
            chain_tests = str(root / "crates/evolite-chain/src/chain_tests.rs")
            data = production_data(
                [
                    file_entry(core_file, (2, 2), (1, 1)),
                    file_entry(core_tests, (1, 1), (1, 1)),
                    file_entry(chain_file, (2, 2), (1, 1)),
                    file_entry(chain_tests, (1, 1), (1, 1)),
                ],
                [
                    function_entry("kept", core_file, [region(1, 2, 1)], 1),
                    function_entry("covered_test", core_tests, [region(1, 1, 1)], 1),
                    function_entry("chain_kept", chain_file, [region(4, 5, 1)], 1),
                    function_entry("not_production", chain_tests, [region(1, 1, 1)], 1),
                ],
            )
            code, out, err = self.run_production(data, root, "--markdown", "--modules", "5")
        self.assertEqual(code, 0, err)
        self.assertIn("| evolite-core | 100.0 % (2/2) | 100.0 % (1/1) |", out)
        self.assertIn("| evolite-chain | 100.0 % (2/2) | 100.0 % (1/1) |", out)
        self.assertIn(
            "- crates/evolite-core/src/sub/tests.rs: whole file (test-only module file)",
            out,
        )
        self.assertIn(
            "- crates/evolite-chain/src/chain_tests.rs: whole file (test-only module file)",
            out,
        )
        self.assertIn("Least covered files of the core and the chain", out)

    def test_production_view_errors_for_missing_source_and_missing_functions(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            (root / "crates").mkdir()
            missing = str(root / "crates/evolite-api/src/missing.rs")
            data = production_data(
                [file_entry(missing, (1, 1), (1, 1))],
                [function_entry("f", missing, [region(1, 1, 1)], 1)],
            )
            code, out, err = self.run_production(data, root)
        self.assertEqual(code, 2)
        self.assertEqual(out, "")
        self.assertIn("not found under", err)

        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            rel = "crates/evolite-api/src/a.rs"
            self.write_source(root, rel, ["pub fn f() {}", "1;"])
            filename = str(root / rel)
            data = {"data": [{"files": [file_entry(filename, (1, 1), (1, 1))]}]}
            code, out, err = self.run_production(data, root)
        self.assertEqual(code, 2)
        self.assertIn("no functions/regions", err)

        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            (root / "crates").mkdir()
            data = production_data([], [])
            code, out, err = self.run_production(data, root)
        self.assertEqual(code, 0, err)
        self.assertIn("Production-only coverage", out)
        self.assertIn("Excluded: 0 inline test ranges, 0 test-only module files", out)

        code, out, err = self.run_production(production_data([], []), root / "nope")
        self.assertEqual(code, 2)
        self.assertIn("has no crates directory", err)

    def test_production_argument_errors_are_reported(self):
        for bad in (["--source-root"], ["--sha"]):
            with self.subTest(bad=bad):
                err = io.StringIO()
                with contextlib.redirect_stderr(err):
                    code = coverage_summary.main(
                        ["coverage-summary.py", "x.json", "--production", *bad]
                    )
                self.assertEqual(code, 2)
                self.assertIn(bad[0], err.getvalue())

    def test_ci_coverage_job_and_docs_cover_production_view(self):
        root = Path(__file__).resolve().parent.parent
        ci = (root / ".github/workflows/ci.yml").read_text(encoding="utf-8")
        self.assertIn("  coverage:", ci)
        section = ci.split("  coverage:", 1)[1].split("\n  workflows:", 1)[0]
        self.assertIn("scripts/test_coverage_summary.py", section)
        self.assertIn("scripts/coverage-summary.py coverage.json --modules 20", section)
        self.assertIn("--production", section)
        self.assertIn("coverage-production.txt", section)
        self.assertNotIn("fail-under", section)
        docs = (root / "docs/development.md").read_text(encoding="utf-8")
        self.assertIn("coverage-production.txt", docs)
        self.assertIn("production-only", docs.lower())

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

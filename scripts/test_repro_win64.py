"""Exercise the local verifier with tiny synthetic installers."""
import hashlib
import json
import os
from pathlib import Path
import shutil
import struct
import tempfile
import unittest
from unittest.mock import patch

from repro_report import (APP, ARCHIVE, ARCHIVE_SHA256, PROTOC_SHA256, RENDERER,
                          REQUIRED, RESOURCE_FILES, SETUP, STUB, TARGET)
from repro_tools import tool_env
from repro_verify import FOOTER, compare, first_difference, inspect_files
from repro_win64 import materialize_includes, require_hash


def fixture(root, app=b"app", revision="1" * 40):
    root.mkdir()
    stub = b"MZ-stub"
    data = bytearray(stub)
    (root / STUB).write_bytes(stub)
    for name, body in ((APP, app), (RENDERER, b"renderer")):
        (root / name).write_bytes(body)
        data += struct.pack("<H", len(name)) + name.encode()
        data += struct.pack("<Q", len(body)) + hashlib.sha256(body).digest() + body
    data += FOOTER.pack(len(stub), 2, b"EVOLITE-SETUP-v1")
    (root / SETUP).write_bytes(data)
    spec = {
        "commit": revision, "epoch": "1797103363", "target": TARGET,
        "profile": "release", "ui_default_features": ["real", "pool"],
        "rust": "1.99.1-" + TARGET, "protoc": "libprotoc 36.2",
        "msvc": "14.44.35207", "sdk": "10.0.26100.0",
        "tools": {name: "a" * 64 for name in REQUIRED},
        "resources": {name: "b" * 64 for name in RESOURCE_FILES},
        "Cargo.lock": "c" * 64, ARCHIVE: ARCHIVE_SHA256,
    }
    spec["tools"]["protoc.exe"] = PROTOC_SHA256
    report = {"version": 1, "seconds": 2.5, "run": root.name * 32,
              "inputs": spec, "sha256": inspect_files(root),
              "repacked": "identical", "modified_copy": "rejected"}
    (root / "report.json").write_text(json.dumps(report), encoding="utf-8")
    return root


class ReproTest(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.a = fixture(Path(temp.name) / "a")
        self.b = self.a.with_name("b")

    def test_equal_and_negative_control_does_not_modify_files(self):
        original = (self.a / SETUP).read_bytes()
        result = compare(self.a, fixture(self.b))
        self.assertEqual(len(result["sha256"]), 4)
        self.assertEqual(original, (self.a / SETUP).read_bytes())

    def test_changed_input_before_packing(self):
        with self.assertRaisesRegex(ValueError, "evolite.exe: first difference at byte 2") as exc:
            compare(self.a, fixture(self.b, app=b"apX"))
        self.assertIn(SETUP, str(exc.exception))

    def test_different_commit(self):
        with self.assertRaisesRegex(ValueError, "different inputs"):
            compare(self.a, fixture(self.b, revision="2" * 40))

    def test_incomplete_or_invalid_matching_reports(self):
        fixture(self.b)
        paths = [root / "report.json" for root in (self.a, self.b)]
        originals = [path.read_text(encoding="utf-8") for path in paths]
        for field, value in (("version", True), ("seconds", -1), ("seconds", "0"),
                             ("repacked", "failed"), ("modified_copy", "accepted"),
                             ("inputs.tools", {}), ("inputs.commit", "123"),
                             ("inputs.epoch", None), ("inputs.Cargo.lock", "invalid"),
                             ("inputs.target", "other"), ("inputs.resources", {})):
            with self.subTest(field=field):
                for path, original in zip(paths, originals):
                    report = json.loads(original)
                    obj = report["inputs"] if field.startswith("inputs.") else report
                    key = field.split(".", 1)[-1]
                    if value is None:
                        del obj[key]
                    else:
                        obj[key] = value
                    path.write_text(json.dumps(report), encoding="utf-8")
                with self.assertRaisesRegex(ValueError, "invalid build"):
                    compare(self.a, self.b)

    def test_native_tool_shadowed_in_external_path(self):
        msvc = self.b / "msvc"
        sdk = self.b / "sdk"
        for path in (msvc / "include", msvc / "lib/x64", sdk / "Lib/v/um/x64",
                     sdk / "Lib/v/ucrt/x64"):
            path.mkdir(parents=True)
        for path in ("ucrt", "shared", "um", "winrt", "cppwinrt"):
            (sdk / "Include/v" / path).mkdir(parents=True)
        tools = {name: msvc / "bin/Hostx64/x64" / name for name in REQUIRED}
        tools["rc.exe"] = sdk / "bin/v/x64/rc.exe"
        for file in [*tools.values(), self.a / "cl.exe"]:
            file.parent.mkdir(parents=True, exist_ok=True)
            file.touch(mode=0o755)
        with patch.dict(os.environ, PATH=str(self.a), SYSTEMROOT=str(self.b)):
            self.assertTrue((self.a / "cl.exe").samefile(shutil.which("cl.exe")))
            env = tool_env(tools)
            self.assertTrue(tools["cl.exe"].samefile(shutil.which("cl.exe", path=env["PATH"])))
            self.assertEqual(env["CC_x86_64_pc_windows_msvc"], str(tools["cl.exe"]))

    def test_duplicate(self):
        with self.assertRaisesRegex(ValueError, "separate runs"):
            compare(self.a, self.a)
        fixture(self.b)
        (self.b / "report.json").write_bytes((self.a / "report.json").read_bytes())
        with self.assertRaisesRegex(ValueError, "duplicate run"):
            compare(self.a, self.b)

    def test_corruption(self):
        installer = self.a / SETUP
        data = installer.read_bytes()
        for at in (0, 7, 10, 25, -FOOTER.size - 1, -1):
            with self.subTest(offset=at), self.assertRaises(ValueError):
                copy = bytearray(data)
                copy[at] ^= 1
                installer.write_bytes(copy)
                inspect_files(self.a)

    def test_truncation_and_trailing_bytes(self):
        installer = self.a / SETUP
        data = installer.read_bytes()
        for copy in (data[:-1], data[:10], data[:-FOOTER.size] + b"!" + data[-FOOTER.size:]):
            installer.write_bytes(copy)
            with self.assertRaises(ValueError):
                inspect_files(self.a)

    def test_wrong_archive_hash(self):
        with self.assertRaisesRegex(ValueError, "SHA-256 mismatch"):
            require_hash(self.a / STUB, "0" * 64)

    def test_windows_include_placeholder(self):
        source = self.b / "include/newtype.rs"
        source.parent.mkdir(parents=True)
        source.write_bytes(b"fixture")
        link = self.b / "hashes/include"
        link.parent.mkdir()
        link.write_bytes(b"../../outside")
        with self.assertRaisesRegex(ValueError, "unexpected rust-bitcoin include link"):
            materialize_includes(self.b)
        link.write_bytes(b"../include")
        materialize_includes(self.b)
        self.assertEqual((link / source.name).read_bytes(), source.read_bytes())
        self.assertEqual(link.with_suffix(".git-link").read_bytes(), b"../include")

    def test_first_difference_at_chunk_boundary(self):
        x = self.a / APP
        y = self.a / RENDERER
        x.write_bytes(b"X" * 65536)
        y.write_bytes(x.read_bytes() + b"!")
        self.assertEqual(first_difference(x, y), 65536)


if __name__ == "__main__":
    unittest.main()

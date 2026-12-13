"""Windows-only safety tests for the disposable MSVC build path."""

import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

from build_slot import empty_target, msvc_environment


@unittest.skipUnless(os.name == "nt", "Windows junctions")
class SlotTests(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name).resolve()
        self.slot = self.root / "target-slot"
        self.a, self.b = self.root / "target-a", self.root / "target-b"
        self.env = {"SCCACHE_BASEDIRS": os.pathsep.join(map(str, (self.a, self.b)))}

    def open(self, target):
        return empty_target(self.slot, target, self.env)

    def test_isolated_targets_and_child_settings(self):
        for target in (self.a, self.b):
            with self.open(target) as (alias, child):
                self.assertEqual(alias.resolve(), target)
                self.assertFalse(any(alias.iterdir()))
                self.assertEqual(child["ARFLAGS_x86_64_pc_windows_msvc"], "/Brepro")
                self.assertEqual(child["ML"], "/Brepro")
                self.assertEqual(len(self.env), 1)
                (alias / "output").write_text(target.name)
            self.assertFalse(os.path.lexists(self.slot))
        self.assertEqual((self.a / "output").read_text(), self.a.name)
        self.assertEqual((self.b / "output").read_text(), self.b.name)

    def test_foreign_paths_and_reuse(self):
        self.a.mkdir()
        (self.a / "foreign").touch()
        with self.assertRaises(FileExistsError), self.open(self.a):
            self.fail()
        self.assertTrue((self.a / "foreign").exists())
        self.slot.mkdir()
        with self.assertRaises(FileExistsError), self.open(self.b):
            self.fail()
        self.assertFalse(self.b.exists())
        self.assertTrue(self.slot.is_dir())

    def test_interruption_blocks_reentry(self):
        writer = (
            "from pathlib import Path; import sys; "
            "sys.stdin.read(1); Path(sys.argv[1]).write_text('late')"
        )
        entry = self.slot / "target-out"
        with subprocess.Popen(
            [sys.executable, "-c", writer, entry / "late"], stdin=subprocess.PIPE
        ) as process:
            with self.assertRaises(KeyboardInterrupt), self.open(self.a):
                raise KeyboardInterrupt
            self.assertTrue(entry.is_junction())
            self.assertEqual(entry.resolve(), self.a)
            with self.assertRaises(FileExistsError), self.open(self.b):
                self.fail()
            process.communicate(b"x", timeout=10)
            self.assertEqual(process.returncode, 0)
        self.assertEqual((self.a / "late").read_text(), "late")
        self.assertFalse(self.b.exists())
        entry.rmdir()
        self.slot.rmdir()

    def test_owner_crash_leaves_a_closed_lease(self):
        crash = (
            "from build_slot import *\n"
            "import sys\n"
            "target = Path(sys.argv[2])\n"
            "with empty_target(Path(sys.argv[1]), target, {'SCCACHE_BASEDIRS': str(target)}):\n"
            "    os._exit(42)\n"
        )
        result = subprocess.run(
            [sys.executable, "-B", "-c", crash, self.slot, self.a], cwd=Path(__file__).parent
        )
        self.assertEqual(result.returncode, 42)
        with self.assertRaises(FileExistsError), self.open(self.b):
            self.fail()
        entry = self.slot / "target-out"
        self.assertTrue(entry.is_junction())
        self.assertEqual(entry.resolve(), self.a)
        entry.rmdir()
        self.slot.rmdir()
        self.assertTrue(self.a.is_dir())

    def test_unregistered_and_custom_archiver(self):
        with self.assertRaises(ValueError), self.open(self.root / "target-unregistered"):
            self.fail()
        self.env["TARGET_AR"] = "custom.exe"
        with self.assertRaises(ValueError), self.open(self.b):
            self.fail()
        self.assertFalse(self.slot.exists())

    def test_preserve_masm_flags_including_empty_values(self):
        for overrides in ({"ML": "/nologo"}, {"_ML_": "/Zi"}, {"ml": ""}, {"ML": "", "_ML_": ""}):
            env = {**self.env, **overrides}
            child = msvc_environment(env, self.slot / "target-out")
            flags = {k: v for k, v in child.items() if k.upper() in {"ML", "_ML_"}}
            self.assertEqual(flags, overrides)

    def test_acquired_directories_cannot_be_renamed(self):
        with self.open(self.a) as (alias, _):
            for entry in (alias, self.a, self.slot):
                with self.assertRaises(OSError):
                    entry.rename(self.root / "other")
            with self.assertRaises(OSError):
                alias.rmdir()


if __name__ == "__main__":
    unittest.main()

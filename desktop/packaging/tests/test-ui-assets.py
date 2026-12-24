"""Regression tests for the release UI checks. No installer is executed."""

from pathlib import Path
import subprocess
import sys
import tempfile
import unittest
from unittest import mock

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
import verify_ui_assets as assets


def binary(names):
    return b"\0".join(("/" + name).encode() for name in sorted(names))


class UiAssets(unittest.TestCase):
    def setUp(self):
        self.paths = assets.runtime_paths()
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.exe = Path(folder.name) / "Tetituts Desktop"
        self.exe.write_bytes(binary(self.paths))

    def test_shipping_tree(self):
        self.assertIn("lib/ipc.js", self.paths)
        self.assertIn("panels/transfer/review.js", self.paths)
        self.assertFalse(self.paths & assets.TEST_ASSETS)
        assets.verify(self.exe)

    def test_stub_with_index_but_no_ipc(self):
        self.exe.write_bytes(binary(self.paths - {"lib/ipc.js"}))
        with self.assertRaisesRegex(ValueError, "lib/ipc.js"):
            assets.verify(self.exe)

    def test_optional_panel_and_identification_window(self):
        for name in ("panels/transfer/review.js", "identify.js", "style/base.css"):
            with self.subTest(name=name):
                self.exe.write_bytes(binary(self.paths - {name}))
                with self.assertRaisesRegex(ValueError, name):
                    assets.verify(self.exe)

    def test_test_assets(self):
        for name in assets.TEST_ASSETS:
            with self.subTest(name=name):
                self.exe.write_bytes(binary(self.paths | {name}))
                with self.assertRaisesRegex(ValueError, "non-distribution"):
                    assets.verify(self.exe)

    def test_incomplete_source_cannot_lower_requirements(self):
        with tempfile.TemporaryDirectory() as folder:
            for name in assets.ENTRY_POINTS:
                path = Path(folder, name)
                path.parent.mkdir(exist_ok=True, parents=True)
                path.touch()
            # lib/ipc.js in the source tree is the test transport.
            with self.assertRaisesRegex(ValueError, "lib/ipc.js"):
                assets.runtime_paths(Path(folder))

    def test_check_both_slices_separately(self):
        for broken in (None, "arm64", "x86_64"):
            seen = []

            def thin(args, *, check):
                self.assertTrue(check)
                self.assertEqual(args[:3], ["lipo", str(self.exe.resolve()), "-thin"])
                seen.append(args[3])
                self.assertEqual(args[4], "-output")
                names = self.paths - {"lib/ipc.js"} if args[3] == broken else self.paths
                Path(args[5]).write_bytes(binary(names))

            with self.subTest(arch=broken), mock.patch.object(subprocess, "run", side_effect=thin):
                if broken:
                    with self.assertRaisesRegex(ValueError, broken + ".*lib/ipc.js"):
                        assets.verify(self.exe, universal=True)
                else:
                    assets.verify(self.exe, universal=True)
                    self.assertEqual(seen, ["arm64", "x86_64"])

    def test_lipo_error_stops_verification(self):
        error = subprocess.CalledProcessError(1, "lipo")
        with mock.patch.object(subprocess, "run", side_effect=error):
            with self.assertRaises(subprocess.CalledProcessError):
                assets.verify(self.exe, universal=True)


if __name__ == "__main__":
    unittest.main()

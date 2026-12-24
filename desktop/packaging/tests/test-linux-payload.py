"""Exercise the Linux payload check on disposable ELF files. No installation."""

from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
import verify_linux_payload as payload


class LinuxPayload(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        root = Path(temp.name) / "test build"
        root.mkdir()
        self.build, self.deb, self.image = (root / name for name in ("compiled", "deb", "image"))
        subprocess.run(["cc", "-x", "c", "-fPIE", "-pie", "-", "-o", self.build], check=True,
                       text=True, input="""
          const char assets[] = "/lib/ipc.js __TAURI_BUNDLE_TYPE_VAR_UNK";
          const char *const paths = assets;
          const char section[] __attribute__((section(".gcc_except_table"))) = "abc";
          int counter = 2;
          int main(void) { return counter; }
        """)
        data = self.build.read_bytes()
        self.deb.write_bytes(data.replace(payload.TAG + b"UNK", payload.TAG + b"DEB"))
        self.image.write_bytes(data.replace(payload.TAG + b"UNK", payload.TAG + b"APP"))

    def verify(self):
        payload.verify(self.build, self.deb, self.image, qa=True)

    def test_release_and_bundle_only_inputs_are_read_only(self):
        for compiled in (self.build.read_bytes(), self.image.read_bytes()):
            self.build.write_bytes(compiled)
            files = (self.build, self.deb, self.image)
            before = [p.read_bytes() for p in files]
            self.verify()
            self.assertEqual([p.read_bytes() for p in files], before)

    def test_missing_or_duplicate_build_tag(self):
        for data in (b"empty", (payload.TAG + b"UNK") * 2):
            with self.assertRaises(ValueError):
                payload.expected_appimage(data, data.replace(b"UNK", b"DEB"))

    def test_debian_must_match_every_other_byte(self):
        self.deb.write_bytes(self.deb.read_bytes() + b"-stale")
        with self.assertRaisesRegex(ValueError, "Debian executable"):
            self.verify()

    def test_swapped_bundle_tag(self):
        self.image.write_bytes(self.deb.read_bytes())
        with self.assertRaisesRegex(ValueError, r"\.rodata"):
            self.verify()

    def test_changed_appimage_code(self):
        root = self.build.parent
        section, changed = root / "code", root / "changed"
        subprocess.run(["objcopy", "--dump-section", f".text={section}",
                        self.image, root / "copy"], check=True)
        data = bytearray(section.read_bytes())
        data[-1] ^= 1
        section.write_bytes(data)
        subprocess.run(["objcopy", "--update-section", f".text={section}",
                        self.image, changed], check=True)
        with self.assertRaisesRegex(ValueError, r"\.text"):
            payload.verify(self.build, self.deb, changed, qa=True)

    def test_dev_assets_and_live_updater_are_rejected(self):
        before = self.image.read_bytes()
        for marker in (b"/lib/fixtures.js", b"selftest.html", b"TETITUTS_SCRIPT_PATH",
                       b"/releases/latest/download/latest.json"):
            with self.subTest(marker=marker), self.assertRaisesRegex(ValueError, "contains"):
                self.image.write_bytes(before + marker)
                self.verify()

    def test_missing_native_ipc(self):
        self.image.write_bytes(self.image.read_bytes().replace(b"/lib/ipc.js", b"/lib/no_.js"))
        with self.assertRaisesRegex(ValueError, "native IPC"):
            self.verify()


if __name__ == "__main__":
    unittest.main()

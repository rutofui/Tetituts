"""Exercise H-4 reporting with local files only. No pointer or Finder access."""

import contextlib
import io
import json
from pathlib import Path
import tempfile
import unittest

from drag_probe_report import summarize


class DragReportTests(unittest.TestCase):
    def setUp(self):
        scratch = tempfile.TemporaryDirectory()
        self.addCleanup(scratch.cleanup)
        self.folder = Path(scratch.name)

    def write(self, scenario, statuses, **override):
        data = {
            "version": 1,
            "mode": "inject" if scenario == "inject-finder" else scenario,
            "actions": [
                {"name": f"{scenario}-{i:02}", "status": status, "detail": ""}
                for i, status in enumerate(statuses, start=1)
            ],
        }
        data.update(override)
        (self.folder / f"{scenario}.json").write_text(json.dumps(data), encoding="utf8")
        return data["actions"]

    def check(self, mode, trials=10):
        stream = io.StringIO()
        with contextlib.redirect_stdout(stream):
            result = summarize(self.folder, trials, [mode])
        self.messages = stream.getvalue()
        return result

    def test_finder_read_requires_confirmation_and_complete_unchanged_copies(self):
        self.write("read", ["pass"] * 9 + ["fail"])
        for name in ["read-files"] + [f"dest-root/read-{i:02}" for i in range(1, 11)]:
            directory = self.folder / name
            directory.mkdir(parents=True)
            for filename in ("a.txt", "b.txt", "c.txt"):
                (directory / filename).write_bytes(f"Contents of {filename}\n".encode())
        answers = self.folder / "manual.txt"
        self.assertFalse(self.check("read"))
        answers.write_text("read: drag Finder normal = N\n", encoding="utf8")
        self.assertFalse(self.check("read"))
        answers.write_text("read: drag Finder normal = y\n", encoding="utf8")
        self.assertTrue(self.check("read"))
        (self.folder / "dest-root/read-04/b.txt").write_bytes(b"partial")
        self.assertFalse(self.check("read"))
        self.assertIn("b.txt", self.messages)

    def test_finder_and_local_injection_have_distinct_action_names(self):
        actions = self.write("inject-finder", ["pass"] * 100)
        self.assertTrue(self.check("inject-finder", 100))
        self.write("inject", [], actions=actions)
        self.assertFalse(self.check("inject", 100))

    def test_rejects_malformed_or_wrong_reports_and_incomplete_runs(self):
        self.assertFalse(self.check("promise"))
        for override in ({"mode": "inject"}, {"version": 2}, {"actions": None},
                         {"actions": ["bad"]}, {"actions": [{}]}, {"actions": []}):
            self.write("promise", ["pass"] * 10, **override)
            self.assertFalse(self.check("promise"))
        for status in ("skip", "unknown", "PASS"):
            self.write("promise", ["pass"] * 9 + [status])
            self.assertFalse(self.check("promise"))
        actions = self.write("promise", ["pass"] * 10)
        self.write("promise", [], actions=[*actions[:-1], actions[0]])
        self.assertFalse(self.check("promise"))

    def test_preflight_and_held_button_override_all_thresholds(self):
        for mode in ("abort-mid", "inject", "cancel"):
            for action in ("release-final", "preflight"):
                actions = self.write(mode, ["pass"] * 10)
                actions.append({"name": action, "status": "fail", "detail": "unavailable"})
                self.write(mode, [], actions=actions)
                self.assertFalse(self.check(mode))
                self.assertIn(action, self.messages)

    def test_inconclusive_esc_references_its_own_mode_only(self):
        (self.folder / "manual.txt").write_text("cancel: batal sebelum lepas = y\n", encoding="utf8")
        for mode in ("cancel", "inject-cancel"):
            actions = self.write(mode, ["fail"] * 10)
            for action in actions:
                action["detail"] = "The left button was already released"
            self.write(mode, [], actions=actions)
            self.assertFalse(self.check(mode))
            self.assertEqual("may be inconclusive" in self.messages, mode == "cancel")

    def test_thresholds_round_up_and_cancellation_needs_every_trial(self):
        for mode in ("promise", "inject", "cancel", "inject-cancel"):
            self.write(mode, ["pass"] * 9 + ["fail"])
            self.assertEqual(self.check(mode), mode in ("promise", "inject"))
            self.write(mode, ["pass"] * 8 + ["fail"])
            self.assertFalse(self.check(mode, 9))

    def test_empty_or_duplicate_mode_lists_cannot_pass(self):
        for modes in ([], ["promise", "promise"], ["other"]):
            with self.assertRaises(ValueError):
                summarize(self.folder, 10, modes)


if __name__ == "__main__":
    unittest.main()

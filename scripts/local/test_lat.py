"""Run with python3 -m unittest discover -s scripts/local -p test_lat.py."""
import contextlib
import io
import json
from pathlib import Path
import tempfile
import unittest

import _lat


class LatencyReports(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.a, self.b, self.report = [Path(temp.name, n) for n in ("a", "b", "report")]
        self.l = "00" * 16
        self.m = "ab" * 16
        self.source = [
            self.row(1, self.l, "mux_entry", 7),
            self.row(5, "-", "capture", 1, (1, 1, 1)),
            self.row(7, "-", "capture", 2, (2, 2, 1)),
            self.row(9, self.l, "mux", 8, (1, 2, 2)),
            self.row(13, "-", "capture", 3, (3, 3, 1)),
            self.row(14, self.m, "mux", 7, (3, 3, 1)),
        ]
        self.target = [
            self.row(3, self.l, "dispatch_entry", 7, target=True),
            self.row(12, self.l, "dispatch", 8, target=True),
            self.row(16, self.m, "dispatch", 7, target=True),
        ]
        self.stats = dict(status="complete", scheduled=3, admitted=3, backlog=0,
                          paced_intervals=2, jitter_max_ns=1, start_mono_ns=1, end_mono_ns=16)

    def row(self, t, lease, event, n, span=(0, 0, 0), target=False):
        mono = t + (900000000 if target else 0)
        return f"v2 {mono} {100+t} {lease} {event} {n} %d %d %d" % span

    def analyze(self, *window, expected=3):
        self.a.write_text("\n".join(self.source))
        self.b.write_text("\n".join(self.target))
        self.report.write_text(json.dumps(self.stats))
        with contextlib.redirect_stdout(io.StringIO()) as output:
            code = _lat.cmd_cross_host(self.a, self.b, self.report, expected, 1, *window)
        return code, dict(line.split("=", 1) for line in output.getvalue().splitlines())

    def test_native_merges_leases_and_different_epochs(self):
        code, metrics = self.analyze()
        self.assertEqual(code, 0)
        self.assertEqual(metrics["coalesced"], "1")
        self.assertEqual(metrics["entry_frames"], "1")
        self.assertEqual(metrics["latency_samples"], "3")
        self.assertEqual(metrics["p95_plus_epsilon_ns"], "8")
        self.assertEqual(self.analyze(102, 113)[1]["latency_samples"], "2")
        self.assertNotEqual(self.analyze(1000, 1001)[0], 0)

    def test_ten_thousand_paced_fixture_events(self):
        n = 10_000
        self.source, self.target = [], []
        for seq in range(1, n + 1):
            t = seq * 1_000_000
            self.source.extend((self.row(t, "-", "capture", seq, (seq, seq, 1)),
                                self.row(t + 2, self.l, "mux", seq, (seq, seq, 1))))
            self.target.append(self.row(t + 4, self.l, "dispatch", seq, target=True))
        self.stats.update(scheduled=n, admitted=n, paced_intervals=n-1,
                          end_mono_ns=n*1_000_000+8)
        code, metrics = self.analyze(expected=n)
        self.assertEqual(code, 0)
        self.assertEqual(metrics["latency_samples"], str(n))
        self.assertEqual(metrics["capture_missing"], "0")
        self.assertEqual(metrics["p95_plus_epsilon_ns"], "5")

    def test_loss_duplicate_and_reorder(self):
        good = self.target.copy()
        for bad in (good[:-1], [*good, good[-1]], good[::-1],
                    [good[0], good[1], good[2].replace(self.m, self.l)]):
            with self.subTest(rows=bad):
                self.target = bad
                self.assertNotEqual(self.analyze()[0], 0)

    def test_clock_step_legacy_and_missing_capture(self):
        self.target[1] = self.target[1].replace(" 112 ", " 132 ")
        self.assertNotEqual(self.analyze()[0], 0)
        self.target[1] = self.row(12, self.l, "dispatch", 8, target=True)
        self.source.pop(1)
        self.assertNotEqual(self.analyze()[0], 0)
        self.source = ["5 - input_in 1"]
        self.assertNotEqual(self.analyze()[0], 0)

    def test_ambiguous_or_dropped_span(self):
        self.source[3] = self.row(9, self.l, "mux", 8, (1, 2, 1))
        self.assertNotEqual(self.analyze()[0], 0)
        self.source[3] = self.row(9, self.l, "mux", 8, (1, 1, 1))
        self.assertNotEqual(self.analyze()[0], 0)

    def test_unpaced_and_partial_playback(self):
        for field, bad in (("status", "deadline"), ("admitted", 2), ("backlog", 1),
                           ("scheduled", 4), ("paced_intervals", 1)):
            with self.subTest(field=field):
                old = self.stats[field]
                self.stats[field] = bad
                self.assertNotEqual(self.analyze()[0], 0)
                self.stats[field] = old

    def test_legacy_single_host(self):
        self.a.write_text("1 0a granted 0\n5 - input_in 1\n")
        self.b.write_text("7 0a dispatched 1\n9 0a dispatched 2\n")
        self.report.write_text('{"kind":"move_to","seq":1}\n{"kind":"motion","seq":2}\n')
        with contextlib.redirect_stdout(io.StringIO()) as output:
            self.assertEqual(_lat.cmd_latency(self.a, self.b, self.report, 1), 0)
        self.assertIn("count_vs_expected=1/1", output.getvalue())

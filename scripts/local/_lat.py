#!/usr/bin/env python3
"""Pembantu analisis log latensi / rekaman (dipanggil freeze.sh dan latency.sh). Keluaran: key=value."""
import hashlib, json, math, os, re, sys, time
from pathlib import Path
from collections import Counter, namedtuple


def lat(path):
    """Baris log latensi -> [(ns, lease, kind, n)] (berkas bisa belum ada)."""
    out = []
    try:
        with open(path) as log:
            for line in log:
                p = line.split()
                if len(p) == 4:
                    try:
                        out.append((int(p[0]), p[1], p[2], int(p[3])))
                    except ValueError:
                        pass
    except FileNotFoundError:
        pass
    return out


def rec(path):
    out = []
    try:
        with open(path) as log:
            for line in log:
                try:
                    out.append(json.loads(line))
                except ValueError:
                    pass
    except FileNotFoundError:
        pass
    return out


def kv(k, v):
    print("%s=%s" % (k, v))


def ms(ns):
    return round(ns / 1e6, 1)


def pct(xs, q):
    xs = sorted(xs)
    return xs[min(len(xs) - 1, int(round(q / 100 * (len(xs) - 1))))]


def cmd_wait_first(log, t0, timeout, kinds):
    t0, deadline, kinds = int(t0), time.time() + float(timeout), set(kinds.split(","))
    while time.time() < deadline:
        hit = [r for r in lat(log) if r[0] >= t0 and r[2] in kinds]
        if hit:
            kv("first_kind", hit[0][2])
            kv("first_ms", ms(hit[0][0] - t0))
            return 0
        time.sleep(0.02)
    kv("first_kind", "none")
    kv("first_ms", "timeout")
    return 1


def cmd_wait_rec(path, timeout, need):
    deadline, need = time.time() + float(timeout), set(need.split(","))
    while time.time() < deadline:
        if need <= {r.get("kind") for r in rec(path)}:
            return 0
        time.sleep(0.02)
    return 1


def cmd_wait_lat(log, timeout, kind):
    deadline = time.time() + float(timeout)
    while time.time() < deadline:
        if any(r[2] == kind for r in lat(log)):
            return 0
        time.sleep(0.02)
    return 1


def cmd_freeze_a(recp, blat, t0, tc):
    """Kasus (a)/(c): pengendali beku. B melepas semua tuts? Berapa ms dari t0?"""
    t0, tc = int(t0), int(tc)
    r, b = rec(recp), lat(blat)
    downs = [x for x in r if x["kind"] in ("key_down", "button_down")]
    ups = [x for x in r if x["kind"] in ("key_up", "button_up") and x["t_ns"] >= t0]
    held = {(x["kind"].split("_")[0], x.get("code")) for x in downs}
    freed = {(x["kind"].split("_")[0], x.get("code")) for x in ups}
    kv("held_controls", len(held))
    kv("released_controls", len(held & freed))
    kv("release_ms", ms(max(x["t_ns"] for x in ups) - t0) if ups and held <= freed else "none")
    end = [x for x in b if x[0] >= t0 and x[2] in ("ended", "expired")]
    kv("lease_end_ms", ms(end[0][0] - t0) if end else "none")
    kv("lease_end_kind", end[0][2] if end else "none")
    kv("post_cont_dispatched", sum(1 for x in b if x[0] > tc and x[2] == "dispatched"))
    kv("post_cont_rec_events", sum(1 for x in r if x["t_ns"] > tc))
    kv("post_cont_new_down", sum(1 for x in r if x["t_ns"] > tc and x["kind"].endswith("_down")))


def cmd_freeze_b(alat, blat, recp, t0, tc):
    """Kasus (b)/(c): tujuan beku. A kembali lokal? B setelah SIGCONT?"""
    t0, tc = int(t0), int(tc)
    a, b, r = lat(alat), lat(blat), rec(recp)
    ev = [x for x in a if x[0] >= t0 and x[2] in ("focus_local", "ended", "expired")]
    kv("a_events_after_stop", ",".join("%s@%sms" % (x[2], ms(x[0] - t0)) for x in ev[:4]) or "none")
    kv("post_cont_dispatched", sum(1 for x in b if x[0] > tc and x[2] == "dispatched"))
    kv("post_cont_new_down", sum(1 for x in r if x["t_ns"] > tc and x["kind"].endswith("_down")))
    kv("post_cont_up", sum(1 for x in r if x["t_ns"] > tc and x["kind"].endswith("_up")))
    kv("post_cont_a_granted", sum(1 for x in a if x[0] > tc and x[2] == "granted"))


class EventCounter:
    """Count newly appended complete rows without rereading a growing test log."""

    def __init__(self, path, kind):
        self.path = path
        self.kind = kind.encode("ascii")
        self.file_id = None
        self.offset = self.count = 0

    def read(self):
        try:
            with open(self.path, "rb") as log:
                stat = os.fstat(log.fileno())
                identity = (stat.st_dev, stat.st_ino)
                if identity != self.file_id or stat.st_size < self.offset:
                    self.offset = self.count = 0
                    self.file_id = identity
                log.seek(self.offset)
                for line in log:
                    if not line.endswith(b"\n"):
                        break
                    self.offset += len(line)
                    row = line.split()
                    if (len(row) == 4 and row[2] == self.kind
                            and row[0].isdigit() and row[3].isdigit()):
                        self.count += 1
        except FileNotFoundError:
            self.offset = self.count = 0
            self.file_id = None
        return self.count


def cmd_wait_stable(log, kind, timeout, stable, expected):
    """Stop after the expected count settles or the stream has been idle for several seconds."""
    deadline, stable, expected = time.monotonic() + float(timeout), float(stable), int(expected)
    last, since = -1, time.monotonic()
    counter = EventCounter(log, kind)
    while time.monotonic() < deadline:
        n = counter.read()
        if n != last:
            last, since = n, time.monotonic()
        idle = time.monotonic() - since
        if (n >= expected and idle >= stable) or (n > 0 and idle >= 3 * stable + 2):
            kv("wait_count", n)
            return 0
        time.sleep(0.1)
    kv("wait_count", last)
    return 1


def _dir_bytes(path):
    n = 0
    for root, _, files in os.walk(path):
        for f in files:
            try:
                n += os.lstat(os.path.join(root, f)).st_size
            except OSError:
                pass
    return n


def cmd_xfer_watch(dirs, out, interval_ms):
    """Cuplik ukuran direktori B (cache+received, dipisah ':') tiap interval sampai dibunuh. Baris: t_ns bytes."""
    clk = time.CLOCK_UPTIME_RAW if sys.platform == "darwin" else time.CLOCK_MONOTONIC
    with open(out, "w", buffering=1) as f:
        while True:
            f.write("%d %d\n" % (time.clock_gettime_ns(clk), sum(_dir_bytes(d) for d in dirs.split(":"))))
            time.sleep(float(interval_ms) / 1000)


def xfer_window(path, base_bytes=0):
    """-> (t_start_ns, t_end_ns, final_extra_bytes): dari pertumbuhan pertama sampai ukuran akhir tercapai."""
    pts = []
    for line in open(path):
        p = line.split()
        if len(p) == 2:
            pts.append((int(p[0]), int(p[1])))
    if not pts:
        return None
    base = pts[0][1]
    final = max(b for _, b in pts)
    grow = [t for t, b in pts if b > base]
    if not grow:
        return None
    end = next(t for t, b in pts if b >= final)
    return grow[0], end, final - base


def cmd_xfer_window(path, need_bytes):
    w = xfer_window(path)
    if not w:
        kv("xfer_start_ns", "none")
        kv("xfer_bytes", 0)
        return 1
    kv("xfer_start_ns", w[0])
    kv("xfer_end_ns", w[1])
    kv("xfer_bytes", w[2])
    kv("xfer_complete", 1 if w[2] >= int(need_bytes) else 0)
    kv("xfer_duration_ms", ms(w[1] - w[0]))
    return 0


def cmd_verify_copy(source, *roots):
    """A full staging file can still fail publication. Check the final copy."""
    source = Path(source)
    def digest(path):
        result = hashlib.sha256()
        with path.open("rb") as f:
            for block in iter(lambda: f.read(1024 * 1024), b""):
                result.update(block)
        return result.digest()
    try:
        copies = [p for root in roots for p in Path(root).rglob(source.name)
                  if not any(part.startswith(".tetituts-") for part in p.relative_to(root).parts)]
        if not copies:
            return 2  # still staging
        match = (len(copies) == 1 and not copies[0].is_symlink() and copies[0].is_file()
                 and copies[0].stat().st_size == source.stat().st_size
                 and digest(copies[0]) == digest(source))
    except OSError:
        match = False
    kv("published_sha256_match", int(match))
    return 0 if match else 1


def cmd_keyboard(*args):
    return cmd_latency(*args, keyboard=True)


def cmd_latency(alat, blat, recp, n_expected, x0=None, x1=None, *, keyboard=False):
    a, b = lat(alat), lat(blat)
    # Frame non-input di tujuan (move_to saat lease mulai) ikut tercatat sebagai dispatched:
    # keluarkan dari korelasi dengan memakai jenis di rekaman B (seq rekaman = seq frame).
    r = rec(recp)
    nonin = {x["seq"] for x in r if x.get("kind") == "move_to"}
    kv("rec_events_b", len(r) - len(nonin))
    kv("rec_move_to_b", len(nonin))
    granted = [x for x in a if x[2] == "granted"]
    g0 = granted[0][0] if granted else 0
    allins = [x for x in a if x[2] == "input_in"]
    ins = [x for x in allins if x[0] >= g0]  # hanya input SESUDAH granted di A
    kv("input_in_before_granted", len(allins) - len(ins))
    disp = [x for x in b if x[2] == "dispatched" and x[3] not in nonin]
    leases = sorted({x[1] for x in disp})
    kv("granted_a", len(granted))
    kv("leases_b", len(leases))
    # lease dengan dispatched terbanyak; aturan: input ke-k <-> dispatched ke-k pada lease itu
    lease = max(leases, key=lambda l: sum(1 for x in disp if x[1] == l)) if leases else "-"
    d = [x for x in disp if x[1] == lease]
    kv("input_in", len(ins))
    kv("dispatched", len(d))
    kv("dispatched_other_leases", len(disp) - len(d))
    seqs = [x[3] for x in d]
    complete = True
    if keyboard:
        # The scripted loopback stream contains one initial move, then
        # alternating presses and releases on one unchanged lease.
        n = int(n_expected)
        complete = (len(granted) == 1 and leases == [granted[0][1]]
                    and len(r) == n + 1 and len(seqs) == n and len(allins) == len(ins) == n
                    and n % 2 == 0 and r[0].get("kind") == "move_to" and r[0].get("seq") == 1
                    and all(row.get("seq") == seq == i + 2
                            and row.get("kind") == ("key_up" if i % 2 else "key_down")
                            for i, (row, seq) in enumerate(zip(r[1:], seqs))))
        kv("keyboard_order", "complete" if complete else "mismatch")
    dup = len(seqs) - len(set(seqs))
    gaps = sum(max(0, q - p - 1) for p, q in zip(seqs, seqs[1:]) if q > p)
    back = sum(1 for p, q in zip(seqs, seqs[1:]) if q <= p)
    kv("seq_first", seqs[0] if seqs else "none")
    kv("seq_last", seqs[-1] if seqs else "none")
    kv("seq_gaps", gaps)
    kv("seq_duplicates", dup)
    kv("seq_nonmonotonic", back)
    kv("count_missing", max(0, len(ins) - len(d)))
    kv("count_extra", max(0, len(d) - len(ins)))
    kv("count_vs_expected", "%d/%s" % (len(d), n_expected))
    k = min(len(ins), len(d))
    if not k:
        kv("latency_samples", 0)
        return 1
    lats = [(d[i][0] - ins[i][0]) for i in range(k)]
    neg = sum(1 for x in lats if x < 0)
    kv("latency_samples", k)
    kv("latency_negative", neg)
    for name, q in (("p50", 50), ("p95", 95), ("p99", 99)):
        kv("latency_%s_ms" % name, ms(pct(lats, q)))
        kv("latency_%s_ns" % name, pct(lats, q))
    kv("latency_max_ms", ms(max(lats)))
    kv("latency_min_ms", ms(min(lats)))
    if x0 is not None:
        # Bukti "saat transfer": hanya event yang DITERIMA router A di dalam jendela transfer B.
        x0, x1 = int(x0), int(x1)
        win = [lats[i] for i in range(k) if x0 <= ins[i][0] <= x1]
        kv("event_window_start_ns", ins[0][0])
        kv("event_window_end_ns", ins[k - 1][0])
        kv("xfer_overlap_ms", ms(max(0, min(x1, ins[k - 1][0]) - max(x0, ins[0][0]))))
        kv("events_during_transfer", len(win))
        if win:
            kv("latency_during_transfer_p50_ms", ms(pct(win, 50)))
            kv("latency_during_transfer_p95_ms", ms(pct(win, 95)))
            kv("latency_during_transfer_p95_ns", pct(win, 95))
            kv("latency_during_transfer_p99_ms", ms(pct(win, 99)))
            kv("latency_during_transfer_max_ms", ms(max(win)))
    # burst: dispersi tiba di sumber (input_in) vs lama seluruh pemutaran
    span_in = ins[k - 1][0] - ins[0][0]
    kv("input_in_span_ns", span_in)
    kv("input_in_span_ms", ms(span_in))
    kv("dispatched_span_ms", ms(d[k - 1][0] - d[0][0]))
    if k > 1:
        kv("service_us_per_event", round((d[k - 1][0] - d[0][0]) / (k - 1) / 1000, 1))
    kv("first_input_ns", ins[0][0])
    kv("last_dispatched_ns", d[k - 1][0])
    return 0 if complete else 1


# Native/physical measurements use versioned rows from both hosts. The old
# four-column reports remain available via "latency" for single-host loopback.
Row = namedtuple("Row", "mono utc lease event n first last count")
SOURCE_EVENTS = {"capture", "mux", "mux_entry"}
TARGET_EVENTS = {"dispatch", "dispatch_entry"}


def read_v2(path, events, epsilon):
    rows = []
    offsets = []
    with open(path) as log:
        for line in log:
            fields = line.split()
            if len(fields) == 4 and fields[0].isdigit():
                continue  # legacy lifecycle and loopback rows coexist with v2
            if len(fields) != 9 or fields[0] != "v2":
                raise ValueError("malformed log")
            _, mono, utc, lease, event, *span = fields
            if event not in events or not re.fullmatch(r"(?:-|[0-9a-f]{32})", lease):
                raise ValueError("unexpected event or lease")
            if not all(value.isascii() and value.isdigit() for value in (mono, utc, *span)):
                raise ValueError("invalid counter or clock")
            row = Row(int(mono), int(utc), lease, event, *map(int, span))
            if not row.utc or (event != "capture" and lease == "-"):
                raise ValueError("missing UTC or wire lease")
            if event == "capture" and (row.first, row.last, row.count) != (row.n, row.n, 1):
                raise ValueError("invalid capture")
            if event not in {"capture", "mux"} and any((row.first, row.last, row.count)):
                raise ValueError("unexpected span on dispatch or entry")
            rows.append(row)
            offsets.append(row.utc - row.mono)
    if not rows:
        raise ValueError("v2 records required on both hosts")
    if max(offsets) - min(offsets) > epsilon:
        raise ValueError("wall clock discontinuity exceeds calibration bound")
    return rows


def cmd_cross_host(alog, blog, playback, expected, epsilon_ns, *transfer_window):
    try:
        expected, epsilon = int(expected), int(epsilon_ns)
        if expected < 2 or epsilon < 0:
            raise ValueError("invalid count or calibration bound")
        source = read_v2(alog, SOURCE_EVENTS, epsilon)
        target = read_v2(blog, TARGET_EVENTS, epsilon)
        with open(playback) as report:
            stats = json.load(report)
        for field in ("scheduled", "admitted", "backlog", "paced_intervals", "jitter_max_ns",
                      "start_mono_ns", "end_mono_ns"):
            if type(stats.get(field)) != int or stats[field] < 0:
                raise ValueError("invalid playback report")
            kv("source_" + field, stats[field])
        if (stats.get("status"), stats["scheduled"], stats["admitted"], stats["backlog"],
                stats["paced_intervals"]) != ("complete", expected, expected, 0, expected - 1):
            raise ValueError("incomplete or unpaced playback")
        captures = [r for r in source if r.event == "capture"]
        mux = [r for r in source if r.event != "capture"]
        kv("drained", len(captures))
        if any(not stats["start_mono_ns"] <= r.mono <= stats["end_mono_ns"] for r in captures):
            raise ValueError("captures outside playback interval")
        if len(captures) != expected or any(
            b.n != a.n + 1 or b.mono < a.mono for a, b in zip(captures, captures[1:])
        ):
            raise ValueError("capture count, sequence or chronology")
        by_id = {r.n: r for r in captures}
        sent = [(r.lease, r.n) for r in mux]
        received = [(r.lease, r.n) for r in target]
        counts_a, counts_b = Counter(sent), Counter(received)
        kv("wire_missing", sum((counts_a - counts_b).values()))
        kv("wire_extra", sum((counts_b - counts_a).values()))
        kv("mux_duplicates", len(sent) - len(counts_a))
        kv("dispatch_duplicates", len(received) - len(counts_b))
        covered = set()
        merged = 0
        for row in mux:
            if row.event == "mux_entry":
                continue
            if not (row.first in by_id and row.last in by_id and
                    row.last - row.first + 1 == row.count and row.count > 0):
                raise ValueError("ambiguous capture span")
            ids = range(row.first, row.last + 1)
            if any(n in covered for n in ids):
                raise ValueError("overlapping capture spans")
            covered.update(ids)
            merged += row.count - 1
        delivered = sum(row.count for row in mux if (row.lease, row.n) in counts_b)
        kv("capture_missing", expected - delivered)
        kv("coalesced", merged)
        if len(sent) != len(counts_a) or sent != received:
            raise ValueError("wire sequence missing, duplicated, extra or reordered")
        if any(b.mono < a.mono for a, b in zip(target, target[1:])):
            raise ValueError("dispatch chronology")
        last_seq = {}
        next_capture = captures[0].n
        samples = []
        entries = 0
        for frame, dispatch in zip(mux, target):
            prev = last_seq.get(frame.lease)
            if prev is not None and frame.n != prev + 1:
                raise ValueError("noncontiguous lease sequence")
            last_seq[frame.lease] = frame.n
            if frame.event == "mux_entry":
                if dispatch.event != "dispatch_entry":
                    raise ValueError("unmatched MoveTo")
                entries += 1
                continue
            if dispatch.event != "dispatch" or frame.first != next_capture:
                raise ValueError("unmapped, overlapping or ambiguous capture span")
            span = [by_id[n] for n in range(frame.first, frame.last + 1)]
            if any(r.lease not in ("-", frame.lease) or r.mono > frame.mono for r in span):
                raise ValueError("capture/lease mismatch or mux before capture")
            # Every member of a merge is charged the delay of its oldest capture.
            delay = dispatch.utc - span[0].utc
            if any(dispatch.utc < r.utc for r in span):
                raise ValueError("negative cross-host latency")
            samples.extend((r.utc, dispatch.utc, delay) for r in span)
            next_capture = frame.last + 1
        kv("leases", len(last_seq))
        kv("entry_frames", entries)
        if len(samples) != expected:
            raise ValueError("undelivered captures")
        if transfer_window:
            start, end = map(int, transfer_window)
            if start >= end:
                raise ValueError("invalid transfer UTC window")
            samples = [s for s in samples if start + epsilon <= s[0] and s[1] <= end - epsilon]
        kv("latency_samples", len(samples))
        if not samples:
            raise ValueError("no complete events in measurement window")
        delays = sorted(s[2] for s in samples)
        for q in (50, 95, 99):
            value = delays[math.ceil(len(delays) * q / 100) - 1]
            kv("p%d_ns" % q, value)
            if q == 95:
                kv("p95_plus_epsilon_ns", value + epsilon)
        kv("latency_max_ns", delays[-1])
        kv("correlation", "complete")
        return 0
    except (OSError, ValueError, TypeError, AttributeError) as error:
        kv("reason", str(error))
        kv("correlation", "inconclusive")
        return 1


if __name__ == "__main__":
    c, *a = sys.argv[1:]
    sys.exit(
        {
            "wait-first": cmd_wait_first,
            "wait-rec": cmd_wait_rec,
            "wait-lat": cmd_wait_lat,
            "freeze-a": cmd_freeze_a,
            "freeze-b": cmd_freeze_b,
            "latency": cmd_latency,
            "keyboard": cmd_keyboard,
            "verify-copy": cmd_verify_copy,
            "cross-host": cmd_cross_host,
            "wait-stable": cmd_wait_stable,
            "xfer-watch": cmd_xfer_watch,
            "xfer-window": cmd_xfer_window,
        }[c](*a)
        or 0
    )

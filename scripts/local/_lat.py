#!/usr/bin/env python3
"""Pembantu analisis log latensi / rekaman (dipanggil freeze.sh dan latency.sh). Keluaran: key=value."""
import json, os, sys, time


def lat(path):
    """Baris log latensi -> [(ns, lease, kind, n)] (berkas bisa belum ada)."""
    out = []
    try:
        for line in open(path):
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
        for line in open(path):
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


def cmd_wait_stable(log, kind, timeout, stable, expected):
    """Selesai bila jumlah baris `kind` >= expected dan diam `stable` detik, atau diam lama (3x stable)."""
    deadline, stable, expected = time.time() + float(timeout), float(stable), int(expected)
    last, since = -1, time.time()
    while time.time() < deadline:
        n = sum(1 for r in lat(log) if r[2] == kind)
        if n != last:
            last, since = n, time.time()
        idle = time.time() - since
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


def cmd_latency(alat, blat, recp, n_expected, x0=None, x1=None):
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
            kv("latency_during_transfer_p99_ms", ms(pct(win, 99)))
            kv("latency_during_transfer_max_ms", ms(max(win)))
    # burst: dispersi tiba di sumber (input_in) vs lama seluruh pemutaran
    span_in = ins[k - 1][0] - ins[0][0]
    kv("input_in_span_ms", ms(span_in))
    kv("dispatched_span_ms", ms(d[k - 1][0] - d[0][0]))
    if k > 1:
        kv("service_us_per_event", round((d[k - 1][0] - d[0][0]) / (k - 1) / 1000, 1))
    kv("first_input_ns", ins[0][0])
    kv("last_dispatched_ns", d[k - 1][0])
    return 0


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
            "wait-stable": cmd_wait_stable,
            "xfer-watch": cmd_xfer_watch,
            "xfer-window": cmd_xfer_window,
        }[c](*a)
        or 0
    )

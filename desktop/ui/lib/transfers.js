const STALL_MS = 3000; // tanpa kemajuan selama ini: laju tidak ditampilkan
const SAMPLE_MS = 500; // average multiple engine ticks, not bursts of duplicate IPC events
const TERMINAL = new Set(["done", "failed", "declined", "cancelled"]);
const ACTIVE = new Set(["queued", "preparing", "offered", "accepted", "running", "suspended", "verified", "conflict"]);

export const isTerminal = (t) => TERMINAL.has(t.state?.type);
export const isActive = (t) => ACTIVE.has(t.state?.type);
export const transferSignature = (t) => JSON.stringify([t.direction, t.peer, t.counterparty, t.origin?.device, t.relay, t.label, t.total, t.state, t.review?.token]);
export const needsAnswer = (t) => t.direction === "receive" && t.state?.type === "offered";
export const needsAction = (t) => needsAnswer(t) || t.state?.type === "conflict";
// Under way without waiting for an answer on this computer.
export const isOngoing = (t) => isActive(t) && !needsAction(t);

export function fmtBytes(n) {
  if (!Number.isFinite(n) || n < 0) return "0 B";
  const u = ["B", "KB", "MB", "GB", "TB"];
  let i = 0;
  let v = n;
  while (v >= 1024 && i < u.length - 1) { v /= 1024; i++; }
  return `${i === 0 ? v : v.toFixed(1)} ${u[i]}`;
}

function remainingTime(seconds) {
  const secs = Math.ceil(seconds);
  if (secs < 60) return `${secs}s`;
  if (secs < 3600) return `${Math.floor(secs / 60)}m${secs % 60 ? ` ${secs % 60}s` : ""}`;
  const minutes = Math.ceil(seconds / 60);
  if (minutes >= 24 * 60) return `${Math.ceil(minutes / 1440)}d`;
  return `${Math.floor(minutes / 60)}h${minutes % 60 ? ` ${minutes % 60}m` : ""}`;
}

const withoutFileActions = (t) => ({ ...t, can_reveal: false, can_drag: false });

// Satu pelacak per panel. Snapshot milik store tetap utuh. Waktu dari pemanggil
// selalu monoton agar perubahan jam sistem tidak memengaruhi tenggat dan laju.
export function createTransferTracker() {
  const rates = new Map();
  const deadlines = new Map();
  const dismissed = new Map();
  const reusedIds = new Map();

  function sampleRate(t, now) {
    const prev = rates.get(t.offer);
    if (t.state?.type !== "running" || !Number.isFinite(t.done) || t.done < 0 || (t.total > 0 && t.done >= t.total)) {
      rates.delete(t.offer);
    } else if (!prev || t.done < prev.done || now - prev.t > STALL_MS) {
      rates.set(t.offer, { done: t.done, t: now, rate: null });
    } else if (t.done > prev.done && now - prev.t >= SAMPLE_MS) {
      const sample = 1000 * (t.done - prev.done) / (now - prev.t);
      prev.rate = prev.rate === null ? sample : .6 * prev.rate + .4 * sample;
      prev.done = t.done;
      prev.t = now;
    }
  }

  function estimate(t, now) {
    const sample = rates.get(t.offer);
    const left = sample?.rate ? sample.t + STALL_MS - now : -1;
    if (left < 0) return { text: "", wake: Infinity };
    const speed = sample.rate < 1 ? "<1 B" : fmtBytes(Math.round(sample.rate));
    let text = `${speed}/s`;
    if (Number.isFinite(t.total) && t.total > 0) {
      text += ` · About ${remainingTime((t.total - t.done) / sample.rate)} left`;
    }
    return { text, wake: left };
  }

  // Hanya snapshot penuh yang mengukur waktu tersisa. Snapshot yang terlambat
  // tidak boleh memperpanjang hitung mundur pada fase yang sama.
  function stamp(t, now) {
    if (!needsAction(t) || !Number.isFinite(t.answer_in_ms)) {
      deadlines.delete(t.offer);
      return;
    }
    const prev = deadlines.get(t.offer);
    const phase = t.state.type;
    const at = now + t.answer_in_ms;
    deadlines.set(t.offer, { phase, at: prev?.phase === phase ? Math.min(at, prev.at) : at });
  }

  function snapshot(state, now) {
    const transfers = state.transfers ?? [];
    const live = new Set();
    for (const t of transfers) {
      live.add(t.offer);
      if (reusedIds.has(t.offer) || dismissed.has(t.offer)) {
        const sig = transferSignature(t);
        if (reusedIds.get(t.offer) !== sig) reusedIds.delete(t.offer);
        if (!isTerminal(t) || dismissed.get(t.offer) !== sig) dismissed.delete(t.offer);
      }
      stamp(t, now);
      sampleRate(t, now);
    }
    for (const map of [rates, deadlines, dismissed, reusedIds]) {
      for (const id of map.keys()) if (!live.has(id)) map.delete(id);
    }
    // Store dapat memancarkan ulang catatan lama saat izin OS berubah.
    if (!reusedIds.size) return state;
    return { ...state, transfers: transfers.map(t => reusedIds.has(t.offer) ? withoutFileActions(t) : t) };
  }

  function event(state, payload, now) {
    if (!payload || !Array.isArray(state?.transfers) || reusedIds.has(payload.offer)) return null;
    const index = state.transfers.findIndex(t => t.offer === payload.offer);
    if (index < 0) return null;
    const current = state.transfers[index];
    let next;
    if (isTerminal(current) && payload.state && !isTerminal(payload)) {
      // ID dipakai ulang. Jangan gabungkan tawaran baru dengan identitas lama
      // atau izinkan akses berkas lama sampai snapshot memastikan identitasnya.
      reusedIds.set(current.offer, transferSignature(current));
      if (!current.can_reveal && !current.can_drag) return null;
      next = withoutFileActions(current);
    } else {
      // Hak menyeret berkas hanya berasal dari bukti penerimaan lokal lengkap.
      const { type, can_drag, ...patch } = payload;
      const changed = patch.state !== undefined && JSON.stringify(patch.state) !== JSON.stringify(current.state);
      if (changed) {
        patch.can_drag = false;
        if (!Object.hasOwn(patch, "can_reveal")) patch.can_reveal = false;
        // A later retry may use the same ID with a fresh accepted state.
        if (!Object.hasOwn(patch, "destination_progress")) patch.destination_progress = null;
      }
      next = { ...current, ...patch };
    }
    if (!needsAction(next) || deadlines.get(next.offer)?.phase !== next.state.type) deadlines.delete(next.offer);
    if (!isTerminal(next)) dismissed.delete(next.offer);
    sampleRate(next, now);
    const transfers = state.transfers.slice();
    transfers[index] = next;
    return { ...state, transfers };
  }

  function dismiss(transfers, offers) {
    const ids = new Set(offers);
    for (const t of transfers ?? []) {
      if (ids.has(t.offer) && isTerminal(t)) dismissed.set(t.offer, transferSignature(t));
    }
  }

  const deadline = (offer) => deadlines.get(offer)?.at;
  function visible(transfers) {
    return (transfers ?? []).filter(t => !dismissed.has(t.offer)).sort((a, b) =>
      Number(needsAction(b)) - Number(needsAction(a))
      || (deadline(a.offer) ?? Infinity) - (deadline(b.offer) ?? Infinity)
      || Number(needsAnswer(b)) - Number(needsAnswer(a))
      || Number(isTerminal(a)) - Number(isTerminal(b)));
  }

  return { snapshot, event, visible, dismiss, deadline, estimate };
}

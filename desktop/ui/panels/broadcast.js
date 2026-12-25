import { connectionIssue, deviceLabel } from "../lib/device-label.js";
import { displayIndex } from "../lib/displays.js";
import { broadcastReceivers, sessionView } from "../lib/session.js";
import { captureFailed, captureIssue, missingControlPermission, needsWaylandEdge, waylandCaptureReason } from "../lib/control.js";
import { matrixOs, renderSupportLabel, supportFor, supportNotice } from "../lib/support.js";
import { element } from "../lib/dom.js";

const MODES = [
  ["keyboard", "Keyboard"],
  ["pointer", "Mouse"],
  ["both", "Keyboard and mouse"],
];

/** Monitor pilihan hilang. Masih ada monitor lain: pilih ulang. Tanpa monitor sama sekali,
 *  pemilihnya kosong dan nonaktif, jadi arahkan ke tindakan yang memang tersedia. Dipakai
 *  bersama oleh petunjuk tombol Mulai dan pengumuman, supaya keduanya tidak bertentangan. */
function lostMonitorText(p) {
  return p.monitors?.length
    ? `The selected monitor for ${p.name} is no longer available. Choose another monitor or deselect the computer.`
    : `No monitors are detected on ${p.name}. Deselect the computer or reconnect its monitor.`;
}

export function unavailableReason(p) {
  const issue = connectionIssue(p);
  if (issue) return issue;
  const missing = [];
  if (!p.their_perms?.control) missing.push("control");
  if (!p.their_perms?.broadcast) missing.push("broadcasting");
  if (missing.length) return `On ${p.name}, open Devices and allow ${missing.join(" and ")} for this computer.`;
  if (Array.isArray(p.caps) && (!p.caps.includes("control_target") ||
      (!p.caps.includes("broadcast_target") && (p.session || !p.caps.includes("pointer_absolute")))))
    return `${p.name} cannot receive Broadcast in this session. Check input access on that computer.`;
  if (!p.monitors?.length) return "No monitor detected";
  return null;
}

export function mount(root, ctx) {
  const doc = root.ownerDocument;
  const el = (tag, text, attrs) => element(doc, tag, attrs, text);

  const labeledState = (s) => s && { ...s, peers: (s.peers ?? []).map((p) => ({ ...p, name: deviceLabel(s, p.id) })) };
  let state = labeledState(ctx.state?.get?.());
  // A monitor ID stays meaningful across list reordering within one connection.
  const chosen = new Map();
  const choose = (p, monitor) => chosen.set(p.id, { monitor, session: p.session });
  const needsReview = p => p.online && chosen.get(p.id)?.monitor === null;
  const reviewHint = p => chosen.get(p.id)?.reconnected && p.monitors?.length
    ? `${p.name} reconnected. Select a monitor again or deselect the computer.`
    : lostMonitorText(p);
  let mode = "both";
  // Mark a device as removed only if it was requested and then seen receiving input.
  let started = new Set();
  const seen = new Set();
  let busy = null;
  let message = "";
  let lastLost = ""; // pengumuman monitor hilang terakhir
  let lostNotice = 0; // identitas pemberitahuan shell untuk pengumuman itu

  const peers = () => state?.peers ?? [];
  const active = () => state?.focus?.mode === "broadcast";
  // Older snapshots can contain only an ID. Keep the receiver visible but
  // never invent a monitor index when the engine didn't provide one.
  const members = () => (state?.focus?.members ?? []).map(m => typeof m === "string" ? { peer: m } : m);
  // The shell may instead offer Take back control for incoming shared input.
  const sessionReturn = () => active() && sessionView(state, ctx.os).kind === "broadcast"
    ? doc.querySelector("[data-session-return]") : null;
  let wasActive = active();
  let waiting = null;
  let previousEnd = 0;
  // A successful stop command only queues the stop. Wait for the controller's
  // completion before another start can reuse the old completion counter.
  const showStop = () => active() || !!waiting && (!waiting.stopping || !busy || busy.expired);
  const finished = () => (state?.broadcast_finished ?? 0) > previousEnd;
  const ownsStop = () => !dead && active() && sessionView(state, ctx.os).kind === "broadcast";

  // Anggota yang bisa dikirim: dipilih DAN masih tersedia.
  const selectedTargets = () => peers().filter((p) => chosen.has(p.id) && !unavailableReason(p))
    .map((p) => ({ peer: p.id, monitor: p.monitors.findIndex((m) => m.id === chosen.get(p.id).monitor) }));
  function startBlock() {
    if (state?.session_blocked) return "Broadcast needs an active, unlocked desktop.";
    if (state?.controlled_by?.peer || state?.shared_controllers?.length) return "Take back control before starting Broadcast.";
    const issue = captureIssue(state);
    if (issue) return issue;
    if (needsWaylandEdge(state)) return waylandCaptureReason(state) ||
      "Wayland needs an active input session. Cross a connected screen edge before starting Broadcast.";
    const permission = missingControlPermission(state, ctx.os);
    if (permission) return `Allow ${permission} on this Mac before starting Broadcast.`;
    if (Array.isArray(state?.backends?.caps) && !state.backends.caps.includes("control_source"))
      return "This computer cannot capture input. Check system permissions before starting Broadcast.";
    return "";
  }
  const canStart = (targets) => state?.me?.controller === true && !startBlock() && !busy && !waiting && !active()
    && targets.length > 0 && targets.length === chosen.size && targets.every((t) => t.monitor >= 0);

  // Teks yang sama berturut-turut diberi/dilepas NBSP di akhir supaya aria-live tetap diumumkan ulang.
  let lastAnnouncement = "";
  let delayNotice;
  function clearDelay() {
    if (delayNotice) ctx.dismiss_notice?.(delayNotice);
    delayNotice = null;
  }
  function say(t, delay = false) {
    if (dead) return;
    clearDelay();
    message = t;
    const notice = ctx.notify?.(t);
    if (delay) delayNotice = notice;
    // Starting a retry clears the visible error before the next reply.
    lastAnnouncement = lastAnnouncement === t ? `${t}\u00a0` : t;
    msgLive.textContent = lastAnnouncement;
    render();
  }
  function forget() {
    clearDelay();
    clearTimeout(busy?.timer);
    clearTimeout(waiting?.timer);
    busy = waiting = null;
    started.clear();
    seen.clear();
  }

  // Pengumuman mengikuti keadaan terkini pilihan yang perlu diperbaiki, sama dengan petunjuk
  // tombol Mulai: berubah bila monitor terakhir ikut hilang, hilang bila pengguna sudah
  // memilih monitor pengganti atau membatalkan pilihan perangkat.
  function refreshLost() {
    const lostNow = active() ? "" : peers().filter(needsReview).map(reviewHint).join(" ");
    if (lostNow && lostNow !== lastLost) {
      message = lostNow;
      lostNotice = ctx.notify?.(message) ?? 0;
    } else if (!lostNow && lastLost) {
      if (message === lastLost) message = "";
      // Pilihan sudah diperbaiki: tarik pemberitahuan itu (bukan pemberitahuan lain yang lebih baru).
      ctx.dismiss_notice?.(lostNotice);
      lostNotice = 0;
    }
    lastLost = lostNow;
  }

  async function start() {
    const targets = selectedTargets();
    if (dead || !canStart(targets)) return;
    forget();
    previousEnd = state?.broadcast_finished ?? 0;
    const members = targets.map(target => {
      const { session, monitor } = chosen.get(target.peer);
      return session ? { ...target, review: { session, monitor_id: monitor } } : target;
    });
    // An IPC acknowledgement can lag behind the first focus change, or
    // never arrive. Let the user cancel from dispatch until the engine
    // reports a session or a terminal decision. Never start automatically.
    const request = waiting = {};
    started = new Set(targets.map(m => m.peer));
    message = "";
    request.timer = setTimeout(() => {
      if (waiting === request && !busy) {
        say("Still waiting for confirmation. Choose Cancel Broadcast to stop the request.", true);
      }
    }, 5000);
    request.timer.unref?.();
    render();
    try {
      await ctx.ipc.invoke("broadcast_start", { members, mode });
    } catch (e) {
      if (waiting !== request) return;
      // A validation error never reached the controller, so no completion
      // counter will follow. Account for either order of the two replies.
      if (request.stopping) {
        forget();
        say("Broadcast cancelled.");
      } else if (busy && !busy.expired) request.rejected = true;
      else {
        forget();
        say(`Failed: ${e?.message ?? e?.code ?? "unknown error"}`);
      }
    }
  }

  async function stop() {
    if (dead || (!active() && !waiting) || (busy && !busy.expired)) return;
    clearTimeout(waiting?.timer);
    clearDelay();
    const request = busy = {
      expired: false, finished: state?.broadcast_finished ?? 0, recovering: true, label: "Stopping Broadcast…",
    };
    message = request.label;
    request.timer = setTimeout(() => {
      if (busy !== request) return;
      if (waiting?.rejected) {
        forget();
        return say("Broadcast cancelled.");
      }
      request.expired = true;
      say("Stop not confirmed. Check the other computers and try stopping Broadcast again.", true);
      // A terminal snapshot may have been missed. Recheck once without
      // sending another command. A newer state event wins over this read.
      ctx.state?.refresh?.().catch(() => {});
    }, 5000);
    request.timer.unref?.();
    render();
    try {
      await ctx.ipc.invoke("broadcast_stop");
      if (busy !== request) return;
      if (waiting?.rejected) {
        forget();
        return say("Broadcast cancelled.");
      }
      if (waiting) waiting.stopping = true;
      started.clear();
      seen.clear();
      if (!request.expired) message = "Stop requested. Waiting for Broadcast to end.";
      render();
    } catch (e) {
      if (busy !== request) return;
      clearTimeout(request.timer);
      busy = null;
      if (waiting?.rejected) forget();
      say(`Failed: ${e?.message ?? e?.code ?? "unknown error"}`);
    }
  }

  function memberStatus(p, member) {
    const why = unavailableReason(p);
    if (active()) {
      if (!p.online) return ["unavailable", why];
      if (member) return why ? ["unavailable", why] : ["ready", "Receiving broadcast"];
      if (started.has(p.id) && seen.has(p.id)) return ["removed", "Disconnected from broadcast"];
      if (state.focus.evicted?.includes(p.id)) return ["removed", "No longer in Broadcast"];
      if (started.has(p.id) && !why) return ["pending", "Requested · Not active"];
    }
    return why ? ["unavailable", why] : ["ready", active() ? "Not receiving broadcast" : ""];
  }

  function row(p, member, index, displays) {
    const [status, note] = memberStatus(p, member);
    const ready = status === "ready";
    const li = el("li", undefined, { "data-peer": p.id, "data-status": status });
    const label = el("label");
    const box = el("input", undefined, { type: "checkbox", "aria-label": `Select ${p.name}`, "data-fk": `b:${p.id}|pick` });
    box.checked = active() ? !!member : chosen.has(p.id);
    if ((!ready && !chosen.has(p.id)) || active() || busy || waiting) box.setAttribute("disabled", "");
    box.addEventListener("change", (e) => {
      if (dead || !root.contains(box) || active() || busy || waiting) return;
      if (e.target.checked && ready) choose(p, p.monitors[0].id);
      else chosen.delete(p.id);
      refreshLost();
      render();
    });
    label.append(box, el("strong", p.name));
    li.append(label);
    // Keep the available screen count visible before a computer is selected.
    // Its monitor picker becomes actionable only after selection.
    const n = p.monitors?.length;
    const detail = note || (!box.checked && n ? `${n} monitor${n === 1 ? "" : "s"}` : "");
    if (detail) {
      const id = `bc-status-${index}`;
      li.append(el("span", detail, { id, class: "member-status" }));
      box.setAttribute("aria-describedby", id);
    }
    // Offline snapshots can carry the previous connection's monitors.
    if (!p.online || p.pending_pair || (member && !Number.isInteger(member.monitor))) return li;

    const sel = el("select", undefined, { "aria-label": `Monitor for ${p.name}`, "data-fk": `b:${p.id}|monitor` });
    const cur = member ? member.monitor : chosen.has(p.id)
      ? (p.monitors ?? []).findIndex((m) => m.id === chosen.get(p.id).monitor) : 0;
    if (cur < 0) sel.append(el("option", "Select a monitor…", { value: "", disabled: "", selected: "" }));
    (p.monitors ?? []).forEach((m, i) => {
      // The IPC target is peer-local. The label matches Show monitor numbers.
      const number = displays.number(p.id, m.id);
      const o = el("option", `${number ? "Monitor " + number : "Monitor"}${m.primary ? " (primary)" : ""} · ${m.w} × ${m.h}`, { value: String(i) });
      if (i === cur) o.setAttribute("selected", "");
      sel.append(o);
    });
    if (member && !p.monitors?.[cur]) sel.append(el("option", "Monitor unavailable", { value: String(cur) }));
    sel.value = cur < 0 ? "" : String(cur);
    if (!ready || active() || busy || waiting || !chosen.has(p.id)) sel.setAttribute("disabled", "");
    sel.addEventListener("change", (e) => {
      if (dead || !root.contains(sel) || !ready || active() || busy || waiting || !e.target.value) return;
      const monitor = p.monitors?.[Number(e.target.value)];
      if (chosen.has(p.id) && monitor) { choose(p, monitor.id); refreshLost(); render(); }
    });
    if (sel.children.length) li.append(sel);
    return li;
  }

  // Kerangka tetap: judul dan wilayah aria-live dibuat sekali; hanya isi `body` yang dibangun ulang.
  const stateLive = el("p", "", { "aria-live": "polite", "data-role": "state" });
  const ctrlHint = el("p", "Turn on “Control other computers” to start broadcasting. ", {
    class: "broadcast-hint",
    "data-role": "controller-hint",
    hidden: "",
  });
  const openSettings = el("button", "Open Settings", { type: "button" });
  openSettings.addEventListener("click", () => ctx.show("settings", { control: true }));
  ctrlHint.append(openSettings);
  const body = el("div");
  const msgLive = el("p", "", { "aria-live": "polite", "data-role": "message" });
  const support = el("span", "", { class: "ui-badge", "data-role": "support", "data-support": "broadcast" });
  const frame = [support, stateLive, ctrlHint, body, msgLive];
  const setText = (e, t) => { if (e.textContent.replace(/\u00a0$/, "") !== t) e.textContent = t; };
  let lastSig = null;
  let dead = false; // N3-1: IPC yang selesai setelah unmount tidak boleh memasang kerangka lagi

  // Fokus pulih ke kontrol setara; bila kontrol itu kini `disabled` (tak bisa difokus), ke tombol
  // Mulai/Berhenti yang relevan (keduanya aria-disabled, selalu bisa difokus).
  function render() {
    if (dead) return;
    const a = doc.activeElement;
    // N3-2: fokus di luar panel ini bukan urusan panel ini.
    const key = a && root.contains(a) ? a.getAttribute?.("data-fk") ?? null : null;
    draw();
    ctx.updateBroadcastStop?.();
    if (!key) return;
    const all = [...root.querySelectorAll("[data-fk]")];
    let b = all.find((e) => e.getAttribute("data-fk") === key);
    if (!b || b.hidden || b.hasAttribute("disabled")) {
      b = (active() && sessionReturn()) || all.find((e) => e.getAttribute("data-fk") === (showStop() ? "stop" : "start"));
    }
    if (b && doc.activeElement !== b) b.focus?.({ preventScroll: true });
  }

  function draw() {
    renderSupportLabel(support, supportNotice(state?.support, supportFor(state?.support, {
      os: matrixOs(state?.backends, ctx.os), role: "controller", feature: "broadcast",
    })));
    if (root.children[0] !== frame[0]) root.replaceChildren(...frame);
    const receivers = active() ? broadcastReceivers(state) : new Set();
    const count = receivers.size;
    const currentMode = active() ? state.focus.broadcast_mode : mode;
    const inputName = MODES.find(([v]) => v === currentMode)?.[1];
    const status = count ? `Broadcasting to ${count} computer${count === 1 ? "" : "s"}` : "Starting Broadcast";
    // The shell already announces confirmed receivers and mode. Keep the
    // panel summary when it also explains an outstanding request count.
    stateLive.hidden = active() && sessionReturn()?.hidden === false && (!started.size || started.size === count);
    setText(stateLive, active()
      ? [status, inputName, started.size ? `${started.size} requested` : ""].filter(Boolean).join(" · ")
      : waiting?.stopping ? "Stopping Broadcast…"
      : waiting ? "Waiting for the computers to join Broadcast…"
      : "Send keyboard or mouse input to multiple computers at once.");
    ctrlHint.hidden = state?.me?.controller !== false;
    setText(msgLive, message);
    // Snapshot yang tidak mengubah isi tidak membangun ulang kontrol (dropdown terbuka, klik, fokus aman).
    const displays = displayIndex(state);
    const sig = JSON.stringify([peers().map((p) => [p.id, p.name, p.online, p.pending_pair, p.their_perms?.control, p.their_perms?.broadcast, p.session, unavailableReason(p), p.monitors,
      p.monitors?.map(m => displays.number(p.id, m.id))]),
      state?.me?.controller, state?.controlled_by?.peer, !!state?.session_blocked, !!sessionReturn(),
      startBlock(),
      active() ? state.focus : null, [...chosen], mode, !!busy, !!busy?.expired, !!waiting, !!waiting?.stopping, [...started], [...seen]]);
    if (sig === lastSig) return;
    lastSig = sig;

    const list = el("ul", undefined, { "aria-labelledby": "bc-targets" });
    const ps = peers();
    if (!ps.length) {
      const empty = el("li", undefined, { class: "ui-empty", "data-centered": "" });
      empty.append(el("span", undefined, { class: "ui-empty-art", "aria-hidden": "true" }),
        el("strong", "No paired computers yet."));
      const add = el("button", "Connect a computer", { type: "button" });
      add.addEventListener("click", () => ctx.show("connect", { start: true }));
      empty.append(add);
      list.append(empty);
    }
    const confirmed = new Map(members().filter(m => receivers.has(m.peer)).map(m => [m.peer, m]));
    ps.forEach((p, index) => list.append(row(p, confirmed.get(p.id), index, displays)));
    const targetsCard = el("section", undefined, { class: "panel-group", "aria-labelledby": "bc-targets" });
    targetsCard.append(el("h2", "Target computers", { id: "bc-targets", class: "group-title", "data-icon": "devices" }), list);
    if (ps.length && ps.every(p => !p.online) && !active() && !waiting) {
      const devices = el("button", "Open Devices", { type: "button", "data-fk": "devices" });
      devices.addEventListener("click", () => ctx.show("devices"));
      targetsCard.append(devices);
    }

    const modeSel = el("select", undefined, { id: "bc-mode", "data-fk": "mode" });
    for (const [v, t] of MODES) {
      const o = el("option", t, { value: v });
      if (v === currentMode) o.setAttribute("selected", "");
      modeSel.append(o);
    }
    if (!currentMode) modeSel.append(el("option", "Unknown", { value: "" }));
    modeSel.value = currentMode ?? "";
    if (active() || busy || waiting) modeSel.setAttribute("disabled", "");
    modeSel.addEventListener("change", (e) => {
      if (dead || !root.contains(modeSel) || active() || busy || waiting || !MODES.some(([v]) => v === e.target.value)) return;
      mode = e.target.value;
      render();
    });
    const modeField = el("div", undefined, { class: "broadcast-mode" });
    modeField.append(el("label", "Input to broadcast", { for: "bc-mode" }), modeSel);

    // aria-disabled, bukan disabled: tombol tetap bisa difokus sehingga fokus keyboard tidak jatuh ke body.
    const off = (b) => b.getAttribute("aria-disabled") === "true";
    const targets = selectedTargets();
    const startLabel = canStart(targets)
      ? `Start ${inputName.toLowerCase()} broadcast to ${targets.length} computer${targets.length === 1 ? "" : "s"}`
      : "Start broadcast";
    const go = el("button", startLabel, { type: "button", class: "ui-primary", "data-action": "start", "data-fk": "start" });
    go.hidden = showStop();
    if (!canStart(targets)) go.setAttribute("aria-disabled", "true");
    // Alasan tombol Mulai nonaktif; pengendali mati sudah dijelaskan petunjuk di atas.
    const lostSel = peers().filter(needsReview);
    const unavailable = peers().filter((p) => chosen.has(p.id) && unavailableReason(p));
    const block = startBlock();
    const why = active() || busy || waiting || state?.me?.controller !== true ? ""
      : block && (targets.length || !needsWaylandEdge(state) || captureIssue(state)) ? block
      : lostSel.length ? lostSel.map(reviewHint).join(" ")
      : unavailable.length ? `Deselect unavailable devices to continue. ${unavailable.map((p) => `${p.name}: ${unavailableReason(p)}`).join(" ")}`
      : targets.length ? ""
      : !peers().length ? "Connect a computer first, then select it here."
      : peers().every(unavailableReason) ? "No computer is ready yet. Check each computer for details."
      : "Select at least one available target computer.";
    const whyEl = el("p", why, { class: "broadcast-hint", id: "bc-start-why", "data-role": "start-why" });
    whyEl.hidden = !why;
    if (why) go.setAttribute("aria-describedby", "bc-start-why");
    go.addEventListener("click", () => { if (sig === lastSig && root.contains(go) && !off(go)) start(); });
    const no = el("button", waiting ? "Cancel Broadcast" : "Stop Broadcast", { type: "button", "data-action": "stop", "data-fk": "stop" });
    no.hidden = !showStop();
    if (busy && !busy.expired && !no.hidden) no.setAttribute("aria-busy", "true");
    if (no.hidden || (busy && !busy.expired)) no.setAttribute("aria-disabled", "true");
    no.addEventListener("click", () => { if (sig === lastSig && root.contains(no) && !off(no)) stop(); });
    const actions = el("div", undefined, { class: "broadcast-actions" });
    actions.append(go);
    // The shell's return button is still hidden before the first snapshot.
    if (waiting || !sessionReturn()) actions.append(no);
    const controlsCard = el("section", undefined, { class: "panel-group", "aria-labelledby": "bc-review" });
    const review = el("ul", undefined, { "data-broadcast-review": "", "aria-labelledby": "bc-review" });
    const destinations = active() ? [...confirmed.values()] : targets.filter(m => m.monitor >= 0);
    for (const target of destinations) {
      const peer = ps.find(p => p.id === target.peer);
      const screen = Number.isInteger(target.monitor) && peer?.monitors?.[target.monitor];
      const number = screen && displays.number(target.peer, screen.id);
      const monitor = number ? ` · Monitor ${number}` : "";
      const item = el("li");
      const preview = el("span", undefined, { class: "broadcast-screen", "aria-hidden": "true" });
      if (screen && screen.h > screen.w) preview.setAttribute("data-portrait", "");
      if (number) preview.setAttribute("data-number", String(number));
      item.append(preview, el("strong", (peer?.name ?? "Unknown computer") + monitor));
      review.append(item);
    }
    review.hidden = !destinations.length;
    const title = active() ? `Receiving input (${count})` : `Review selection (${chosen.size})`;
    if (active() && count) {
      controlsCard.setAttribute("data-broadcast-live", "");
      // Nothing else on this page takes focus while Broadcast runs, and WebKit
      // needs a focused element to scroll with the keyboard.
      controlsCard.setAttribute("tabindex", "0");
      controlsCard.setAttribute("data-fk", "live");
    }
    controlsCard.append(el("h2", title, { id: "bc-review", class: "group-title", "data-icon": "broadcast" }), modeField, review);
    if (destinations.length && currentMode !== "pointer") {
      controlsCard.append(el("p", "Avoid typing passwords while broadcasting.", { class: "broadcast-caution" }));
    }
    controlsCard.append(actions, whyEl);
    if (why && why === captureIssue(state) && captureFailed(state)) {
      const retry = el("button", "Open input settings", { type: "button", "data-fk": "capture", "data-action": "capture" });
      retry.addEventListener("click", () => { if (sig === lastSig && !dead) ctx.show("settings", { capture: true }); });
      controlsCard.append(retry);
    }

    const grid = el("div", undefined, { class: "broadcast-grid" });
    grid.append(targetsCard, controlsCard);
    body.replaceChildren(grid);
  }

  render();
  return {
    stopActive: () => ownsStop() ? stop() : undefined,
    pendingStop: () => busy && ownsStop() ? busy : null,
    update(s) {
      if (dead) return;
      state = labeledState(s);
      for (const [id, selection] of chosen) {
        const p = peers().find((x) => x.id === id);
        // Never start a smaller broadcast silently after a device is forgotten.
        if (!p && !active()) {
          chosen.clear();
          message = "A selected computer is no longer paired. Select the broadcast targets again.";
          break;
        } else if (!p) chosen.delete(id);
        else if (!p.online || (selection.session && p.session !== selection.session)) {
          chosen.set(id, { monitor: null, session: p.session, reconnected: true });
        } else if (selection.monitor !== null) {
          if (!p.monitors?.some(m => m.id === selection.monitor)) choose(p, null);
          else if (!selection.session && p.session) choose(p, selection.monitor);
        }
      }
      refreshLost();
      if (active()) {
        // Two broadcasts can appear in consecutive snapshots without
        // an idle frame. Never apply an earlier stop to the new session.
        if ((busy && (state.broadcast_finished ?? 0) > busy.finished) || (waiting && finished())) {
          forget();
          message = "";
        }
        clearTimeout(waiting?.timer);
        waiting = null;
        if (!wasActive && !busy) {
          clearDelay();
          message = "";
        }
        for (const id of broadcastReceivers(state)) seen.add(id);
      } else if (wasActive) {
        forget();
        chosen.clear();
        message = "Broadcast ended.";
      } else if (waiting && finished()) {
        // A quick denial can start and end between two engine snapshots.
        message = waiting.stopping || busy ? "Broadcast cancelled." : "No active Broadcast.";
        forget();
      }
      wasActive = active();
      render();
    },
    unmount() { dead = true; forget(); root.replaceChildren(); },
  };
}

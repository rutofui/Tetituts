import { deviceLabel } from "../lib/device-label.js";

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
    ? `The selected monitor for ${p.name} is no longer available. Choose another monitor or deselect the device.`
    : `No monitors are detected on ${p.name}. Deselect the device or reconnect its monitor.`;
}

export function unavailableReason(p) {
  if (!p.online) return "Disconnected";
  const missing = [];
  if (!p.their_perms?.control) missing.push("control");
  if (!p.their_perms?.broadcast) missing.push("broadcasting");
  if (missing.length) return `Allow ${missing.join(" and ")} for this computer on ${p.name}.`;
  if (!p.monitors?.length) return "No monitor detected";
  return null;
}

export function mount(root, ctx) {
  const doc = root.ownerDocument;
  const el = (tag, text, attrs = {}) => {
    const e = doc.createElement(tag);
    if (text !== undefined) e.textContent = text;
    for (const [k, v] of Object.entries(attrs)) e.setAttribute(k, v);
    return e;
  };

  const labeledState = (s) => s && { ...s, peers: (s.peers ?? []).map((p) => ({ ...p, name: deviceLabel(s, p.id) })) };
  let state = labeledState(ctx.state?.get?.());
  const chosen = new Map(); // peer -> ID monitor stabil; null bila perlu dipilih kembali
  let mode = "both";
  // "Dikeluarkan" = peer yang broadcast_start-nya BERHASIL dari panel ini (started) DAN pernah
  // terlihat di focus.members Broadcast ini (seen), lalu hilang darinya. Ingatan lokal, hanya tampilan.
  let started = new Set();
  const seen = new Set();
  let busy = false;
  let message = "";
  let lastLost = ""; // pengumuman monitor hilang terakhir
  let lostNotice = 0; // identitas pemberitahuan shell untuk pengumuman itu

  const peers = () => state?.peers ?? [];
  const active = () => state?.focus?.mode === "broadcast";
  const members = () => state?.focus?.members ?? [];
  let wasActive = active();

  // Anggota yang bisa dikirim: dipilih DAN masih tersedia.
  const selectedTargets = () => peers().filter((p) => chosen.has(p.id) && !unavailableReason(p))
    .map((p) => ({ peer: p.id, monitor: p.monitors.findIndex((m) => m.id === chosen.get(p.id)) }));
  const canStart = (targets) => state?.me?.controller === true && !busy && !active()
    && targets.length > 0 && targets.length === chosen.size && targets.every((t) => t.monitor >= 0);

  // Teks yang sama berturut-turut diberi/dilepas NBSP di akhir supaya aria-live tetap diumumkan ulang.
  function say(t) {
    if (dead) return;
    message = t;
    ctx.notify?.(t);
    msgLive.textContent = msgLive.textContent === t ? `${t}\u00a0` : t;
    render();
  }
  const forget = () => { started = new Set(); seen.clear(); };

  // Pengumuman mengikuti keadaan terkini pilihan yang perlu diperbaiki, sama dengan petunjuk
  // tombol Mulai: berubah bila monitor terakhir ikut hilang, hilang bila pengguna sudah
  // memilih monitor pengganti atau membatalkan pilihan perangkat.
  function refreshLost() {
    const lostNow = peers().filter((p) => p.online && chosen.get(p.id) === null).map(lostMonitorText).join(" ");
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

  async function call(cmd, args, okText) {
    if (dead) return false;
    busy = true;
    render();
    try {
      await ctx.ipc.invoke(cmd, args);
      if (dead) return false;
      busy = false;
      say(okText);
      return true;
    } catch (e) {
      if (dead) return false;
      busy = false;
      say(`Failed: ${e?.message ?? e?.code ?? "unknown error"}`);
      return false;
    }
  }

  function start() {
    const targets = selectedTargets();
    if (dead || !canStart(targets)) return;
    forget();
    void call("broadcast_start", { members: targets, mode }, "Broadcast request sent.").then((ok) => {
      if (dead || !ok) return;
      started = new Set(targets.map((m) => m.peer));
      render();
    });
  }

  function stop() {
    if (dead || busy) return;
    // Berhasil = Broadcast ini berakhir: lupakan penanda walau snapshot non-aktif tergabung (≤ 10 Hz).
    void call("broadcast_stop", undefined, "Broadcast stopped.").then((ok) => {
      if (dead || !ok) return;
      forget();
      render();
    });
  }

  function memberStatus(p, member) {
    const why = unavailableReason(p);
    if (active()) {
      if (member) return why ? ["unavailable", why] : ["ready", "Receiving broadcast"];
      if (started.has(p.id) && seen.has(p.id)) return ["removed", "Disconnected from broadcast"];
    }
    return why ? ["unavailable", why] : ["ready", active() ? "Not receiving broadcast" : ""];
  }

  function row(p) {
    const member = active() && members().find((m) => m.peer === p.id);
    const [status, note] = memberStatus(p, member);
    const ready = status === "ready";
    const li = el("li", undefined, { "data-peer": p.id, "data-status": status });
    const label = el("label");
    const box = el("input", undefined, { type: "checkbox", "aria-label": `Select ${p.name}`, "data-fk": `b:${p.id}|pick` });
    box.checked = active() ? !!member : chosen.has(p.id);
    if (!ready && !chosen.has(p.id) || active()) box.setAttribute("disabled", "");
    box.addEventListener("change", (e) => {
      if (e.target.checked && ready) chosen.set(p.id, p.monitors[0].id);
      else chosen.delete(p.id);
      refreshLost();
      render();
    });
    label.append(box, el("strong", p.name));
    li.append(label);
    if (note) li.append(el("span", note, { class: "member-status" }));

    const sel = el("select", undefined, { "aria-label": `Monitor for ${p.name}`, "data-fk": `b:${p.id}|monitor` });
    const cur = member ? member.monitor : chosen.has(p.id)
      ? (p.monitors ?? []).findIndex((m) => m.id === chosen.get(p.id)) : 0;
    if (cur < 0) sel.append(el("option", "Select a monitor…", { value: "", disabled: "", selected: "" }));
    (p.monitors ?? []).forEach((m, i) => {
      const o = el("option", `Monitor ${i + 1}${m.primary ? " (primary)" : ""} · ${m.w} × ${m.h}`, { value: String(i) });
      if (i === cur) o.setAttribute("selected", "");
      sel.append(o);
    });
    if (member && !p.monitors?.[cur]) sel.append(el("option", `Monitor ${cur + 1}`, { value: String(cur) }));
    sel.value = cur < 0 ? "" : String(cur);
    if (!ready || active() || !chosen.has(p.id)) sel.setAttribute("disabled", "");
    sel.addEventListener("change", (e) => {
      const monitor = p.monitors?.[Number(e.target.value)];
      if (chosen.has(p.id) && monitor) { chosen.set(p.id, monitor.id); refreshLost(); render(); }
    });
    if (sel.children.length) li.append(sel);
    return li;
  }

  // Kerangka tetap: judul dan wilayah aria-live dibuat sekali; hanya isi `body` yang dibangun ulang.
  const stateLive = el("p", "", { "aria-live": "polite", "data-role": "state" });
  const ctrlHint = el("p", "Turn on “Control other devices” to start broadcasting. ", {
    class: "broadcast-hint",
    "data-role": "controller-hint",
    hidden: "",
  });
  const openSettings = el("button", "Open Settings", { type: "button" });
  openSettings.addEventListener("click", () => ctx.show("settings"));
  ctrlHint.append(openSettings);
  const body = el("div");
  const msgLive = el("p", "", { "aria-live": "polite", "data-role": "message" });
  const frame = [el("h2", "Broadcast"), stateLive, ctrlHint, body, msgLive];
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
    if (!key) return;
    const all = [...root.querySelectorAll("[data-fk]")];
    let b = all.find((e) => e.getAttribute("data-fk") === key);
    if (!b || b.hasAttribute("disabled")) b = all.find((e) => e.getAttribute("data-fk") === (active() ? "stop" : "start"));
    if (b && doc.activeElement !== b) b.focus?.({ preventScroll: true });
  }

  function draw() {
    if (root.children[0] !== frame[0]) root.replaceChildren(...frame);
    setText(stateLive, active()
      ? `Broadcasting to ${members().length} device${members().length === 1 ? "" : "s"}.`
      : "Select the devices that should receive your keyboard or mouse input at the same time.");
    ctrlHint.hidden = state?.me?.controller !== false;
    setText(msgLive, message);
    // Snapshot yang tidak mengubah isi tidak membangun ulang kontrol (dropdown terbuka, klik, fokus aman).
    const sig = JSON.stringify([peers().map((p) => [p.id, p.name, p.online, p.their_perms?.control, p.their_perms?.broadcast, p.monitors]),
      state?.me?.controller, active() ? state.focus : null, [...chosen], mode, busy, [...started], [...seen]]);
    if (sig === lastSig) return;
    lastSig = sig;

    const list = el("ul", undefined, { "aria-labelledby": "bc-targets" });
    const ps = peers();
    if (!ps.length) list.append(el("li", "No paired devices yet."));
    for (const p of ps) list.append(row(p));
    const targetsCard = el("div", undefined, { class: "broadcast-card" });
    targetsCard.append(el("h3", "Target devices", { id: "bc-targets" }), list);

    const modeSel = el("select", undefined, { id: "bc-mode", "data-fk": "mode" });
    const currentMode = active() ? state.focus.broadcast_mode : mode;
    for (const [v, t] of MODES) {
      const o = el("option", t, { value: v });
      if (v === currentMode) o.setAttribute("selected", "");
      modeSel.append(o);
    }
    if (!currentMode) modeSel.append(el("option", "Unknown", { value: "" }));
    modeSel.value = currentMode ?? "";
    if (active()) modeSel.setAttribute("disabled", "");
    modeSel.addEventListener("change", (e) => { mode = e.target.value; render(); });
    const modeField = el("div", undefined, { class: "broadcast-mode" });
    modeField.append(el("label", "Input to broadcast", { for: "bc-mode" }), modeSel);

    // aria-disabled, bukan disabled: tombol tetap bisa difokus sehingga fokus keyboard tidak jatuh ke body.
    const off = (b) => b.getAttribute("aria-disabled") === "true";
    const go = el("button", "Start broadcast", { type: "button", "data-action": "start", "data-fk": "start" });
    const targets = selectedTargets();
    if (!canStart(targets)) go.setAttribute("aria-disabled", "true");
    // Alasan tombol Mulai nonaktif; pengendali mati sudah dijelaskan petunjuk di atas.
    const lostSel = peers().filter((p) => p.online && chosen.get(p.id) === null);
    const unavailable = peers().filter((p) => chosen.has(p.id) && unavailableReason(p));
    const why = active() || busy || state?.me?.controller !== true ? ""
      : lostSel.length ? lostSel.map(lostMonitorText).join(" ")
      : unavailable.length ? `Deselect unavailable devices to continue. ${unavailable.map((p) => `${p.name}: ${unavailableReason(p)}`).join(" ")}`
      : targets.length ? ""
      : !peers().length ? "Pair a device first, then select it here."
      : peers().every(unavailableReason) ? "No device can receive a broadcast yet. See the reason next to each device."
      : "Select at least one available target device.";
    const whyEl = el("p", why, { class: "broadcast-hint", id: "bc-start-why", "data-role": "start-why" });
    whyEl.hidden = !why;
    if (why) go.setAttribute("aria-describedby", "bc-start-why");
    go.addEventListener("click", () => { if (!off(go)) start(); });
    const no = el("button", "Stop broadcast", { type: "button", "data-action": "stop", "data-fk": "stop" });
    if (!active() || busy) no.setAttribute("aria-disabled", "true");
    no.addEventListener("click", () => { if (!off(no)) stop(); });
    const actions = el("div", undefined, { class: "broadcast-actions" });
    actions.append(go, no);
    const controlsCard = el("div", undefined, { class: "broadcast-card" });
    controlsCard.append(el("h3", "Broadcast controls"), modeField, actions, whyEl);

    const grid = el("div", undefined, { class: "broadcast-grid" });
    grid.append(targetsCard, controlsCard);
    body.replaceChildren(grid);
  }

  render();
  return {
    update(s) {
      if (dead) return;
      state = labeledState(s);
      for (const [id, mon] of [...chosen]) {
        const p = peers().find((x) => x.id === id);
        // Never start a smaller broadcast silently after a device is forgotten.
        if (!p && !active()) {
          chosen.clear();
          message = "A selected device is no longer paired. Select the broadcast targets again.";
          break;
        } else if (!p) chosen.delete(id);
        else if (p.online && mon != null && !p.monitors?.some((m) => m.id === mon)) {
          chosen.set(id, null);
        }
      }
      refreshLost();
      if (active()) for (const m of members()) seen.add(m.peer);
      else if (wasActive) forget(); // Broadcast berakhir: lupakan
      wasActive = active();
      render();
    },
    unmount() { dead = true; root.replaceChildren(); },
  };
}

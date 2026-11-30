// Panel "broadcast": pilih anggota + monitor + mode, mulai/berhenti, status per anggota.
// Tidak pernah menyentuh global Tauri; semua lewat ctx.ipc. Hanya DOM minimal (harness).
const MODES = [
  ["keyboard", "Keyboard"],
  ["pointer", "Pointer"],
  ["both", "Keduanya"],
];

/** Alasan tidak tersedia (string) atau null bila perangkat siap dipilih. */
export function unavailableReason(p) {
  if (!p.online) return "offline";
  if (!p.my_perms?.broadcast) return "izin Broadcast mati";
  if (!p.monitors?.length) return "monitor belum diketahui";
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

  let state = ctx.state?.get?.() ?? null;
  const chosen = new Map(); // peer -> indeks monitor
  let mode = "both";
  // "Dikeluarkan" = peer yang broadcast_start-nya BERHASIL dari panel ini (started) DAN pernah
  // terlihat di focus.members Broadcast ini (seen), lalu hilang darinya. Ingatan lokal, hanya tampilan.
  let started = new Set();
  const seen = new Set();
  let busy = false;
  let message = "";

  const peers = () => state?.peers ?? [];
  const active = () => state?.focus?.mode === "broadcast";
  const activeIds = () => new Set((state?.focus?.members ?? []).map((m) => m.peer));
  let wasActive = active();

  // Anggota yang bisa dikirim: dipilih DAN masih tersedia.
  const startable = () => peers().filter((p) => chosen.has(p.id) && !unavailableReason(p));

  // Teks yang sama berturut-turut diberi/dilepas NBSP di akhir supaya aria-live tetap diumumkan ulang.
  function say(t) { message = t; ctx.notify?.(t); msgLive.textContent = msgLive.textContent === t ? `${t}\u00a0` : t; render(); }
  const forget = () => { started = new Set(); seen.clear(); };

  async function call(cmd, args, okText) {
    busy = true;
    render();
    try {
      await ctx.ipc.invoke(cmd, args);
      busy = false;
      say(okText);
      return true;
    } catch (e) {
      busy = false;
      say(`Gagal: ${e?.message ?? e?.code ?? "galat tak dikenal"}`);
      return false;
    }
  }

  function start() {
    const members = startable().map((p) => ({ peer: p.id, monitor: chosen.get(p.id) }));
    if (!members.length || busy || active()) return;
    forget();
    void call("broadcast_start", { members, mode }, "Permintaan Broadcast dikirim.").then((ok) => {
      if (!ok) return;
      started = new Set(members.map((m) => m.peer));
      render();
    });
  }

  function stop() {
    if (busy) return;
    // Berhasil = Broadcast ini berakhir: lupakan penanda walau snapshot non-aktif tergabung (≤ 10 Hz).
    void call("broadcast_stop", undefined, "Broadcast dihentikan.").then((ok) => { if (ok) { forget(); render(); } });
  }

  function memberStatus(p) {
    const why = unavailableReason(p);
    if (active()) {
      if (activeIds().has(p.id)) return why ? ["tidak tersedia", why] : ["siap", "ikut Broadcast"];
      if (started.has(p.id) && seen.has(p.id)) return ["dikeluarkan", "gagal atau kedaluwarsa, yang lain lanjut"];
    }
    return why ? ["tidak tersedia", why] : ["siap", ""];
  }

  function row(p) {
    const [status, note] = memberStatus(p);
    const ready = status === "siap";
    const li = el("li", undefined, { "data-peer": p.id, "data-status": status });
    const label = el("label");
    const box = el("input", undefined, { type: "checkbox", "aria-label": `Pilih ${p.name}`, "data-fk": `b:${p.id}|pick` });
    box.checked = chosen.has(p.id);
    if (!ready && !chosen.has(p.id) || active()) box.setAttribute("disabled", "");
    box.addEventListener("change", (e) => {
      if (e.target.checked) chosen.set(p.id, chosen.get(p.id) ?? 0);
      else chosen.delete(p.id);
      render();
    });
    label.append(box, el("span", ` ${p.name}`));
    li.append(label);

    const sel = el("select", undefined, { "aria-label": `Monitor untuk ${p.name}`, "data-fk": `b:${p.id}|monitor` });
    const cur = chosen.get(p.id) ?? 0;
    (p.monitors ?? []).forEach((m, i) => {
      const o = el("option", `Monitor ${i + 1}${m.primary ? " (utama)" : ""} ${m.w}x${m.h}`, { value: String(i) });
      if (i === cur) o.setAttribute("selected", "");
      sel.append(o);
    });
    sel.value = String(cur);
    if (!p.monitors?.length || active()) sel.setAttribute("disabled", "");
    sel.addEventListener("change", (e) => { chosen.set(p.id, Number(e.target.value)); render(); });
    li.append(sel);

    // Teks, bukan hanya warna.
    li.append(el("span", ` Status: ${status}${note ? ` (${note})` : ""}`, { class: `status-${status.replace(" ", "-")}` }));
    return li;
  }

  // Kerangka tetap: judul dan wilayah aria-live dibuat sekali; hanya isi `body` yang dibangun ulang.
  const stateLive = el("p", "", { "aria-live": "polite", "data-role": "state" });
  const body = el("div");
  const msgLive = el("p", "", { "aria-live": "polite", "data-role": "message" });
  const frame = [el("h2", "Broadcast"), stateLive, body, msgLive];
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
      ? `Broadcast berjalan dengan ${activeIds().size} anggota.`
      : "Broadcast tidak berjalan.");
    setText(msgLive, message);
    // Snapshot yang tidak mengubah isi tidak membangun ulang kontrol (dropdown terbuka, klik, fokus aman).
    const sig = JSON.stringify([peers().map((p) => [p.id, p.name, p.online, !!p.my_perms?.broadcast, p.monitors]),
      active(), [...activeIds()], [...chosen], mode, busy, [...started], [...seen]]);
    if (sig === lastSig) return;
    lastSig = sig;
    const kids = [];

    const list = el("ul", undefined, { "aria-label": "Anggota Broadcast" });
    const ps = peers();
    if (!ps.length) list.append(el("li", "Belum ada perangkat."));
    for (const p of ps) list.append(row(p));
    kids.push(list);

    const modeSel = el("select", undefined, { "aria-label": "Mode Broadcast", "data-fk": "mode" });
    for (const [v, t] of MODES) {
      const o = el("option", t, { value: v });
      if (v === mode) o.setAttribute("selected", "");
      modeSel.append(o);
    }
    modeSel.value = mode;
    if (active()) modeSel.setAttribute("disabled", "");
    modeSel.addEventListener("change", (e) => { mode = e.target.value; render(); });
    kids.push(el("label", "Mode: "), modeSel);

    // aria-disabled, bukan disabled: tombol tetap bisa difokus sehingga fokus keyboard tidak jatuh ke body.
    const off = (b) => b.getAttribute("aria-disabled") === "true";
    const go = el("button", "Mulai Broadcast", { type: "button", "data-action": "start", "data-fk": "start" });
    if (active() || busy || !startable().length) go.setAttribute("aria-disabled", "true");
    go.addEventListener("click", () => { if (!off(go)) start(); });
    const no = el("button", "Berhenti", { type: "button", "data-action": "stop", "data-fk": "stop" });
    if (!active() || busy) no.setAttribute("aria-disabled", "true");
    no.addEventListener("click", () => { if (!off(no)) stop(); });
    kids.push(go, no);
    if (!active() && !startable().length) kids.push(el("p", "Pilih minimal satu anggota yang siap."));
    body.replaceChildren(...kids);
  }

  render();
  return {
    update(s) {
      state = s;
      const moved = [];
      for (const [id, mon] of [...chosen]) {
        const p = peers().find((x) => x.id === id);
        if (!p) chosen.delete(id);
        else if (mon > 0 && mon >= (p.monitors?.length ?? 0)) { chosen.set(id, 0); moved.push(p.name); }
      }
      if (moved.length) { message = `Monitor pilihan untuk ${moved.join(", ")} tidak ada lagi; kembali ke Monitor 1. Periksa sebelum memulai.`; ctx.notify?.(message); }
      if (active()) for (const id of activeIds()) seen.add(id);
      else if (wasActive) forget(); // Broadcast berakhir: lupakan
      wasActive = active();
      render();
    },
    unmount() { dead = true; root.replaceChildren(); },
  };
}

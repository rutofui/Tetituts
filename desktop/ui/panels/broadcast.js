const MODES = [
  ["keyboard", "Keyboard"],
  ["pointer", "Mouse"],
  ["both", "Keyboard dan mouse"],
];

export function unavailableReason(p) {
  if (!p.online) return "Tidak terhubung";
  if (!p.my_perms?.broadcast) return "Izin siaran belum diberikan";
  if (!p.monitors?.length) return "Monitor belum terdeteksi";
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
  const members = () => state?.focus?.members ?? [];
  let wasActive = active();

  // Anggota yang bisa dikirim: dipilih DAN masih tersedia.
  const startable = () => peers().filter((p) => chosen.has(p.id) && !unavailableReason(p));

  // Teks yang sama berturut-turut diberi/dilepas NBSP di akhir supaya aria-live tetap diumumkan ulang.
  function say(t) {
    if (dead) return;
    message = t;
    ctx.notify?.(t);
    msgLive.textContent = msgLive.textContent === t ? `${t}\u00a0` : t;
    render();
  }
  const forget = () => { started = new Set(); seen.clear(); };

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
      say(`Gagal: ${e?.message ?? e?.code ?? "galat tak dikenal"}`);
      return false;
    }
  }

  function start() {
    const targets = startable().map((p) => ({ peer: p.id, monitor: chosen.get(p.id) }));
    if (dead || !targets.length || busy || active()) return;
    forget();
    void call("broadcast_start", { members: targets, mode }, "Permintaan siaran dikirim.").then((ok) => {
      if (dead || !ok) return;
      started = new Set(targets.map((m) => m.peer));
      render();
    });
  }

  function stop() {
    if (dead || busy) return;
    // Berhasil = Broadcast ini berakhir: lupakan penanda walau snapshot non-aktif tergabung (≤ 10 Hz).
    void call("broadcast_stop", undefined, "Siaran dihentikan.").then((ok) => {
      if (dead || !ok) return;
      forget();
      render();
    });
  }

  function memberStatus(p, member) {
    const why = unavailableReason(p);
    if (active()) {
      if (member) return why ? ["tidak tersedia", why] : ["siap", "Sedang menerima siaran"];
      if (started.has(p.id) && seen.has(p.id)) return ["dikeluarkan", "Terputus dari siaran"];
    }
    return why ? ["tidak tersedia", why] : ["siap", active() ? "Tidak ikut siaran" : ""];
  }

  function row(p) {
    const member = active() && members().find((m) => m.peer === p.id);
    const [status, note] = memberStatus(p, member);
    const ready = status === "siap";
    const li = el("li", undefined, { "data-peer": p.id, "data-status": status });
    const label = el("label");
    const box = el("input", undefined, { type: "checkbox", "aria-label": `Pilih ${p.name}`, "data-fk": `b:${p.id}|pick` });
    box.checked = active() ? !!member : chosen.has(p.id);
    if (!ready && !chosen.has(p.id) || active()) box.setAttribute("disabled", "");
    box.addEventListener("change", (e) => {
      if (e.target.checked) chosen.set(p.id, chosen.get(p.id) ?? 0);
      else chosen.delete(p.id);
      render();
    });
    label.append(box, el("strong", p.name));
    li.append(label);
    if (note) li.append(el("span", note, { class: "member-status" }));

    const sel = el("select", undefined, { "aria-label": `Monitor untuk ${p.name}`, "data-fk": `b:${p.id}|monitor` });
    const cur = member ? member.monitor : chosen.get(p.id) ?? 0;
    (p.monitors ?? []).forEach((m, i) => {
      const o = el("option", `Monitor ${i + 1}${m.primary ? " (utama)" : ""} · ${m.w} × ${m.h}`, { value: String(i) });
      if (i === cur) o.setAttribute("selected", "");
      sel.append(o);
    });
    if (member && !p.monitors?.[cur]) sel.append(el("option", `Monitor ${cur + 1}`, { value: String(cur) }));
    sel.value = String(cur);
    if (!ready || active()) sel.setAttribute("disabled", "");
    sel.addEventListener("change", (e) => { chosen.set(p.id, Number(e.target.value)); render(); });
    if (sel.children.length) li.append(sel);
    return li;
  }

  // Kerangka tetap: judul dan wilayah aria-live dibuat sekali; hanya isi `body` yang dibangun ulang.
  const stateLive = el("p", "", { "aria-live": "polite", "data-role": "state" });
  const ctrlHint = el("p", "Aktifkan pengendali di Pengaturan untuk menyiarkan input ke perangkat lain.", {
    class: "broadcast-hint",
    "data-role": "controller-hint",
    hidden: "",
  });
  const body = el("div");
  const msgLive = el("p", "", { "aria-live": "polite", "data-role": "message" });
  const frame = [el("h2", "Siaran"), stateLive, ctrlHint, body, msgLive];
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
      ? `Siaran aktif di ${members().length} perangkat.`
      : "Pilih perangkat yang akan menerima ketikan atau gerakan mouse secara bersamaan.");
    ctrlHint.hidden = state?.me?.controller !== false;
    setText(msgLive, message);
    // Snapshot yang tidak mengubah isi tidak membangun ulang kontrol (dropdown terbuka, klik, fokus aman).
    const sig = JSON.stringify([peers().map((p) => [p.id, p.name, p.online, !!p.my_perms?.broadcast, p.monitors]),
      active() ? state.focus : null, [...chosen], mode, busy, [...started], [...seen]]);
    if (sig === lastSig) return;
    lastSig = sig;

    const list = el("ul", undefined, { "aria-labelledby": "bc-targets" });
    const ps = peers();
    if (!ps.length) list.append(el("li", "Belum ada perangkat terpasang."));
    for (const p of ps) list.append(row(p));
    const targetsCard = el("div", undefined, { class: "broadcast-card" });
    targetsCard.append(el("h3", "Perangkat tujuan", { id: "bc-targets" }), list);

    const modeSel = el("select", undefined, { id: "bc-mode", "data-fk": "mode" });
    const currentMode = active() ? state.focus.broadcast_mode : mode;
    for (const [v, t] of MODES) {
      const o = el("option", t, { value: v });
      if (v === currentMode) o.setAttribute("selected", "");
      modeSel.append(o);
    }
    if (!currentMode) modeSel.append(el("option", "Tidak diketahui", { value: "" }));
    modeSel.value = currentMode ?? "";
    if (active()) modeSel.setAttribute("disabled", "");
    modeSel.addEventListener("change", (e) => { mode = e.target.value; render(); });
    const modeField = el("div", undefined, { class: "broadcast-mode" });
    modeField.append(el("label", "Input yang disiarkan", { for: "bc-mode" }), modeSel);

    // aria-disabled, bukan disabled: tombol tetap bisa difokus sehingga fokus keyboard tidak jatuh ke body.
    const off = (b) => b.getAttribute("aria-disabled") === "true";
    const go = el("button", "Mulai siaran", { type: "button", "data-action": "start", "data-fk": "start" });
    if (active() || busy || !startable().length) go.setAttribute("aria-disabled", "true");
    go.addEventListener("click", () => { if (!off(go)) start(); });
    const no = el("button", "Hentikan siaran", { type: "button", "data-action": "stop", "data-fk": "stop" });
    if (!active() || busy) no.setAttribute("aria-disabled", "true");
    no.addEventListener("click", () => { if (!off(no)) stop(); });
    const actions = el("div", undefined, { class: "broadcast-actions" });
    actions.append(go, no);
    const controlsCard = el("div", undefined, { class: "broadcast-card" });
    controlsCard.append(el("h3", "Kendali siaran"), modeField, actions);

    const grid = el("div", undefined, { class: "broadcast-grid" });
    grid.append(targetsCard, controlsCard);
    body.replaceChildren(grid);
  }

  render();
  return {
    update(s) {
      if (dead) return;
      state = s;
      const moved = [];
      for (const [id, mon] of [...chosen]) {
        const p = peers().find((x) => x.id === id);
        if (!p) chosen.delete(id);
        else if (mon > 0 && mon >= (p.monitors?.length ?? 0)) { chosen.set(id, 0); moved.push(p.name); }
      }
      if (moved.length) { message = `Monitor pilihan untuk ${moved.join(", ")} tidak ada lagi. Periksa Monitor 1 sebelum memulai siaran.`; ctx.notify?.(message); }
      if (active()) for (const m of members()) seen.add(m.peer);
      else if (wasActive) forget(); // Broadcast berakhir: lupakan
      wasActive = active();
      render();
    },
    unmount() { dead = true; root.replaceChildren(); },
  };
}

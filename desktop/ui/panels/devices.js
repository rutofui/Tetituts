// Panel "devices": peer, kandidat, jendela pemasangan, dialog pemasangan, izin per arah.
// Semua akses backend lewat ctx.ipc; tidak ada akses global platform.
const PERMS = [
  ["control", "Izinkan perangkat ini mengendalikan komputer ini"],
  ["broadcast", "Izinkan perangkat ini menyiarkan input (Siaran) ke komputer ini"],
  ["clip_read", "Izinkan perangkat ini membaca clipboard komputer ini"],
  ["clip_write", "Izinkan perangkat ini menulis ke clipboard komputer ini"],
  ["files_send", "Izinkan mengirim berkas ke perangkat ini"],
  ["files_receive", "Izinkan menerima berkas dari perangkat ini"],
];
const CAPS = {
  control_target: "Dapat dikendalikan",
  control_source: "Dapat mengendalikan",
  pointer_absolute: "Penunjuk absolut",
  clip_text: "Clipboard teks",
  clip_files: "Clipboard berkas",
  file_receive: "Menerima berkas",
  file_send: "Mengirim berkas",
  broadcast_target: "Menerima siaran",
  drag_source: "Seret dari sini",
  drag_target: "Seret ke sini",
};
const SOURCES = { lan: "LAN", tailscale: "Tailscale", ble: "Bluetooth" };
const CLOSED = {
  expired: "Waktu habis",
  attempts_exhausted: "Percobaan habis",
  closed: "Ditutup",
  paired: "Berhasil dipasangkan",
};
const WHY = { rejected: "ditolak", failed: "gagal", expired: "waktu habis", attempts_exhausted: "percobaan habis", closed: "jendela pemasangan ditutup",
  // C-5: tujuan menolak sertifikat kita karena jendela pemasangannya belum dibuka.
  target_window_closed: "buka 'Izinkan pemasangan' di perangkat tujuan, lalu coba lagi" };
const HINT_CONTROLLER =
  "Komputer ini belum menjadi pengendali. Nyalakan peran pengendali di Pengaturan untuk menyambung.";

const allPerms = (v) => Object.fromEntries(PERMS.map(([k]) => [k, !!v?.[k]]));
const allOpts = (o) => ({ auto_connect: !!o?.auto_connect, swap_ctrl_cmd: !!o?.swap_ctrl_cmd });
const HOLD_MS = 1000; // K-18 n-R2: jeda tombol Cocok saat permintaan berganti
const same = (a, b) => JSON.stringify(a) === JSON.stringify(b);

export function mount(root, ctx) {
  const doc = root.ownerDocument;
  let state = null;
  let dead = false;
  let timer = null;
  let dlg = null;
  let forgetAsk = null;
  // Nilai izin/opsi terakhir yang dikirim per peer: dipakai saat render sampai state memuatnya,
  // agar state basi yang tiba di antara dua klik tidak menghidupkan lagi nilai lama (m-N3).
  // ponytail: entri bertahan bila engine tak pernah memantulkan nilai persis; hapus juga saat sukses bila itu terjadi.
  const pendingPerms = new Map();
  const pendingOpts = new Map();
  const settle = (map, id, now) => { if (map.has(id) && same(map.get(id), now)) map.delete(id); return map.get(id) ?? now; };
  const drop = (map, id, v) => () => { if (map.get(id) === v) map.delete(id); };

  const el = (tag, attrs = {}, text) => {
    const e = doc.createElement(tag);
    for (const [k, v] of Object.entries(attrs)) e.setAttribute(k, v);
    if (text !== undefined) e.textContent = text;
    return e;
  };
  const btn = (action, text, onClick, extra = {}) => {
    const b = el("button", { type: "button", "data-action": action, ...extra }, text);
    b.addEventListener("click", onClick);
    return b;
  };
  const check = (label, checked, onChange, attrs) => {
    const l = el("label", { class: "dev-check" });
    const i = el("input", { type: "checkbox", ...attrs });
    i.checked = !!checked;
    if (checked) i.setAttribute("checked", "");
    i.addEventListener("change", () => onChange(!!i.checked));
    l.append(i, el("span", {}, label));
    return l;
  };

  const status = el("p", { class: "dev-status", role: "status", "aria-live": "polite" });
  const hint = el("p", { class: "dev-hint", "data-hint": "controller" });
  const back = el("div", { "data-slot": "back" });
  const peersEl = el("section", { class: "dev-section", "aria-labelledby": "dev-h-peers", "data-section": "peers" });
  const candEl = el("section", { class: "dev-section", "aria-labelledby": "dev-h-cand", "data-section": "candidates" });
  const winEl = el("section", { class: "dev-section", "aria-labelledby": "dev-h-win", "data-section": "pairing-window" });
  const dlgSlot = el("div", { "data-slot": "dialog" });
  root.replaceChildren(el("h2", {}, "Perangkat"), status, hint, back, peersEl, candEl, winEl, dlgSlot);

  const say = (t) => { if (!dead) status.textContent = t; };
  async function run(cmd, args, okText) {
    try {
      await ctx.ipc.invoke(cmd, args);
      if (okText) say(okText);
      return true;
    } catch (e) {
      if (dead) return false;
      if (e?.code === "bukan_pengendali") say(HINT_CONTROLLER);
      else say((typeof e?.message === "string" && e.message) || "Terjadi galat.");
      ctx.notify?.(status.textContent);
      return false;
    }
  }
  // Perubahan yang gagal: gambar ulang dari state engine agar sakelar tidak menampilkan nilai palsu.
  async function change(cmd, args, okText, onFail) {
    if (!(await run(cmd, args, okText)) && !dead) { onFail?.(); render(); }
  }

  // ---- peer
  function focusNote(p) {
    const f = state?.focus;
    if (f?.mode === "remote" && f.peer === p.id) return "Sedang difokus";
    if (f?.mode === "broadcast" && (f.members ?? []).some((m) => m.peer === p.id)) return "Anggota siaran";
    return "";
  }
  function peerRow(p) {
    const row = el("li", { class: "dev-peer", "data-peer": p.id });
    row.append(el("strong", { "data-field": "name" }, p.name ?? ""));
    row.append(el("span", { class: "dev-badge", "data-field": "status" }, p.online ? "Daring" : "Luring"));
    const r = p.route;
    const rt = r
      ? `Rute: ${SOURCES[r.kind] ?? r.kind}, ${r.class === "fast" || r.class === "cepat" ? "cepat" : "lambat"}`
      : "Rute: tidak ada";
    row.append(el("span", { "data-field": "route" }, rt));
    if (p.pending_pair) row.append(el("span", { class: "dev-badge", "data-field": "pending" }, "Menunggu konfirmasi pemasangan"));
    const fn = focusNote(p);
    if (fn) row.append(el("span", { class: "dev-badge", "data-field": "focus" }, fn));
    if (state?.controlled_by?.peer === p.id) {
      row.append(el("span", { class: "dev-badge", "data-field": "controlling" }, "Sedang mengendalikan komputer ini"));
    }
    const caps = (p.caps ?? []).map((c) => CAPS[c] ?? c).join(", ");
    row.append(el("span", { "data-field": "caps" }, `Kemampuan: ${caps || "belum diketahui"}`));
    if (p.last_error) row.append(el("span", { class: "dev-error", "data-field": "last_error" }, `Galat terakhir: ${p.last_error}`));

    const acts = el("div", { class: "dev-actions" });
    acts.append(btn("connect", "Sambung", () => run("peer_connect", { peer: p.id }, "Menyambung...")));
    acts.append(btn("disconnect", "Putus", () => run("peer_disconnect", { peer: p.id })));
    acts.append(btn("focus", "Fokus", () => run("focus_set", { target: { type: "peer", peer: p.id } })));
    if (forgetAsk === p.id) {
      acts.append(el("span", { "data-field": "forget-ask" }, `Lupakan ${p.name}? Pemasangan akan dihapus.`));
      acts.append(btn("forget-confirm", "Ya, lupakan", () => {
        forgetAsk = null;
        render();
        run("peer_forget", { peer: p.id }, "Perangkat dilupakan.");
      }));
      acts.append(btn("forget-cancel", "Batal", () => { forgetAsk = null; render(); }));
    } else {
      acts.append(btn("forget", "Lupakan", () => { forgetAsk = p.id; render(); }));
    }
    row.append(acts);

    const mine = settle(pendingPerms, p.id, allPerms(p.my_perms));
    const fs = el("fieldset", { class: "dev-perms" });
    fs.append(el("legend", {}, "Izin yang Anda berikan"));
    for (const [k, label] of PERMS) {
      // Keenam izin dibaca dari kotak centang yang sedang terlihat, bukan dari state lama.
      fs.append(check(label, mine[k], () => {
        const perms = Object.fromEntries(PERMS.map(([pk]) => [pk, !!fs.querySelector(`[data-perm="${pk}"]`)?.checked]));
        pendingPerms.set(p.id, perms);
        change("peer_set_perms", { peer: p.id, perms }, "Izin diperbarui.", drop(pendingPerms, p.id, perms));
      }, { "data-perm": k }));
    }
    row.append(fs);
    const theirs = allPerms(p.their_perms);
    const on = PERMS.filter(([k]) => theirs[k]).map(([k]) => k);
    row.append(el("p", { "data-field": "their_perms" },
      `Izin dari perangkat ini untuk Anda: ${on.length ? on.map((k) => THEIR[k]).join("; ") : "tidak ada"}`));

    const o = settle(pendingOpts, p.id, allOpts(p.options));
    const os = el("div", { class: "dev-options" });
    const sendOpt = () => {
      const on = (k) => !!os.querySelector(`[data-option="${k}"]`)?.checked;
      const v = { auto_connect: on("auto_connect"), swap_ctrl_cmd: on("swap_ctrl_cmd") };
      pendingOpts.set(p.id, v);
      change("peer_set_options", { peer: p.id, ...v }, "Opsi diperbarui.", drop(pendingOpts, p.id, v));
    };
    os.append(check("Sambung otomatis", o.auto_connect, sendOpt, { "data-option": "auto_connect" }));
    os.append(check("Tukar Ctrl/Cmd", o.swap_ctrl_cmd, sendOpt, { "data-option": "swap_ctrl_cmd" }));
    row.append(os);
    return row;
  }
  const THEIR = {
    // their_perms = yang perangkat itu izinkan untuk komputer ini (proto::Perms, transfer_mgr.rs:133).
    control: "Anda boleh mengendalikan perangkat itu",
    broadcast: "Anda boleh menyiarkan input ke perangkat itu",
    clip_read: "Anda boleh membaca clipboard perangkat itu",
    clip_write: "Anda boleh menulis ke clipboard perangkat itu",
    files_send: "perangkat itu boleh mengirim berkas kepada Anda",
    files_receive: "perangkat itu boleh menerima berkas dari Anda",
  };

  // ---- kandidat
  function candRow(c, i) {
    const row = el("li", { class: "dev-cand", "data-candidate": String(i) });
    row.append(el("strong", { "data-field": "name" }, c.name ?? ""));
    row.append(el("span", { "data-field": "source" }, `Sumber: ${SOURCES[c.source] ?? c.source}`));
    row.append(el("span", { "data-field": "address" }, `Alamat: ${(c.addresses ?? []).join(", ") || (c.ble_id ?? "tidak ada")}`));
    if (c.paired_hint) row.append(el("span", { class: "dev-badge", "data-field": "paired" }, "Sudah dipasangkan"));
    let endpoint = null;
    if (c.source === "ble") { if (c.ble_id) endpoint = { type: "ble", value: c.ble_id }; }
    else if (c.addresses?.length) endpoint = { type: "ip", value: c.addresses[0] };
    const b = btn("pair", "Pasangkan", () => run("pair_with", { endpoint }, `Memasangkan dengan ${c.name}...`));
    if (!endpoint) { b.disabled = true; b.setAttribute("disabled", ""); }
    row.append(b);
    return row;
  }

  // ---- jendela pemasangan
  const winOpen = () => {
    const u = state?.pairing?.open_until;
    return u != null && u > Date.now();
  };
  const countdownText = () =>
    `Jendela terbuka: ${Math.max(0, Math.ceil((state.pairing.open_until - Date.now()) / 1000))} detik tersisa`;
  function renderWindow() {
    const pv = state?.pairing;
    const kids = [el("h3", { id: "dev-h-win" }, "Jendela pemasangan")];
    if (winOpen()) {
      kids.push(el("p", { "data-field": "countdown" }, countdownText()));
      kids.push(el("p", { "data-field": "attempts" }, `Sisa percobaan: ${pv.attempts_left}`));
      kids.push(btn("pairing-close", "Tutup jendela", () => run("pairing_close", undefined)));
    } else {
      if (pv?.closed_reason) kids.push(el("p", { "data-field": "closed_reason" }, CLOSED[pv.closed_reason] ?? pv.closed_reason));
      kids.push(btn("pairing-open", "Izinkan pemasangan (60 detik)", () => run("pairing_open", undefined, "Jendela pemasangan dibuka.")));
    }
    winEl.replaceChildren(...kids);
    if (winOpen() && !timer) timer = setInterval(tick, 1000);
    else if (!winOpen() && timer) stopTimer();
  }
  function stopTimer() { if (timer) { clearInterval(timer); timer = null; } }
  function tick() {
    if (dead) return stopTimer();
    const c = winEl.querySelector('[data-field="countdown"]');
    // Perbarui teks di tempat agar fokus pada tombol "Tutup jendela" tidak hilang tiap detik.
    if (c && winOpen()) c.textContent = countdownText();
    else renderWindow();
  }

  // ---- dialog pemasangan
  function closeDialog() { dlg = null; dlgSlot.replaceChildren(); }
  // Tombol dialog: setelah "Cocok" terkirim, hanya "Tutup" lokal yang tersisa (tidak pernah terkunci).
  function renderActs(d) {
    const kids = [];
    const a = btn("pair-accept", "Cocok", () => answer(true));
    const r = btn("pair-reject", "Tidak cocok", () => answer(false));
    for (const b of [a, r]) if (d.sent) { b.disabled = true; b.setAttribute("disabled", ""); }
    if (d.hold) a.setAttribute("aria-disabled", "true"); // bukan disabled: fokus tidak boleh jatuh ke body
    kids.push(a, r);
    if (d.sent) kids.push(btn("pair-close", "Tutup", closeDialog));
    d.acts.replaceChildren(...kids);
    if (d.sent) kids[2].focus?.();
  }
  function renderDialog() {
    if (!dlg) return dlgSlot.replaceChildren();
    const d = dlg;
    const box = el("div", { class: "dev-dialog", role: "dialog", "aria-modal": "true", "aria-labelledby": "dev-dlg-title", tabindex: "-1", "data-attempt": String(d.attempt) });
    box.append(el("h3", { id: "dev-dlg-title" }, "Konfirmasi pemasangan"));
    box.append(el("p", { class: "dev-code", "data-field": "code", "aria-label": "Kode pemasangan" }, d.code));
    box.append(el("p", { "data-field": "peer_name" }, `Nama perangkat: ${d.name}`));
    box.append(el("p", { class: "dev-hint", "data-field": "name_note" },
      "Nama ini dilaporkan oleh perangkat lawan dan belum terverifikasi. Pastikan kode di kedua layar sama."));
    // K-23 (TIKET K30-P10): lawan yang sudah menolak belum menutup dialog ini sampai tenggat 120 detik.
    box.append(el("p", { class: "dev-hint", "data-field": "stale_note" },
      "Bila perangkat lawan sudah menolak, dialog ini bisa tetap terbuka sampai 120 detik. Menyetujui di dialog yang sudah basi tidak memasangkan perangkat."));
    if (d.changed) {
      // K-18 n-R2: permintaan berganti saat dialog terbuka; Cocok ditahan sebentar agar klik lama tidak menyetujui yang baru.
      box.append(el("p", { class: "dev-hint", role: "alert", "data-field": "changed_note" },
        "Permintaan baru menggantikan permintaan sebelumnya. Periksa ulang kode dan nama perangkat."));
    }
    const det = el("details", { "data-field": "fingerprint_box" });
    det.append(el("summary", {}, "Detail lanjutan (sidik jari)"));
    det.append(el("code", { "data-field": "fingerprint" }, d.fingerprint));
    box.append(det);
    const fs = el("fieldset", {});
    fs.append(el("legend", {}, "Izin yang Anda berikan"));
    for (const [k, label] of PERMS) {
      fs.append(check(label, d.perms[k], (v) => { d.perms[k] = v; }, { "data-dperm": k }));
    }
    box.append(fs);
    if (d.initiator) {
      box.append(check("Gunakan komputer ini sebagai pengendali", d.make, (v) => { d.make = v; }, { "data-dperm": "make_controller" }));
      box.append(el("p", { class: "dev-hint", "data-field": "controller_note" },
        "Pengendali dapat membaca data yang diteruskannya: input, clipboard, dan berkas."));
    }
    d.box = box;
    d.acts = el("div", { class: "dev-actions" });
    box.append(d.acts);
    renderActs(d);
    // Latar sungguhan: klik ke elemen di bawah dialog terblokir, sesuai aria-modal (n-N4).
    dlgSlot.replaceChildren(el("div", { class: "dev-backdrop" }), box);
    // Fokus ke dialog, bukan ke "Cocok": Enter tidak boleh langsung menyetujui.
    box.focus?.();
  }
  const rejectArgs = (attempt) => ({ attempt, accept: false, perms: allPerms({}), make_controller: false });
  async function answer(accept) {
    const d = dlg;
    if (!d || d.sent || (accept && d.hold)) return;
    const args = accept
      ? { attempt: d.attempt, accept: true, perms: allPerms(d.perms), make_controller: d.initiator ? !!d.make : false }
      : rejectArgs(d.attempt);
    // Menolak adalah keputusan lokal: dialog selalu menutup, pengiriman best-effort.
    if (accept) { d.sent = true; renderActs(d); } else closeDialog();
    const ok = await run("pairing_confirm", args, accept ? "Menunggu perangkat lawan..." : "Pemasangan ditolak.");
    if (!ok && accept && !dead && dlg === d) { d.sent = false; renderActs(d); d.box.focus?.(); }
  }
  function focusables(n, out = []) {
    for (const c of Array.from(n.children)) {
      if (["BUTTON", "INPUT", "SUMMARY"].includes(c.tagName) && !c.hasAttribute("disabled")) out.push(c);
      focusables(c, out);
    }
    return out;
  }
  const within = (n, box) => {
    for (; n; n = n.parentNode ?? n.parent) if (n === box) return true;
    return false;
  };
  // Escape = "Tidak cocok" (atau tutup lokal bila sedang menunggu); Tab terkurung di dalam dialog.
  // Hanya bila section terlihat dan fokus ada di dalam dialog: tab lain tidak boleh ikut terpengaruh (M-N1).
  function onKey(e) {
    const d = dlg;
    if (dead || !d || root.hidden || !within(doc.activeElement, d.box)) return;
    if (e.key === "Escape") {
      e.preventDefault?.();
      if (d.sent) closeDialog(); else answer(false);
    } else if (e.key === "Tab") {
      const list = focusables(d.box);
      const first = list[0] ?? d.box, last = list[list.length - 1] ?? d.box;
      const a = doc.activeElement;
      if (e.shiftKey ? a === first || a === d.box : a === last) {
        e.preventDefault?.();
        (e.shiftKey ? last : first).focus?.();
      }
    }
  }
  doc.addEventListener("keydown", onKey);
  function onPairing(ev) {
    if (dead || !ev) return;
    if (ev.type === "pairing_prompt") {
      // Prompt baru menggantikan dialog: attempt lama yang belum dijawab ditolak secara eksplisit (n-N5).
      const old = dlg;
      if (old && !old.sent && old.attempt !== ev.attempt) {
        try { Promise.resolve(ctx.ipc.invoke("pairing_confirm", rejectArgs(old.attempt))).catch(() => {}); } catch { /* best-effort */ }
      }
      dlg = {
        attempt: ev.attempt, name: String(ev.name ?? ""), code: String(ev.code ?? ""),
        fingerprint: String(ev.fingerprint ?? ""), initiator: !!ev.initiator,
        perms: ev.initiator ? allPerms({}) : allPerms({ control: true }),
        make: !!ev.initiator && state?.me?.controller === false,
      };
      if (old && old.attempt !== ev.attempt) {
        dlg.changed = dlg.hold = true;
        const d = dlg;
        setTimeout(() => {
          if (dead || dlg !== d || !d.hold) return;
          d.hold = false;
          d.acts?.querySelector('[data-action="pair-accept"]')?.removeAttribute("aria-disabled");
        }, HOLD_MS);
      }
      renderDialog();
      // Dialog tetap ada di DOM panel walau tab lain aktif; beri tahu pengguna agar membuka tab ini.
      ctx.notify?.(
        dlg.initiator
          ? `Pemasangan dengan ${dlg.name} menunggu. Buka tab Perangkat untuk mencocokkan kode.`
          : `Permintaan pemasangan dari ${dlg.name}. Buka tab Perangkat untuk mencocokkan kode.`,
        { panel: "devices" });
    } else if (ev.type === "pairing_result") {
      // Setiap hasil ditampilkan, juga bila dialog tak pernah terbuka; dialog hanya ditutup untuk attempt yang sama.
      if (dlg?.attempt === ev.attempt) closeDialog();
      const t = ev.ok ? "Pemasangan berhasil" : `Pemasangan gagal: ${WHY[ev.why] ?? ev.why ?? "tidak diketahui"}`;
      say(t);
      if (!ev.ok) ctx.notify?.(t, { panel: "devices" });
    }
  }

  // ---- render
  // Kunci fokus = wadah terdekat (peer | kandidat | section | slot) + atribut aksi/izin/opsi.
  const SCOPES = ["data-peer", "data-candidate", "data-section", "data-slot"];
  function focusKey() {
    const a = doc.activeElement;
    if (!a?.closest) return null;
    const at = ["data-perm", "data-option", "data-action"].find((x) => a.getAttribute(x) != null);
    if (!at) return null;
    for (const s of SCOPES) {
      const c = a.closest(`[${s}]`);
      if (c) return c.getAttribute(s) === "dialog" ? null : { s, sv: c.getAttribute(s), at, v: a.getAttribute(at) };
    }
    return null;
  }
  function restoreFocus(k) {
    if (!k) return;
    const c = Array.from(root.querySelectorAll(`[${k.s}]`)).find((r) => r.getAttribute(k.s) === k.sv);
    c?.querySelector(`[${k.at}="${k.v}"]`)?.focus?.();
  }
  function render() {
    const fk = focusKey();
    state = state ?? null;
    hint.textContent = state?.me?.controller === false ? HINT_CONTROLLER : "";
    hint.hidden = !hint.textContent;
    const f = state?.focus;
    back.replaceChildren(...(f && f.mode !== "local"
      ? [btn("focus-local", "Kembali ke komputer ini", () => run("focus_set", { target: { type: "local" } }))]
      : []));
    const peers = state?.peers ?? [];
    peersEl.replaceChildren(el("h3", { id: "dev-h-peers" }, "Perangkat dipasangkan"),
      ...(peers.length ? [el("ul", { class: "dev-list" })] : [el("p", {}, "Belum ada perangkat dipasangkan.")]));
    const pl = peersEl.querySelector("ul");
    pl?.append(...peers.map(peerRow));
    const cands = state?.candidates ?? [];
    candEl.replaceChildren(el("h3", { id: "dev-h-cand" }, "Perangkat terdekat"),
      ...(cands.length ? [el("ul", { class: "dev-list" })] : [el("p", {}, "Tidak ada perangkat terdeteksi.")]));
    candEl.querySelector("ul")?.append(...cands.map(candRow));
    renderWindow();
    restoreFocus(fk);
  }

  const stopListen = ctx.ipc.listen(ctx.ipc.EVENTS.pairing, onPairing);
  state = ctx.state?.get?.() ?? null;
  render();

  return {
    update(s) { if (dead) return; state = s ?? null; render(); },
    unmount() {
      dead = true;
      stopListen();
      doc.removeEventListener("keydown", onKey);
      stopTimer();
      dlg = null;
      root.replaceChildren();
    },
  };
}

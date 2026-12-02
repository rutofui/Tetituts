import { DEFAULT_PORT, lanDiscovery, localAddressList, localOs, parseManual } from "./connect.js";
import { formatChord } from "../lib/keyboard.js";

const PERMS = [
  ["control", "Terima kendali mouse dan keyboard"],
  ["broadcast", "Terima siaran mouse dan keyboard"],
  ["clip_read", "Izinkan pembacaan papan klip komputer ini"],
  ["clip_write", "Izinkan penulisan ke papan klip komputer ini"],
  ["files_send", "Kirim berkas dari komputer ini"],
  ["files_receive", "Terima berkas di komputer ini"],
];
const CAPS = {
  control_target: "Dapat dikendalikan",
  control_source: "Dapat mengendalikan",
  pointer_absolute: "Penunjuk absolut",
  clip_text: "Papan klip teks",
  clip_files: "Papan klip berkas",
  file_receive: "Menerima berkas",
  file_send: "Mengirim berkas",
  broadcast_target: "Menerima siaran",
  drag_source: "Seret dari sini",
  drag_target: "Seret ke sini",
  layout_sync: "Sinkron tata letak",
};
const SOURCES = { lan: "LAN", tailscale: "Tailscale", ble: "Bluetooth" };
const CLOSED = {
  expired: "Waktu habis",
  attempts_exhausted: "Percobaan habis",
  closed: "Ditutup",
  paired: "Berhasil dipasangkan",
};
const WHY = { rejected: "ditolak", failed: "gagal", expired: "waktu habis", attempts_exhausted: "percobaan habis", closed: "jendela pemasangan ditutup",
  target_window_closed: "buka 'Izinkan pemasangan' di perangkat tujuan, lalu coba lagi" };
const HINT_CONTROLLER =
  "Aktifkan pengendali di Pengaturan untuk menggunakan mouse dan keyboard Anda di perangkat lain.";

const allPerms = (v) => Object.fromEntries(PERMS.map(([k]) => [k, !!v?.[k]]));
const allOpts = (o) => ({ auto_connect: !!o?.auto_connect, swap_ctrl_cmd: !!o?.swap_ctrl_cmd });
const HOLD_MS = 1000; // Cegah klik untuk kode lama menyetujui kode baru.
const same = (a, b) => JSON.stringify(a) === JSON.stringify(b);

export function mount(root, ctx) {
  const doc = root.ownerDocument;
  const discovery = lanDiscovery(ctx);
  const addresses = localAddressList(doc, ctx.notify);
  let state = null;
  let dead = false;
  let timer = null;
  let dlg = null;
  let forgetAsk = null;
  // Tampilkan perubahan lokal sampai engine mengirim nilai yang sama.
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
  const permBanner = el("div", { class: "dev-hint dev-perm-banner", "data-role": "macos-perm-banner" });
  permBanner.hidden = true;
  const hint = el("div", { class: "dev-hint dev-controller" });
  const hintText = el("span", { "data-hint": "controller" });
  hint.append(hintText, btn("settings", "Buka pengaturan", () => ctx.show("settings")));
  const back = el("div", { "data-slot": "back" });
  const head = el("div", { class: "dev-head" });
  head.append(el("h2", {}, "Perangkat"), back);
  const peersEl = el("section", { class: "dev-section", "aria-labelledby": "dev-h-peers", "data-section": "peers" });
  const candEl = el("section", { class: "dev-section", "aria-labelledby": "dev-h-cand", "data-section": "candidates" });
  const grid = el("div", { class: "dev-grid" });
  grid.append(peersEl, candEl);
  const winEl = el("section", { class: "dev-section", "aria-labelledby": "dev-h-win", "data-section": "pairing-window" });
  const winControls = el("div", { class: "dev-window-actions" });
  winEl.append(winControls, addresses.root);
  const dlgSlot = el("div", { "data-slot": "dialog" });
  root.replaceChildren(head, status, permBanner, hint, winEl, grid, dlgSlot);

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
      if (cmd === "pairing_confirm" && dlg?.attempt === args.attempt) dlg.error.textContent = status.textContent;
      else ctx.notify?.(status.textContent);
      return false;
    }
  }
  async function change(cmd, args, okText, onFail) {
    if (!(await run(cmd, args, okText)) && !dead) { onFail?.(); render(); }
  }

  function focusNote(p) {
    const f = state?.focus;
    if (f?.mode === "remote" && f.peer === p.id) return "Sedang Anda kendalikan";
    if (f?.mode === "broadcast" && (f.members ?? []).some((m) => m.peer === p.id)) return "Anggota siaran";
    return "";
  }
  function peerRow(p, expanded, chord) {
    const row = el("li", { class: "dev-peer", "data-peer": p.id });
    const info = el("div", { class: "dev-info" });
    info.append(el("strong", { "data-field": "name" }, p.name || "Perangkat tanpa nama"));
    const meta = el("div", { class: "dev-meta" });
    meta.append(el("span", { "data-field": "status", "data-online": String(!!p.online) }, p.online ? "Terhubung" : "Terputus"));
    const r = p.route;
    if (r) meta.append(el("span", { "data-field": "route" },
      `${SOURCES[r.kind] ?? r.kind} (${r.class === "fast" || r.class === "cepat" ? "cepat" : "lambat"})`));
    if (p.pending_pair) meta.append(el("span", { "data-field": "pending" }, "Menunggu konfirmasi pemasangan"));
    const fn = focusNote(p);
    if (fn) meta.append(el("span", { "data-field": "focus" }, fn));
    if (state?.controlled_by?.peer === p.id) {
      meta.append(el("span", { "data-field": "controlling" }, "Sedang mengendalikan komputer ini"));
    }
    info.append(meta);
    if (p.last_error) info.append(el("p", { class: "dev-error", "data-field": "last_error" }, p.last_error));

    const acts = el("div", { class: "dev-actions" });
    const disconnect = btn("disconnect", p.online ? "Putuskan" : "Hentikan percobaan koneksi", () => run("peer_disconnect", { peer: p.id }));
    const focus = btn("focus", "Kendalikan", () => run("focus_set", { target: { type: "peer", peer: p.id } }),
      p.online ? {} : { disabled: "", title: "Perangkat sedang terputus" });
    if (p.online && state?.me?.controller && chord) focus.setAttribute("aria-describedby", "dev-return-shortcut");
    if (p.online) acts.append(focus, disconnect);
    else acts.append(btn("connect", "Sambungkan", () => run("peer_connect", { peer: p.id }, "Menyambungkan…")));
    row.append(info, acts);

    const details = el("details", { class: "dev-details" });
    if (expanded) details.setAttribute("open", "");
    details.append(el("summary", { "data-action": "details" }, "Izin dan pengaturan perangkat"));
    const caps = (p.caps ?? []).map((c) => CAPS[c] ?? c).join(", ");
    details.append(el("p", { "data-field": "caps" }, `Kemampuan: ${caps || "belum diketahui"}`));
    const manage = el("div", { class: "dev-actions" });
    if (!p.online) manage.append(focus, disconnect);
    if (forgetAsk === p.id) {
      manage.append(el("span", { "data-field": "forget-ask" }, `Lupakan ${p.name}? Anda perlu memasangkannya lagi untuk menyambung.`));
      manage.append(btn("forget-confirm", "Ya, lupakan", () => {
        forgetAsk = null;
        pendingPerms.delete(p.id);
        pendingOpts.delete(p.id);
        render();
        run("peer_forget", { peer: p.id }, "Perangkat dilupakan.");
      }));
      manage.append(btn("forget-cancel", "Batal", () => { forgetAsk = null; render(); }));
    } else {
      manage.append(btn("forget", "Lupakan perangkat", () => { forgetAsk = p.id; render(); }));
    }

    const mine = settle(pendingPerms, p.id, allPerms(p.my_perms));
    const fs = el("fieldset", { class: "dev-perms" });
    fs.append(el("legend", {}, `Izin Anda untuk ${p.name || "perangkat ini"}`));
    for (const [k, label] of PERMS) {
      fs.append(check(label, mine[k], () => {
        const perms = Object.fromEntries(PERMS.map(([pk]) => [pk, !!fs.querySelector(`[data-perm="${pk}"]`)?.checked]));
        pendingPerms.set(p.id, perms);
        change("peer_set_perms", { peer: p.id, perms }, "Izin diperbarui.", drop(pendingPerms, p.id, perms));
      }, { "data-perm": k }));
    }
    details.append(fs);
    const theirs = allPerms(p.their_perms);
    const on = PERMS.filter(([k]) => theirs[k]).map(([k]) => k);
    details.append(el("p", { "data-field": "their_perms" },
      `Izin dari ${p.name || "perangkat ini"}: ${on.length ? on.map((k) => THEIR[k]).join(", ") : "tidak ada"}.`));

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
    details.append(os, manage);
    row.append(details);
    return row;
  }
  const THEIR = {
    // Sudut pandang pengguna lokal. files_send milik lawan mengizinkan kita menerima.
    control: "mengendalikan perangkat",
    broadcast: "menyiarkan mouse dan keyboard",
    clip_read: "membaca papan klipnya",
    clip_write: "mengisi papan klipnya",
    files_send: "menerima berkas yang dikirim perangkat itu",
    files_receive: "mengirim berkas ke perangkat itu",
  };

  function candRow(c, i) {
    const row = el("li", { class: "dev-cand", "data-candidate": String(i) });
    const info = el("div", { class: "dev-info" });
    info.append(el("strong", { "data-field": "name" }, c.name || "Perangkat tanpa nama"));
    const meta = el("div", { class: "dev-meta" });
    meta.append(el("span", { "data-field": "source" }, SOURCES[c.source] ?? c.source));
    meta.append(el("span", { "data-field": "address" }, (c.addresses ?? []).join(", ") || c.ble_id || "Alamat belum tersedia"));
    if (c.paired_hint) meta.append(el("span", { "data-field": "paired" }, "Sudah dipasangkan"));
    info.append(meta);
    row.append(info);
    let endpoint = null;
    if (c.source === "ble") { if (c.ble_id) endpoint = { type: "ble", value: c.ble_id }; }
    else if (c.addresses?.length) {
      const parsed = parseManual(c.addresses[0], state?.me?.port || DEFAULT_PORT);
      endpoint = { type: "ip", value: parsed.ok ? parsed.canonical : c.addresses[0] };
    }
    const b = btn("pair", c.paired_hint ? "Pasangkan ulang" : "Pasangkan", () => run("pair_with", { endpoint }, `Memasangkan dengan ${c.name}…`));
    if (!endpoint) { b.disabled = true; b.setAttribute("disabled", ""); }
    row.append(b);
    return row;
  }

  const winOpen = () => {
    const u = state?.pairing?.open_until;
    return u != null && u > Date.now();
  };
  const countdownText = () =>
    `Masih menerima permintaan selama ${Math.max(0, Math.ceil((state.pairing.open_until - Date.now()) / 1000))} detik.`;
  function renderWindow() {
    const pv = state?.pairing;
    const info = el("div");
    info.append(el("h3", { id: "dev-h-win" }, "Pemasangan masuk"));
    const kids = [info];
    if (winOpen()) {
      info.append(el("p", { "data-field": "countdown" }, countdownText()));
      info.append(el("p", {}, `Di komputer lain, pilih Pasangkan di samping ${state?.me?.name || "nama komputer ini"}.`));
      info.append(el("p", { "data-field": "attempts" }, `Sisa percobaan: ${pv.attempts_left}`));
      kids.push(btn("pairing-close", "Tutup pemasangan", () => run("pairing_close", undefined)));
    } else {
      info.append(el("p", {}, "Beri perangkat lain waktu 60 detik untuk meminta pemasangan dengan komputer ini."));
      if (pv?.closed_reason) info.append(el("p", { "data-field": "closed_reason" }, CLOSED[pv.closed_reason] ?? pv.closed_reason));
      const listening = state?.me?.listening !== false;
      kids.push(btn("pairing-open", "Izinkan pemasangan", () => run("pairing_open", undefined, "Pemasangan dibuka."),
        listening ? {} : { disabled: "", title: "Aktifkan terima koneksi masuk di Pengaturan" }));
    }
    addresses.update(state?.me);
    winControls.replaceChildren(...kids);
    if (winOpen() && !timer) timer = setInterval(tick, 1000);
    else if (!winOpen() && timer) stopTimer();
  }
  function stopTimer() { if (timer) { clearInterval(timer); timer = null; } }
  function tick() {
    if (dead) return stopTimer();
    const c = winEl.querySelector('[data-field="countdown"]');
    // Memperbarui teks di tempat menjaga fokus pada tombol penutup.
    if (c && winOpen()) c.textContent = countdownText();
    else renderWindow();
  }

  function closeDialog() {
    if (dlg?.holdTimer) { clearTimeout(dlg.holdTimer); dlg.holdTimer = null; }
    dlg = null;
    dlgSlot.replaceChildren();
  }
  function renderActs(d) {
    const kids = [];
    const a = btn("pair-accept", "Cocok", () => answer(true));
    const r = btn("pair-reject", "Tidak cocok", () => answer(false));
    for (const b of [a, r]) if (d.sent) { b.disabled = true; b.setAttribute("disabled", ""); }
    if (d.hold) a.setAttribute("aria-disabled", "true"); // bukan disabled: fokus tidak boleh jatuh ke body
    kids.push(a, r);
    if (d.sent) kids.push(btn("pair-close", "Tutup", closeDialog), el("p", { role: "status" }, "Menunggu konfirmasi perangkat lain…"));
    d.acts.replaceChildren(...kids);
    if (d.sent) kids[2].focus?.();
  }
  function renderDialog() {
    if (!dlg) return dlgSlot.replaceChildren();
    const d = dlg;
    const box = el("div", { class: "dev-dialog", role: "dialog", "aria-modal": "true", "aria-labelledby": "dev-dlg-title", tabindex: "-1", "data-attempt": String(d.attempt) });
    box.append(el("h3", { id: "dev-dlg-title" }, "Cocokkan kode pemasangan"));
    box.append(el("p", { class: "dev-code", "data-field": "code", "aria-label": "Kode pemasangan" }, d.code));
    box.append(el("p", { "data-field": "peer_name" }, `Nama perangkat: ${d.name}`));
    box.append(el("p", { class: "dev-hint", "data-field": "name_note" },
      "Nama perangkat belum terverifikasi. Pastikan kode di kedua layar sama."));
    box.append(el("p", { class: "dev-hint", "data-field": "stale_note" },
      "Jika perangkat lain menolak, dialog ini dapat tetap terbuka hingga 120 detik. Menekan Cocok setelah itu tidak memasangkan perangkat."));
    if (d.changed) {
      box.append(el("p", { class: "dev-hint", role: "alert", "data-field": "changed_note" },
        "Permintaan baru menggantikan permintaan sebelumnya. Periksa ulang kode dan nama perangkat."));
    }
    const det = el("details", { "data-field": "fingerprint_box" });
    det.append(el("summary", {}, "Sidik jari perangkat"));
    det.append(el("code", { "data-field": "fingerprint" }, d.fingerprint));
    box.append(det);
    const fs = el("fieldset", {});
    fs.append(el("legend", {}, `Izin Anda untuk ${d.name || "perangkat ini"}`));
    for (const [k, label] of PERMS) {
      fs.append(check(label, d.perms[k], (v) => { d.perms[k] = v; }, { "data-dperm": k }));
    }
    box.append(fs);
    if (d.initiator) {
      box.append(check("Gunakan komputer ini sebagai pengendali", d.make, (v) => { d.make = v; }, { "data-dperm": "make_controller" }));
      box.append(el("p", { class: "dev-hint", "data-field": "controller_note" },
        "Pengendali dapat membaca data yang diteruskannya, termasuk ketikan, isi papan klip, dan berkas."));
    }
    d.box = box;
    d.acts = el("div", { class: "dev-actions" });
    d.error = el("p", { role: "alert", class: "dev-error", "data-pair-error": "" });
    box.append(d.error, d.acts);
    renderActs(d);
    const backdrop = el("div", { class: "dev-backdrop" });
    backdrop.addEventListener("pointerdown", (e) => { e.preventDefault?.(); d.box?.focus?.(); });
    backdrop.addEventListener("click", () => { d.box?.focus?.(); });
    dlgSlot.replaceChildren(backdrop, box);
    // Fokus awal pada dialog mencegah Enter menyetujui kode sebelum diperiksa.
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
    if (accept) { d.error.textContent = ""; d.sent = true; renderActs(d); } else closeDialog();
    const ok = await run("pairing_confirm", args, accept ? "Menunggu konfirmasi perangkat lain…" : "Pemasangan ditolak.");
    if (!ok && accept && !dead && dlg === d) {
      d.sent = false;
      renderActs(d);
      d.box.focus?.();
    }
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
      // Tolak permintaan lama sebelum menampilkan kode pengganti.
      const old = dlg;
      if (old?.holdTimer) { clearTimeout(old.holdTimer); old.holdTimer = null; }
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
        d.holdTimer = setTimeout(() => {
          d.holdTimer = null;
          if (dead || dlg !== d || !d.hold) return;
          d.hold = false;
          d.acts?.querySelector('[data-action="pair-accept"]')?.removeAttribute("aria-disabled");
        }, HOLD_MS);
        d.holdTimer?.unref?.();
      }
      renderDialog();
    } else if (ev.type === "pairing_result") {
      if (dlg?.attempt === ev.attempt) closeDialog();
      const t = ev.ok ? "Pemasangan berhasil" : `Pemasangan gagal: ${WHY[ev.why] ?? ev.why ?? "tidak diketahui"}`;
      say(t);
      if (!ev.ok) ctx.notify?.(t, { panel: "devices" });
    }
  }

  // Kunci fokus = wadah terdekat (peer | kandidat | section | slot) + atribut aksi/izin/opsi.
  const SCOPES = ["data-peer", "data-candidate", "data-section", "data-slot"];
  function focusKey() {
    const a = doc.activeElement;
    if (!a?.closest || !root.contains(a)) return null;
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
    const next = c?.querySelector(`[${k.at}="${k.v}"]`) ?? c?.querySelector('[data-action="forget-cancel"]') ?? c?.querySelector("summary");
    next?.focus?.();
  }
  function render() {
    const fk = focusKey();
    const isMac = (ctx.os ?? localOs()) === "macos";
    const osPerm = state?.os_permissions;
    const needMacPerm = isMac && osPerm && ["accessibility", "listen_events", "post_events"].some(
      (k) => osPerm[k] === "denied" || osPerm[k] === "not_determined",
    );
    permBanner.hidden = !needMacPerm;
    if (needMacPerm) {
      permBanner.replaceChildren(
        el("span", {}, "Sebagian izin macOS belum aktif agar kontrol mouse/keyboard dan sinkronisasi berjalan lancar."),
        btn("open-onboarding", "Buka panduan izin", () => ctx.show("onboarding")),
      );
    } else {
      permBanner.replaceChildren();
    }
    hint.hidden = state?.me?.controller !== false;
    hintText.textContent = hint.hidden ? "" : HINT_CONTROLLER;
    const f = state?.focus;
    back.replaceChildren(...(f && f.mode !== "local"
      ? [btn("focus-local", "Kembali ke komputer ini", () => run("focus_set", { target: { type: "local" } }))]
      : []));
    const peers = state?.peers ?? [];
    const open = new Set(Array.from(peersEl.querySelectorAll("[data-peer]"))
      .filter((row) => row.querySelector("details[open]")).map((row) => row.getAttribute("data-peer")));
    const header = el("h3", { id: "dev-h-peers", class: "dev-list-heading" }, "Perangkat tersimpan");
    const pl = el("ul", { class: "dev-list" });
    const chord = formatChord(state?.settings?.chord, ctx.os ?? localOs());
    pl.append(...peers.map((p) => peerRow(p, open.has(p.id), chord)));
    const shortcut = el("p", { id: "dev-return-shortcut", class: "dev-hint" }, `Kembali ke komputer ini: ${chord}.`);
    const canControl = state?.me?.controller && peers.some(p => p.online);
    const away = f && f.mode !== "local";
    if (chord && away) back.append(shortcut);
    peersEl.replaceChildren(header, ...(chord && canControl && !away ? [shortcut] : []), peers.length ? pl : el("p", { class: "dev-empty" },
      state ? "Belum ada perangkat yang dipasangkan." : "Menunggu daftar perangkat…"));
    const cands = state?.candidates ?? [];
    const nearby = el("div", { class: "dev-list-heading" });
    nearby.append(el("h3", { id: "dev-h-cand" }, "Perangkat terdekat"),
      btn("connect-address", "Sambung lewat alamat", () => ctx.show("connect")));
    const cl = el("ul", { class: "dev-list" });
    cl.append(...cands.map(candRow));
    candEl.replaceChildren(nearby);
    if (discovery.error) {
      candEl.append(el("p", { class: "dev-error", role: "alert" }, discovery.error),
        btn("lan-retry", "Coba lagi", () => discovery.retry?.()));
    }
    if (cands.length) candEl.append(cl);
    else if (!discovery.error) candEl.append(el("p", { class: "dev-empty" },
      "Belum ada perangkat ditemukan. Buka Tetituts di komputer lain pada jaringan yang sama."));
    candEl.hidden = !state;
    winEl.hidden = !state;
    renderWindow();
    restoreFocus(fk);
  }

  const stopListen = ctx.ipc.listen(ctx.ipc.EVENTS.pairing, onPairing);
  discovery.addEventListener("change", render);
  state = ctx.state?.get?.() ?? null;
  render();

  return {
    update(s) { if (dead) return; state = s ?? null; render(); },
    unmount() {
      dead = true;
      discovery.removeEventListener("change", render);
      stopListen();
      doc.removeEventListener("keydown", onKey);
      stopTimer();
      closeDialog();
      pendingPerms.clear();
      pendingOpts.clear();
      root.replaceChildren();
    },
  };
}

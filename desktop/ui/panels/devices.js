import { DEFAULT_PORT, lanDiscovery, localAddressList, PAIR_EXPIRED, parseManual, sortAddresses } from "./connect.js";
import { element } from "../lib/dom.js";
import { deviceCode, deviceLabel } from "../lib/device-label.js";
import { formatChord } from "../lib/keyboard.js";
import { localOs, supportFor } from "../lib/support.js";

// Izin yang SAYA berikan (proto::Perms). Setiap label menyebut siapa melakukan apa ke siapa,
// supaya arah izin tidak tertukar. `n` = nama perangkat lain.
const PERMS = [
  ["control", (n) => `Allow ${n} to control this computer`],
  ["broadcast", (n) => `Allow ${n} to broadcast mouse and keyboard input to this computer`],
  ["clip_read", (n) => `Allow ${n} to read this computer’s clipboard`],
  ["clip_write", (n) => `Allow ${n} to write to this computer’s clipboard`],
  ["files_send", (n) => `Allow this computer to send files to ${n}`],
  ["files_receive", (n) => `Allow ${n} to send files to this computer`],
];
const CAPS = {
  control_target: "Receives remote input",
  control_source: "Controls other devices",
  pointer_absolute: "Absolute pointer",
  clip_text: "Text clipboard",
  clip_files: "File clipboard",
  file_receive: "Receives files",
  file_send: "Sends files",
  broadcast_target: "Receives broadcasts",
  drag_source: "Drag from this device",
  drag_target: "Drop onto this device",
  layout_sync: "Layout sync",
  shared_pointer: "Shared pointer",
};
const SOURCES = { lan: "LAN", tailscale: "Tailscale", ble: "Bluetooth" };
const CLOSED = {
  expired: "Time expired",
  attempts_exhausted: "No attempts left",
  closed: "Closed",
  paired: "Paired successfully",
};
const WHY = { rejected: "rejected", failed: "the session ended before pairing completed", attempts_exhausted: "no attempts left", closed: "the pairing window was closed",
  target_window_closed: "select “Allow pairing” on the target device, then try again" };
const HINT_CONTROLLER =
  "Turn on “Control other devices” in Settings to use your mouse and keyboard on another device.";

// Pointer bersama: mouse dan keyboard sudah lintas perangkat tanpa peran pengendali.
const HINT_CONTROLLER_SHARED =
  "The shared pointer already works across devices. Turn on “Control other devices” in Settings to also take control from this list.";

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
  let pendingAnswer = null;
  let forgetAsk = null;
  // sumber|nama -> alamat pilihan pengguna (satu per kandidat). Kandidat bernama sama punya
  // alamat berbeda, jadi pilihan dipulihkan dari alamat yang masih ada di daftar kandidat itu;
  // alamat baru dari discovery tidak menghapus pilihan yang masih tersedia.
  const candAddr = new Map();
  // Tampilkan perubahan lokal sampai engine mengirim nilai yang sama.
  // ponytail: entri bertahan bila engine tak pernah memantulkan nilai persis; hapus juga saat sukses bila itu terjadi.
  const pendingPerms = new Map();
  const pendingOpts = new Map();
  const settle = (map, id, now) => { if (map.has(id) && same(map.get(id), now)) map.delete(id); return map.get(id) ?? now; };
  const drop = (map, id, v) => () => { if (map.get(id) === v) map.delete(id); };

  const el = element.bind(null, doc);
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
    i.addEventListener("change", () => {
      if (i.disabled) i.checked = i.hasAttribute("checked");
      else onChange(!!i.checked);
    });
    l.append(i, el("span", {}, label));
    return l;
  };

  const status = el("p", { class: "dev-status", role: "status", "aria-live": "polite" });
  // Wilayah hidup: keyboard mengetik di perangkat pemegang pointer, jadi serah-terima diumumkan.
  const pointerNote = el("p", { class: "dev-hint", "data-role": "pointer-note", role: "status", "aria-live": "polite" });
  pointerNote.hidden = true;
  const permBanner = el("div", { class: "dev-hint dev-perm-banner", "data-role": "macos-perm-banner" });
  permBanner.hidden = true;
  const hint = el("div", { class: "dev-hint dev-controller" });
  const hintText = el("span", { "data-hint": "controller", id: "dev-controller-hint" });
  hint.append(hintText, btn("settings", "Open Settings", () => ctx.show("settings")));
  const back = el("div", { "data-slot": "back" });
  const head = el("div", { class: "dev-head" });
  const heading = el("h2", { tabindex: "-1" }, "Devices");
  head.append(heading, back);
  const peersEl = el("section", { class: "dev-section", "aria-labelledby": "dev-h-peers", "data-section": "peers" });
  const candEl = el("section", { class: "dev-section", id: "dev-nearby", "aria-labelledby": "dev-h-cand", "data-section": "candidates" });
  const grid = el("div", { class: "dev-grid" });
  const winEl = el("section", { class: "dev-section", "aria-labelledby": "dev-h-win", "data-section": "pairing-window" });
  const winControls = el("div", { class: "dev-window-actions" });
  const localDetails = el("details", { class: "dev-details" });
  const localSummary = el("summary", { "data-field": "local-code" });
  const localId = el("code", { "data-field": "local-id" });
  localDetails.append(localSummary, localId, addresses.root);
  winEl.append(winControls, localDetails);
  const content = el("div");
  let firstUse;
  const dlgSlot = el("div", { "data-slot": "dialog" });
  root.replaceChildren(head, status, pointerNote, content, dlgSlot);

  // Pemberitahuan shell untuk galat terakhir; ditarik saat pesan berikutnya menggantikannya.
  let errNotice = 0;
  const dropNotice = () => { if (errNotice) { ctx.dismiss_notice?.(errNotice); errNotice = 0; } };
  const say = (t) => {
    if (dead) return;
    dropNotice();
    status.setAttribute("aria-live", "polite");
    status.textContent = t;
  };
  // Baris status terlihat: panel tampil dan kotaknya SELURUHNYA berada di irisan wadah gulir
  // (`main`) DAN viewport (pada jendela sempit halaman ikut bergulir). Baris yang terpotong
  // dianggap tidak terlihat: pesannya bisa terbaca tidak utuh atau tidak sama sekali.
  function statusVisible() {
    if (root.hidden) return false;
    const r = status.getBoundingClientRect?.();
    if (!r) return true;
    if (!(r.bottom > r.top)) return false; // tanpa tinggi: tidak tampil
    const box = root.closest?.("main")?.getBoundingClientRect?.();
    const vh = doc.defaultView?.innerHeight ?? Infinity;
    const top = Math.max(box?.top ?? 0, 0);
    const bottom = Math.min(box?.bottom ?? Infinity, vh);
    return r.top >= top && r.bottom <= bottom;
  }
  // Galat selalu ditulis ke baris status. Bila baris itu tidak terlihat (panel tersembunyi atau
  // tergulir), galat juga tampil sebagai pemberitahuan. Hanya satu yang diumumkan: teks ditulis
  // dulu tanpa region live (baris kosong tidak tampil sehingga baru bisa diukur sesudahnya),
  // lalu diumumkan lewat baris status bila terlihat, atau lewat pemberitahuan bila tidak.
  function sayError(t, opts) {
    if (dead) return;
    dropNotice();
    status.setAttribute("aria-live", "off");
    status.textContent = t;
    if (statusVisible()) {
      status.setAttribute("aria-live", "polite");
      status.textContent = "";
      status.textContent = t;
    } else errNotice = ctx.notify?.(t, opts) ?? 0;
  }
  async function run(cmd, args, okText) {
    try {
      await ctx.ipc.invoke(cmd, args);
      if (cmd === "pairing_confirm" && pendingAnswer !== args) return false;
      if (okText) say(okText);
      return true;
    } catch (e) {
      if (dead || (cmd === "pairing_confirm" && pendingAnswer !== args)) return false;
      const msg = e?.code === "bukan_pengendali" ? HINT_CONTROLLER : (typeof e?.message === "string" && e.message) || "Something went wrong.";
      if (cmd === "pairing_confirm" && dlg?.attempt === args.attempt) { say(msg); dlg.error.textContent = msg; }
      else sayError(msg);
      return false;
    }
  }
  async function change(cmd, args, okText, onFail) {
    if (!(await run(cmd, args, okText)) && !dead) { onFail?.(); render(); }
  }

  // Pointer bersama (`AppState.pointer_on`): pengikut tidak "mengendalikan" pemegang;
  // semua perangkat menyebut layar yang sama.
  function focusNote(p) {
    const f = state?.focus;
    if (state?.pointer_on === p.id) return "Pointer is on this device";
    if (f?.mode === "remote" && f.peer === p.id) return "You are controlling this device";
    if (f?.mode === "broadcast" && (f.members ?? []).some((m) => m.peer === p.id)) return "Receiving broadcast";
    return "";
  }
  function peerRow(p, expanded, chord) {
    const row = el("li", { class: "dev-peer", "data-peer": p.id });
    const info = el("div", { class: "dev-info" });
    const name = deviceLabel(state, p.id);
    info.append(el("strong", { "data-field": "name" }, name));
    const meta = el("div", { class: "dev-meta" });
    meta.append(el("span", { "data-field": "status", "data-online": String(!!p.online) }, p.online ? "Connected" : "Disconnected"));
    const r = p.route;
    if (r) meta.append(el("span", { "data-field": "route" },
      `${SOURCES[r.kind] ?? r.kind} (${r.class === "fast" || r.class === "cepat" ? "fast" : "slow"})`));
    if (r && p.os) {
      const label = supportFor(state?.support, { os: p.os, role: "target", feature: "inject", route: r.kind });
      if (label) meta.append(el("span", { "data-field": "control-support" }, `Remote control: ${label}`));
    }
    if (p.pending_pair) meta.append(el("span", { "data-field": "pending" }, "Waiting for pairing confirmation"));
    if (!p.online && p.connecting) meta.append(el("span", { "data-field": "connecting" }, "Trying to connect…"));
    const fn = focusNote(p);
    if (fn) meta.append(el("span", { "data-field": "focus" }, fn));
    if (state?.controlled_by?.peer === p.id) {
      meta.append(el("span", { "data-field": "controlling" }, "Controlling this computer"));
    }
    info.append(meta);
    // Catatan di bawah nama memakai lebar kartu penuh, bukan kolom info yang sempit.
    const notes = [];
    if (p.last_error) notes.push(el("p", { class: "dev-error", "data-field": "last_error" }, `Last error: ${p.last_error}`));

    const acts = el("div", { class: "dev-actions" });
    const disconnect = btn("disconnect", p.online ? "Disconnect" : "Cancel connection attempt", () => run("peer_disconnect", { peer: p.id }));
    if (p.online) {
      // Kendali hanya bisa dimulai bila komputer ini pengendali DAN perangkat itu mengizinkannya.
      const notController = state?.me?.controller === false;
      const why = !notController && !p.their_perms?.control ? `Allow this computer to control ${name} in that device’s permissions.` : "";
      const focus = btn("focus", "Take control", () => run("focus_set", { target: { type: "peer", peer: p.id } }));
      const described = [];
      if (notController || why) {
        focus.disabled = true;
        focus.setAttribute("disabled", "");
      }
      if (notController) described.push("dev-controller-hint"); // petunjuk pengendali di atas daftar
      else if (why) {
        const whyId = `dev-why-${p.id}`;
        notes.push(el("p", { class: "dev-hint", id: whyId, "data-field": "control-why" }, why));
        described.push(whyId);
      } else if (state?.me?.controller && chord && (state.focus?.mode ?? "local") === "local") described.push("dev-return-shortcut"); // saat jauh, petunjuk itu milik tombol Kembali
      if (described.length) focus.setAttribute("aria-describedby", described.join(" "));
      acts.append(focus, disconnect);
    } else {
      acts.append(btn("connect", "Connect", () => run("peer_connect", { peer: p.id }, "Connecting…")));
    }
    row.append(info, acts, ...notes);

    const details = el("details", { class: "dev-details" });
    if (expanded) details.setAttribute("open", "");
    details.append(el("summary", { "data-action": "details" }, "Device permissions and settings"));
    const caps = (p.caps ?? []).map((c) => CAPS[c] ?? c).join(", ");
    details.append(el("p", { "data-field": "caps" }, `Capabilities: ${caps || "unknown"}`));
    const manage = el("div", { class: "dev-actions" });
    // Hentikan percobaan hanya bila engine melaporkan percobaan menyambung yang masih berjalan.
    if (!p.online && p.connecting) manage.append(disconnect);
    if (forgetAsk === p.id) {
      manage.append(el("span", { "data-field": "forget-ask" }, `Forget ${name}? To connect again, you’ll need to pair it again.`));
      manage.append(btn("forget-confirm", "Yes, forget device", () => {
        forgetAsk = null;
        pendingPerms.delete(p.id);
        pendingOpts.delete(p.id);
        render();
        run("peer_forget", { peer: p.id }, "Device forgotten.");
      }));
      manage.append(btn("forget-cancel", "Cancel", () => { forgetAsk = null; render(); }));
    } else {
      manage.append(btn("forget", "Forget device", () => { forgetAsk = p.id; render(); }));
    }

    const mine = settle(pendingPerms, p.id, allPerms(p.my_perms));
    const fs = el("fieldset", { class: "dev-perms" });
    fs.append(el("legend", {}, `Permissions for ${name}`));
    for (const [k, label] of PERMS) {
      fs.append(check(label(name), mine[k], () => {
        const perms = Object.fromEntries(PERMS.map(([pk]) => [pk, !!fs.querySelector(`[data-perm="${pk}"]`)?.checked]));
        pendingPerms.set(p.id, perms);
        change("peer_set_perms", { peer: p.id, perms }, "Permissions updated.", drop(pendingPerms, p.id, perms));
      }, { "data-perm": k }));
    }
    details.append(fs);
    const theirs = allPerms(p.their_perms);
    const on = PERMS.filter(([k]) => theirs[k]).map(([k]) => k);
    details.append(el("p", { "data-field": "their_perms" },
      `What ${name} allows this computer to do: ${on.length ? on.map((k) => THEIR[k](name)).join(", ") : "none"}.`));

    const o = settle(pendingOpts, p.id, allOpts(p.options));
    const os = el("div", { class: "dev-options" });
    const sendOpt = () => {
      const on = (k) => !!os.querySelector(`[data-option="${k}"]`)?.checked;
      const v = { auto_connect: on("auto_connect"), swap_ctrl_cmd: on("swap_ctrl_cmd") };
      pendingOpts.set(p.id, v);
      change("peer_set_options", { peer: p.id, ...v }, "Options updated.", drop(pendingOpts, p.id, v));
    };
    os.append(check("Connect automatically", o.auto_connect, sendOpt, { "data-option": "auto_connect" }));
    os.append(check("Swap Ctrl and Cmd", o.swap_ctrl_cmd, sendOpt, { "data-option": "swap_ctrl_cmd" }));
    details.append(os, manage);
    row.append(details);
    for (const action of row.querySelectorAll("[data-action]")) action.setAttribute("aria-label", `${action.textContent} · ${name}`);
    return row;
  }
  const THEIR = {
    // Izin milik lawan, dari sudut pandang komputer ini. files_send milik lawan = lawan boleh mengirim ke kita.
    control: (n) => `control ${n}`,
    broadcast: (n) => `broadcast mouse and keyboard input to ${n}`,
    clip_read: (n) => `read the clipboard on ${n}`,
    clip_write: (n) => `write to the clipboard on ${n}`,
    files_send: (n) => `receive files from ${n}`,
    files_receive: (n) => `send files to ${n}`,
  };

  // Identitas kandidat: sumber + nama + id BLE + alamat (kandidat bernama sama punya alamat
  // berbeda). Bila identitas itu tidak ada lagi, fokus pindah ke judul daftar, bukan ke
  // kandidat lain yang kebetulan bernama sama.
  const candId = (c) => `${c.source}|${c.name}|${c.ble_id ?? ""}|${sortAddresses(c.addresses).join(",")}`;
  function candRow(c, i) {
    // data-cand-id: identitas stabil untuk memulihkan fokus walau urutan kandidat berubah.
    const row = el("li", {
      class: "dev-cand", "data-candidate": String(i), "data-cand-id": candId(c),
      "data-cand-base": `${c.source}|${c.name}|${c.ble_id ?? ""}`, "data-cand-addrs": sortAddresses(c.addresses).join(","),
    });
    const info = el("div", { class: "dev-info" });
    info.append(el("strong", { "data-field": "name" }, c.name || "Unnamed device"));
    const meta = el("div", { class: "dev-meta" });
    meta.append(el("span", { "data-field": "source" }, SOURCES[c.source] ?? c.source));
    // Beberapa alamat sudah tampil di <select>: jangan cetak dua kali.
    const multi = c.source !== "ble" && (c.addresses ?? []).length > 1;
    meta.append(el("span", { "data-field": "address" },
      multi ? `${c.addresses.length} addresses` : (c.addresses ?? []).join(", ") || c.ble_id || "Address unavailable"));
    if (c.paired_hint) meta.append(el("span", { "data-field": "paired" }, "Already paired"));
    info.append(meta);
    row.append(info);
    let endpoint = null;
    const list = c.source === "ble" ? [] : sortAddresses(c.addresses);
    const key = `${c.source}|${c.name}`;
    const saved = () => (candAddr.get(key) ?? []).find((a) => list.includes(a));
    let sel = null;
    // Saat diklik, nilai <select> baris ini sendiri yang dipakai.
    const addrOf = () => (sel && list.includes(sel.value) ? sel.value : saved() ?? list[0]);
    const toEndpoint = (addr) => {
      const parsed = parseManual(addr, state?.me?.port || DEFAULT_PORT);
      return { type: "ip", value: parsed.ok ? parsed.canonical : addr };
    };
    if (c.source === "ble") { if (c.ble_id) endpoint = { type: "ble", value: c.ble_id }; }
    else if (list.length) endpoint = toEndpoint(addrOf());
    // Lebih dari satu alamat: pengguna bisa mencoba alamat lain bila yang pertama gagal.
    if (list.length > 1) {
      sel = el("select", { "data-action": "address", "aria-label": `Address for ${c.name || "this device"}` });
      for (const a of list) sel.append(el("option", { value: a }, a));
      // Pulihkan dari pilihan tersimpan, bukan dari nilai bawaan <select> (opsi pertama).
      sel.value = saved() ?? list[0];
      sel.addEventListener("change", () => {
        candAddr.set(key, [...(candAddr.get(key) ?? []).filter((a) => !list.includes(a)), sel.value]);
      });
    }
    const b = btn("pair", c.paired_hint ? "Pair again" : "Pair", () => {
      const ep = c.source === "ble" ? endpoint : list.length ? toEndpoint(addrOf()) : null;
      if (ep) run("pair_with", { endpoint: ep }, `Pairing with ${c.name}…`);
    });
    if (!endpoint) { b.disabled = true; b.setAttribute("disabled", ""); }
    const acts = el("div", { class: "dev-actions" });
    if (sel) acts.append(sel);
    acts.append(b);
    row.append(acts);
    return row;
  }

  const winOpen = () => {
    const u = state?.pairing?.open_until;
    return u != null && u > Date.now();
  };
  const countdownText = () =>
    `Time left to receive requests: ${Math.max(0, Math.ceil((state.pairing.open_until - Date.now()) / 1000))} s.`;
  function renderWindow() {
    const pv = state?.pairing;
    const info = el("div");
    info.append(el("h3", { id: "dev-h-win" }, firstUse && !winOpen() ? "Add your first device" : "Incoming pairing"));
    const kids = [info];
    if (winOpen()) {
      info.append(el("p", { "data-field": "countdown" }, countdownText()));
      info.append(el("p", {}, `On the other computer, select Pair next to ${state?.me?.name || "this computer’s name"}.`));
      info.append(el("p", { "data-field": "attempts" }, `Attempts remaining: ${pv.attempts_left}`));
      kids.push(btn("pairing-close", "Close pairing", () => run("pairing_close", undefined)));
    } else {
      const listening = state?.me?.listening !== false;
      info.append(listening
        ? el("p", {}, firstUse
          ? "On one computer, allow pairing for 60 seconds. On the other, choose the nearby computer and select Pair."
          : "Allow another computer to pair with this one for 60 seconds.")
        : el("p", { id: "dev-listen-off", "data-field": "listening-off" }, "Incoming connections are off. Turn on “Accept incoming connections” in Settings to pair from another computer."));
      if (pv?.closed_reason) info.append(el("p", { "data-field": "closed_reason" }, CLOSED[pv.closed_reason] ?? pv.closed_reason));
      if (firstUse) kids.push(btn("find-nearby", "Pair with a nearby computer",
        () => candEl.querySelector('[id="dev-h-cand"]')?.focus?.(), { "aria-controls": "dev-nearby" }));
      if (!listening) kids.push(btn("settings", "Open Settings", () => ctx.show("settings")));
      kids.push(btn("pairing-open", firstUse ? "Allow pairing on this computer" : "Allow pairing", () => run("pairing_open", undefined, "Accepting pairing requests."),
        listening ? {} : { disabled: "", "aria-describedby": "dev-listen-off", title: "Turn on “Accept incoming connections” in Settings" }));
    }
    addresses.update(state?.me);
    const id = state?.me?.id;
    const code = deviceCode(state, id);
    localDetails.hidden = !code && addresses.root.hidden;
    localSummary.textContent = [code && `This computer’s ID · ${code}`, !addresses.root.hidden && "Local addresses"].filter(Boolean).join(" · ");
    localId.hidden = !id;
    if (localId.textContent !== id) localId.textContent = id ?? "";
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
    const restore = dlg;
    dlg = null;
    dlgSlot.replaceChildren();
    if (restore && !dead && !root.hidden) {
      const trigger = usable(restore.trigger);
      if (trigger && (attached(trigger) || trigger.isConnected)) trigger.focus?.();
      else if (!restoreFocus(restore.focus)) heading.focus?.();
    }
  }
  function renderActs(d) {
    for (const input of d.box.querySelectorAll("[data-dperm]")) {
      input.disabled = !!d.sent;
      if (d.sent) {
        input.setAttribute("disabled", "");
        const key = input.getAttribute("data-dperm");
        input.checked = key === "make_controller" ? d.sent.make_controller : d.sent.perms[key];
        if (input.checked) input.setAttribute("checked", "");
        else input.removeAttribute("checked");
      } else input.removeAttribute("disabled");
    }
    const kids = [];
    const a = btn("pair-accept", "Codes match", () => answer(true));
    const r = btn("pair-reject", "Codes differ", () => answer(false));
    for (const b of [a, r]) if (d.sent) { b.disabled = true; b.setAttribute("disabled", ""); }
    if (d.hold) a.setAttribute("aria-disabled", "true"); // bukan disabled: fokus tidak boleh jatuh ke body
    kids.push(a, r);
    if (d.sent) kids.push(btn("pair-close", "Close", closeDialog, { "aria-describedby": "dev-pair-wait" }),
      el("p", { id: "dev-pair-wait", role: "status" },
        `Waiting for ${d.name || "the other device"} to confirm. Closing this dialog keeps pairing in progress. You can change permissions in Devices after pairing.`));
    d.acts.replaceChildren(...kids);
    if (d.sent) kids[2].focus?.();
  }
  function renderDialog() {
    if (!dlg) return dlgSlot.replaceChildren();
    const d = dlg;
    const box = el("div", { class: "dev-dialog", role: "dialog", "aria-modal": "true", "aria-labelledby": "dev-dlg-title", tabindex: "-1", "data-attempt": String(d.attempt) });
    box.append(el("h3", { id: "dev-dlg-title" }, "Compare pairing codes"));
    const sas = el("p", { class: "dev-code" });
    sas.append(el("span", { class: "sr-only" }, `Pairing code ${Array.from(d.code).join(" ")}`),
      el("span", { "aria-hidden": "true", "data-field": "code" }, d.code));
    box.append(sas);
    box.append(el("p", { "data-field": "peer_name" }, `Device name: ${d.name}`));
    box.append(el("p", { class: "dev-hint", "data-field": "name_note" },
      "This device name is unverified. Choose “Codes match” only if both screens show the same code."));
    if (d.changed) {
      box.append(el("p", { class: "dev-hint", role: "alert", "data-field": "changed_note" },
        "A new request replaced the previous one. Check the code and device name again."));
    }
    const who = d.name || "this device";
    const fs = el("fieldset", {});
    fs.append(el("legend", {}, `Permissions for ${who}`));
    for (const [k, label] of PERMS) {
      fs.append(check(label(who), d.perms[k], (v) => { d.perms[k] = v; }, { "data-dperm": k }));
    }
    box.append(fs);
    if (d.initiator) {
      box.append(check("Use this computer as the controller", d.make, (v) => { d.make = v; }, { "data-dperm": "make_controller" }));
      box.append(el("p", { class: "dev-hint", "data-field": "controller_note" },
        "The controller can read the data it forwards, including keystrokes, clipboard contents, and files."));
    }
    // Rincian teknis di balik satu ringkasan: keputusan utama tetap kode + izin.
    const det = el("details", { "data-field": "fingerprint_box" });
    det.append(el("summary", {}, "Security details"));
    det.append(el("p", {}, "Device fingerprint:"), el("code", { "data-field": "fingerprint" }, d.fingerprint));
    det.append(el("p", { class: "dev-hint", "data-field": "stale_note" },
      "This dialog may stay open for up to 120 seconds after the other device declines. Choosing “Codes match” after a decline has no effect."));
    box.append(det);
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
    pendingAnswer = args;
    if (accept) { d.error.textContent = ""; d.sent = args; renderActs(d); } else closeDialog();
    const ok = await run("pairing_confirm", args, accept ? "Waiting for the other device to confirm…" : "Pairing declined.");
    if (!ok && accept && !dead && dlg === d) {
      pendingAnswer = d.sent = null;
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
      if (pendingAnswer?.attempt === ev.attempt) return;
      pendingAnswer = null;
      // Tolak permintaan lama sebelum menampilkan kode pengganti.
      const old = dlg;
      if (old?.holdTimer) { clearTimeout(old.holdTimer); old.holdTimer = null; }
      if (old && !old.sent && old.attempt !== ev.attempt) {
        try { Promise.resolve(ctx.ipc.invoke("pairing_confirm", rejectArgs(old.attempt))).catch(() => {}); } catch { /* best-effort */ }
      }
      const active = doc.activeElement;
      const trigger = root.contains(active) || active?.matches?.("button,input,select,a[href],summary") ? active : null;
      dlg = {
        trigger: old ? old.trigger : trigger,
        focus: old ? old.focus : focusKey(),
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
      if (pendingAnswer?.attempt === ev.attempt) pendingAnswer = null;
      if (dlg?.attempt === ev.attempt) closeDialog();
      if (ev.ok) say("Pairing succeeded");
      else sayError(ev.why === "expired" ? PAIR_EXPIRED : `Pairing failed: ${WHY[ev.why] ?? ev.why ?? "unknown reason"}`, { panel: "devices" });
    }
  }

  // Kunci fokus = wadah terdekat (peer | kandidat | section | slot) + atribut aksi/izin/opsi.
  const SCOPES = ["data-peer", "data-cand-id", "data-candidate", "data-section", "data-slot"];
  function focusKey() {
    const a = doc.activeElement;
    if (!a?.closest || !root.contains(a)) return null;
    // Judul daftar kandidat (tujuan fokus saat kandidat terfokus hilang) dibangun ulang tiap render.
    if (["dev-h-cand", "dev-h-peers"].includes(a.getAttribute("id"))) return { heading: a.getAttribute("id") };
    const at = ["data-perm", "data-option", "data-action"].find((x) => a.getAttribute(x) != null);
    if (!at) return null;
    for (const s of SCOPES) {
      const c = a.closest(`[${s}]`);
      if (c) {
        if (c.getAttribute(s) === "dialog") return null;
        const k = { s, sv: c.getAttribute(s), at, v: a.getAttribute(at) };
        if (s === "data-cand-id") { k.base = c.getAttribute("data-cand-base"); k.addrs = c.getAttribute("data-cand-addrs"); }
        return k;
      }
    }
    return null;
  }
  function usable(node) {
    if (!node || node.disabled || node.hasAttribute("disabled")) return null;
    for (let n = node; n; n = n.parentElement ?? n.parent) {
      const up = n.parentElement ?? n.parent;
      if (n.hidden || (up?.tagName === "DETAILS" && !up.hasAttribute("open") && n.tagName !== "SUMMARY")) return null;
    }
    return node;
  }
  function restoreFocus(k) {
    if (!k) return;
    if (k.heading) { const target = root.querySelector(`[id="${k.heading}"]`); target?.focus?.(); return !!target; }
    let c = Array.from(root.querySelectorAll(`[${k.s}]`)).find((r) => r.getAttribute(k.s) === k.sv);
    if (!c && k.s === "data-peer" && k.at === "data-perm") {
      missingPeer()?.focus?.();
      return true;
    }
    // Discovery menambah/mengurangi alamat kandidat yang sama: cari kandidat dengan nama sama
    // yang masih berbagi alamat. Bila tidak tepat satu, identitasnya ambigu (lihat di bawah).
    if (!c && k.base) {
      const was = new Set((k.addrs ?? "").split(",").filter(Boolean));
      const hits = Array.from(root.querySelectorAll("[data-cand-base]")).filter((r) => r.getAttribute("data-cand-base") === k.base
        && (r.getAttribute("data-cand-addrs") ?? "").split(",").some((x) => was.has(x)));
      if (hits.length === 1) c = hits[0];
    }
    // Target yang kini nonaktif (mis. Kendalikan setelah izin dicabut) tidak bisa difokus:
    // pindah ke kontrol aktif pertama pada baris yang sama.
    // Target harus aktif DAN terlihat: kontrol di dalam <details> tertutup (selain summary-nya)
    // atau di bawah elemen tersembunyi tidak bisa menerima fokus.
    const firstUsable = c ? Array.from(c.querySelectorAll("button")).find((b) => usable(b)) : null;
    const next = usable(c?.querySelector(`[${k.at}="${k.v}"]`)) ?? usable(c?.querySelector('[data-action="forget-cancel"]'))
      ?? firstUsable ?? usable(c?.querySelector("summary"))
      ?? (k.s === "data-cand-id" ? root.querySelector('[id="dev-h-cand"]') : null);
    next?.focus?.();
    return !!next;
  }
  function missingPeer() {
    say("This device is no longer paired. Choose another device or pair it again.");
    return peersEl.querySelector('[id="dev-h-peers"]');
  }
  let candSig = null;
  // Masih terpasang di panel (bukan simpul lama yang sudah diganti render).
  const attached = (e) => {
    let n = e;
    for (; n && n !== root; n = n.parentNode ?? n.parent) {
      const up = n.parentNode ?? n.parent;
      if (!up || !Array.from(up.children).includes(n)) return false;
    }
    return n === root;
  };
  function render() {
    const fk = focusKey();
    const focusedBefore = fk ? doc.activeElement : null;
    const isMac = (ctx.os ?? localOs()) === "macos";
    const osPerm = state?.os_permissions;
    const needMacPerm = isMac && osPerm && ["accessibility", "listen_events", "post_events"].some(
      (k) => osPerm[k] === "denied" || osPerm[k] === "not_determined",
    );
    permBanner.hidden = !needMacPerm;
    if (needMacPerm) {
      permBanner.replaceChildren(
        el("span", {}, "Open the permissions guide to enable mouse and keyboard control. You can still pair devices and review incoming files."),
        btn("open-onboarding", "Open permissions guide", () => ctx.show("onboarding")),
      );
    } else {
      permBanner.replaceChildren();
    }
    hint.hidden = state?.me?.controller !== false;
    hintText.textContent = hint.hidden ? "" : HINT_CONTROLLER;
    const f = state?.focus;
    const peers = state?.peers ?? [];
    // Tanpa `pointer_on` (mode pointer bersama mati atau belum ada pemegang): tidak tampil.
    const on = state?.pointer_on;
    const here = on && on === state?.me?.id;
    const enabled = state?.settings?.shared_pointer && (ctx.os ?? localOs()) !== "linux";
    const eligible = enabled && peers.some(p => p.online && !p.pending_pair && p.caps?.includes("shared_pointer") && p.my_perms?.control && p.their_perms?.control);
    pointerNote.hidden = !on && !enabled;
    if (!hint.hidden && on && eligible) hintText.textContent = HINT_CONTROLLER_SHARED;
    const onText = !on ? (!enabled ? "" : eligible ? "Shared pointer enabled. Waiting for a pointer holder." : "Shared pointer enabled. Connect a compatible device and allow control in both directions.") : here ? "Pointer is on this computer"
      : `Pointer is on ${deviceLabel(state, on, "another device")}`;
    // Hanya saat berubah: render ulang lain tidak boleh mengumumkannya lagi.
    if (pointerNote.textContent !== onText) pointerNote.textContent = onText;
    back.replaceChildren(...(f && f.mode !== "local"
      ? [btn("focus-local", on && !here ? "Bring pointer here" : "Return to this computer", () => run("focus_set", { target: { type: "local" } }))]
      : []));
    const open = new Set(Array.from(peersEl.querySelectorAll("[data-peer]"))
      .filter((row) => row.querySelector("details[open]")).map((row) => row.getAttribute("data-peer")));
    const header = el("h3", { id: "dev-h-peers", class: "dev-list-heading", tabindex: "-1" }, "Paired devices");
    const pl = el("ul", { class: "dev-list" });
    const chord = formatChord(state?.settings?.chord, ctx.os ?? localOs());
    pl.append(...peers.map((p) => peerRow(p, open.has(p.id), chord)));
    const canControl = state?.me?.controller && peers.some(p => p.online);
    const away = f && f.mode !== "local";
    // Saat jauh, petunjuk ini duduk di samping tombol berlabel sama: jangan ulangi labelnya.
    const shortcut = el("p", { id: "dev-return-shortcut", class: "dev-hint" }, away ? `Or press ${chord}.` : `Return to this computer: ${chord}.`);
    if (chord && away) back.append(shortcut);
    peersEl.replaceChildren(header, ...(chord && canControl && !away ? [shortcut] : []), peers.length ? pl : el("p", { class: "dev-empty" },
      state ? "No paired devices yet. Select Allow pairing on the other computer, then select Pair next to it under Nearby devices." : "Loading devices…"));
    // Match reading and keyboard order to the primary task, without detaching
    // controls on unrelated snapshots such as transfer progress.
    const empty = !!state && !peers.length;
    if (firstUse !== empty) {
      firstUse = empty;
      if (empty) {
        grid.replaceChildren(candEl, peersEl);
        content.replaceChildren(winEl, grid, permBanner, hint);
      } else {
        grid.replaceChildren(peersEl, candEl);
        content.replaceChildren(permBanner, hint, winEl, grid);
      }
    }
    const cands = state?.candidates ?? [];
    // Daftar kandidat dibangun ulang hanya bila isinya berubah: snapshot lain (mis. progres
    // transfer) tidak boleh melepas pemilih alamat yang sedang terbuka.
    const nextCandSig = JSON.stringify([cands, discovery.error ?? null, !!state, state?.me?.port ?? null]);
    if (nextCandSig !== candSig) {
      candSig = nextCandSig;
      const nearby = el("div", { class: "dev-list-heading" });
      nearby.append(el("h3", { id: "dev-h-cand", tabindex: "-1" }, "Nearby devices"),
        btn("connect-address", "Connect by address", () => ctx.show("connect", { manual: true })));
      const cl = el("ul", { class: "dev-list" });
      cl.append(...cands.map(candRow));
      candEl.replaceChildren(nearby);
      if (discovery.error) {
        candEl.append(el("p", { class: "dev-error", role: "alert" }, discovery.error),
          btn("lan-retry", "Try again", () => discovery.retry?.()));
      }
      if (cands.length) candEl.append(cl);
      else if (!discovery.error) candEl.append(el("p", { class: "dev-empty" },
        "No devices found yet. Open Tetituts on another computer on the same network."));
    }
    candEl.hidden = !state;
    winEl.hidden = !state;
    renderWindow();
    // Elemen terfokus yang masih terpasang tidak perlu (dan tidak boleh) difokus ulang.
    if (!(focusedBefore && attached(focusedBefore))) restoreFocus(fk);
  }

  const stopListen = ctx.ipc.listen(ctx.ipc.EVENTS.pairing, onPairing);
  discovery.addEventListener("change", render);
  state = ctx.state?.get?.() ?? null;
  render();

  return {
    showFilePermission(id) {
      const row = Array.from(peersEl.querySelectorAll("[data-peer]")).find((p) => p.getAttribute("data-peer") === id);
      if (!row) return missingPeer();
      row.querySelector("details").setAttribute("open", "");
      return row.querySelector('[data-perm="files_send"]');
    },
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

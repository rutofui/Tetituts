import { DEFAULT_PORT, parseManual, sortAddresses } from "../lib/addresses.js";
import { createAddressPicker, lanDiscovery, localAddressList } from "../lib/discovery.js";
import { element, listenerScope, preventRepeatedEnter } from "../lib/dom.js";
import { deviceCode, deviceLabel } from "../lib/device-label.js";
import { controlReason, crossing, showControl } from "../lib/control.js";
import { sessionReceiverLabel, sessionView, sharedPointerEnabled } from "../lib/session.js";
import { PAIR_EXPIRED, PERMS, allPerms, pairingRequests, pairingChoices, pairingDecision, pairingSummary } from "../lib/pairing.js";
import { formatChord } from "../lib/keyboard.js";
import { localOs, supportFor } from "../lib/support.js";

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
  folder_drag: "Cross-screen file drag",
  drag_target: "Drop onto this device",
  layout_sync: "Layout sync",
  shared_pointer: "Shared pointer",
};
const SOURCES = { lan: "LAN", tailscale: "Tailscale", ble: "Bluetooth" };
const PLATFORMS = { windows: "Windows", macos: "macOS", linux: "Linux" };
const CONNECTION = {
  pending: "Waiting for pairing confirmation",
  connected: "Connected",
  connecting: "Connecting…",
  disconnected: "Disconnected",
};
const connectionState = p => p.pending_pair ? "pending" : p.online ? "connected" : p.connecting ? "connecting" : "disconnected";
const CLOSED = {
  expired: "Time expired",
  attempts_exhausted: "No attempts left",
  closed: "Closed",
  paired: "Paired successfully",
};
const WHY = { rejected: "rejected", failed: "the session ended before pairing completed", attempts_exhausted: "no attempts left", closed: "the pairing window was closed",
  gagal_simpan: "could not save the pairing. Check storage and try again",
  target_window_closed: "select “Allow pairing” on the target device, then try again" };
const HINT_CONTROLLER =
  "Turn on “Control other devices” in Settings to use your mouse and keyboard on another device.";

// Pointer bersama: mouse dan keyboard sudah lintas perangkat tanpa peran pengendali.
const HINT_CONTROLLER_SHARED = "Shared pointer does not require the controller role. To switch to manual control, turn off shared pointer and enable “Control other devices” in Settings.";

const allOpts = (o) => ({ auto_connect: !!o?.auto_connect, swap_ctrl_cmd: !!o?.swap_ctrl_cmd });
const fileOptions = (o) => ({ files: { edge_send: !!o?.files?.edge_send, cross_screen: !!o?.files?.cross_screen, allow_drop: !!o?.files?.allow_drop, accept_direct: !!o?.files?.accept_direct } });
const HOLD_MS = 1000; // Cegah klik untuk kode lama menyetujui kode baru.
const same = (a, b) => JSON.stringify(a) === JSON.stringify(b);

export function mount(root, ctx) {
  const doc = root.ownerDocument;
  const subscriptions = listenerScope();
  const discovery = lanDiscovery(ctx);
  const pairing = pairingRequests(ctx, root);
  const addresses = localAddressList(doc, ctx.notify, ctx.toast);
  let state = null;
  let dead = false;
  let timer = null;
  let dlg = null;
  let pendingAnswer = null;
  let pendingGoal = null;
  let followup = null;
  let adding = false;
  let forgetAsk = null;
  const addressPicker = createAddressPicker(doc);
  // Each command replaces a whole group. Keep the latest edit visible while
  // serializing writes for the same peer and group, independently of other peers.
  const pendingPerms = new Map();
  const pendingOpts = new Map();
  const pendingFiles = new Map();
  const pendingLinks = new Map();
  function settle(map, id, now) {
    const edit = map.get(id);
    if (!edit) return;
    // A rapid undo can match a snapshot from before the first save. Keep
    // subsequent writes pending until their own command has completed.
    if (edit.sending && edit.saved) edit.observed = now;
    else if (same(edit.value, now) && (!edit.sending || same(edit.sending, now))) map.delete(id);
  }

  const el = element.bind(null, doc);
  const btn = (action, text, onClick, extra = {}) => {
    const b = el("button", { type: "button", "data-action": action, ...extra }, text);
    b.addEventListener("keydown", preventRepeatedEnter);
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
  // Shell mengumumkan lokasi pointer. Tambahkan hanya petunjuk penyiapan di sini.
  const pointerNote = el("p", { class: "dev-hint", "data-role": "pointer-note" });
  pointerNote.hidden = true;
  const permBanner = el("div", { class: "dev-hint dev-perm-banner", "data-role": "macos-perm-banner" });
  permBanner.hidden = true;
  const hint = el("div", { class: "dev-hint dev-controller" });
  const hintText = el("span", { "data-hint": "controller", id: "dev-controller-hint" });
  hint.append(hintText, btn("settings", "Open Settings", () => ctx.show("settings")));
  const head = el("div", { class: "dev-head" });
  const heading = el("h2", { id: "dev-h-peers", tabindex: "-1" }, "Paired devices");
  const addDevice = btn("add-device", "Add device", () => {
    if (!add.hidden) {
      adding = false;
      renderAdd();
      addDevice.focus?.();
    } else showAddDevice()?.focus?.();
  }, { "aria-controls": "dev-add" });
  head.append(heading, addDevice);
  const peersEl = el("section", { class: "dev-section panel-group", "aria-labelledby": "dev-h-peers", "data-section": "peers" });
  const candEl = el("section", { class: "dev-section panel-group", id: "dev-nearby", "aria-labelledby": "dev-h-cand", "data-section": "candidates" });
  const add = el("div", { class: "dev-add", id: "dev-add" });
  const next = el("div", { class: "dev-next", "data-section": "after-pairing" });
  next.hidden = true;
  const winEl = el("section", { class: "dev-section panel-group", "aria-labelledby": "dev-h-win", "data-section": "pairing-window" });
  const winControls = el("div", { class: "dev-window-actions" });
  const localDetails = el("details", { class: "dev-details" });
  const localSummary = el("summary", { "data-field": "local-code" });
  const localId = el("code", { "data-field": "local-id" });
  localDetails.append(localSummary, localId, addresses.root);
  winEl.append(winControls, localDetails);
  add.append(candEl, winEl);
  let firstUse;
  const dlgSlot = el("div", { "data-slot": "dialog" });
  root.replaceChildren(head, status, next, add, pointerNote, peersEl, permBanner, hint, dlgSlot);

  // Pemberitahuan shell untuk galat terakhir; ditarik saat pesan berikutnya menggantikannya.
  let errNotice = 0;
  let linkError = null;
  const dropNotice = () => { if (errNotice) { ctx.dismiss_notice?.(errNotice); errNotice = 0; } };
  const say = (t) => {
    if (dead) return;
    linkError = null;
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
    linkError = null;
    dropNotice();
    status.setAttribute("aria-live", "off");
    status.textContent = t;
    if (statusVisible()) {
      status.setAttribute("aria-live", "polite");
      status.textContent = "";
      status.textContent = t;
    } else errNotice = ctx.notify?.(t, opts) ?? 0;
  }
  async function run(cmd, args, okText, link) {
    try {
      await ctx.ipc.invoke(cmd, args);
      if (cmd === "pairing_confirm" && pendingAnswer !== args) return false;
      if (okText) say(okText);
      return true;
    } catch (e) {
      if (dead || (cmd === "pairing_confirm" && pendingAnswer !== args)) return false;
      const msg = e?.code === "bukan_pengendali" ? HINT_CONTROLLER : (typeof e?.message === "string" && e.message) || "Something went wrong.";
      if (cmd === "pairing_confirm" && dlg?.attempt === args.attempt) { say(msg); dlg.error.textContent = msg; }
      else if (!link || pendingLinks.get(link.id) === link) {
        sayError(msg);
        linkError = link;
      }
      return false;
    }
  }
  async function savePeer(map, id, value) {
    const edit = map.get(id) ?? {};
    edit.value = value;
    map.set(id, edit);
    if (edit.sending) return;
    const permissions = map === pendingPerms;
    while (map.get(id) === edit) {
      const sent = edit.sending = edit.value;
      edit.observed = null;
      try {
        if (permissions) await ctx.ipc.invoke("peer_set_perms", { peer: id, perms: sent });
        else await ctx.ipc.invoke("peer_set_options", { peer: id, ...sent });
        if (map.get(id) !== edit) return;
        edit.saved = sent;
      } catch (error) {
        if (map.get(id) !== edit) return;
        if (!same(sent, edit.value)) continue;
        // A successful earlier save may not have reached AppState yet.
        if (edit.saved) edit.value = edit.saved;
        else map.delete(id);
        edit.sending = null;
        if (edit.observed) settle(map, id, edit.observed);
        sayError(error?.message || "Something went wrong.");
        render();
        return;
      }
      if (!same(sent, edit.value)) continue;
      edit.sending = null;
      if (edit.observed) {
        settle(map, id, edit.observed);
        if (permissions && followup?.id === id) renderNext();
      }
      say(permissions ? "Permissions updated." : "Options updated.");
      return;
    }
  }

  // IPC acknowledges the command. Only a snapshot can say whether a link is up
  // or the engine is still retrying, including automatic retries after a failure.
  function connectionButton(p, phase) {
    const action = p.online || p.connecting ? "disconnect" : "connect";
    const label = p.online ? "Disconnect" : p.connecting ? "Cancel connection attempt" : "Reconnect";
    const button = btn(action, label, async () => {
      if (pendingLinks.has(p.id) || !attached(button)) return;
      if (linkError?.id === p.id) say("");
      const request = { id: p.id, phase };
      pendingLinks.set(p.id, request);
      button.setAttribute("aria-disabled", "true");
      await run(`peer_${action}`, { peer: p.id }, null, request);
      if (dead || pendingLinks.get(p.id) !== request) return;
      pendingLinks.delete(p.id);
      peersEl.querySelector(`[data-peer="${p.id}"]`)?.querySelector("[data-connection]")?.removeAttribute("aria-disabled");
    }, { "data-connection": "", "aria-describedby": `dev-status-${p.id}` });
    if (pendingLinks.has(p.id)) button.setAttribute("aria-disabled", "true");
    return button;
  }

  function peerRow(p, previous, chord, session) {
    const row = el("li", { class: "dev-peer", "data-peer": p.id });
    const info = el("div", { class: "dev-info" });
    const name = deviceLabel(state, p.id);
    const phase = connectionState(p);
    const identity = el("div");
    identity.append(el("strong", { "data-field": "name" }, name));
    info.append(el("span", { class: "dev-icon", "aria-hidden": "true", "data-icon": "computer", "data-os": p.os ?? "unknown" }), identity);
    const meta = el("div", { class: "dev-meta" });
    meta.append(el("span", { id: `dev-status-${p.id}`, "data-field": "status", "data-state": phase,
      "data-online": String(phase === "connected"), "aria-live": "polite" }, CONNECTION[phase]));
    if (PLATFORMS[p.os]) meta.append(el("span", { "data-field": "platform" }, PLATFORMS[p.os]));
    const r = p.online && p.route;
    if (r) meta.append(el("span", { "data-field": "route" },
      `${SOURCES[r.kind] ?? r.kind} (${r.class === "fast" || r.class === "cepat" ? "fast" : "slow"})`));
    if (phase === "connected" && session.receivers.has(p.id)) {
      const label = sessionReceiverLabel(state, session);
      meta.append(el("span", { "data-field": "focus" }, session.kind === "broadcast" ? `Broadcast · ${label}` : label));
    }
    if (phase === "connected" && state?.controlled_by?.peer === p.id) {
      meta.append(el("span", { "data-field": "controlling" }, "Controlling this computer"));
    }
    identity.append(meta);
    // Catatan di bawah nama memakai lebar kartu penuh, bukan kolom info yang sempit.
    const notes = [];
    if (phase === "disconnected" && p.last_error) notes.push(el("p", { class: "dev-hint" },
      "Check that Tetituts is open on the other computer and both devices can reach each other."));

    const acts = el("div", { class: "dev-actions" });
    if (phase === "connected" && showControl(state, p, ctx.os)) {
      const why = controlReason(state, p, ctx.os);
      const focus = btn("focus", `Control ${name}`, async () => {
        if (focus.disabled || ctx.pendingControl?.() || !attached(focus)) return;
        if (ctx.controlPeer) return ctx.controlPeer(p.id);
        focus.disabled = true;
        try {
          await run("focus_set", { target: { type: "peer", peer: p.id } });
        } finally {
          if (attached(focus)) focus.disabled = false;
        }
      });
      if (why) {
        focus.disabled = true;
        focus.setAttribute("disabled", "");
        if (state.me?.controller === false) focus.setAttribute("aria-describedby", "dev-controller-hint");
        else {
          const whyId = `dev-why-${p.id}`;
          notes.push(el("p", { class: "dev-hint", id: whyId, "data-field": "control-why" }, why));
          focus.setAttribute("aria-describedby", whyId);
        }
      } else if (chord && session.kind === "local") focus.setAttribute("aria-describedby", "dev-return-shortcut");
      acts.append(focus);
    }
    if (p.online || p.connecting || !p.pending_pair) acts.append(connectionButton(p, phase));
    row.append(info, acts, ...notes);

    const disclosure = (action, title) => {
      const box = el("details", { class: "dev-details", "data-pane": action });
      if (previous?.querySelector(`[data-pane="${action}"]`)?.hasAttribute("open")) box.setAttribute("open", "");
      box.append(el("summary", { "data-action": action }, title));
      return box;
    };
    const details = disclosure("details", "Permissions and settings");
    const manage = el("div", { class: "dev-actions" });
    if (forgetAsk === p.id) {
      manage.append(el("span", { "data-field": "forget-ask" }, `Forget ${name}? To connect again, you’ll need to pair it again.`));
      manage.append(btn("forget-confirm", "Yes, forget device", () => {
        forgetAsk = null;
        pendingPerms.delete(p.id);
        pendingOpts.delete(p.id);
        pendingFiles.delete(p.id);
        render();
        run("peer_forget", { peer: p.id }, "Device forgotten.");
      }));
      manage.append(btn("forget-cancel", "Cancel", () => { forgetAsk = null; render(); }));
    } else {
      manage.append(btn("forget", "Forget device", () => { forgetAsk = p.id; render(); }));
    }

    const mine = pendingPerms.get(p.id)?.value ?? allPerms(p.my_perms);
    const fs = el("fieldset", { class: "dev-perms" });
    fs.append(el("legend", {}, `Permissions for ${name}`));
    fs.append(el("p", { class: "dev-hint" }, "Changes take effect immediately."));
    for (const [k, label, group] of PERMS) {
      if (group) fs.append(el("h4", {}, group));
      fs.append(check(label(name), mine[k], () => {
        if (!attached(fs)) return;
        const perms = Object.fromEntries(PERMS.map(([pk]) => [pk, !!fs.querySelector(`[data-perm="${pk}"]`)?.checked]));
        void savePeer(pendingPerms, p.id, perms);
        if (followup?.id === p.id) {
          followup.previousPerms = null;
          renderNext();
        }
      }, { "data-perm": k }));
    }
    details.append(fs);
    const theirs = allPerms(p.their_perms);
    const on = PERMS.filter(([k]) => theirs[k]).map(([k]) => k);
    details.append(el("p", { "data-field": "their_perms" },
      `What ${name} allows this computer to do: ${on.length ? on.map((k) => THEIR[k](name)).join(", ") : "none"}.`));

    const o = pendingOpts.get(p.id)?.value ?? allOpts(p.options);
    const os = el("div", { class: "dev-options" });
    const sendOpt = () => {
      if (!attached(os)) return;
      const on = (k) => !!os.querySelector(`[data-option="${k}"]`)?.checked;
      const v = { auto_connect: on("auto_connect"), swap_ctrl_cmd: on("swap_ctrl_cmd") };
      void savePeer(pendingOpts, p.id, v);
    };
    os.append(check("Connect automatically", o.auto_connect, sendOpt, { "data-option": "auto_connect", class: "ui-switch", role: "switch" }));
    os.append(check("Swap Ctrl and Cmd", o.swap_ctrl_cmd, sendOpt, { "data-option": "swap_ctrl_cmd", class: "ui-switch", role: "switch" }));
    if (!p.pending_pair) {
      const { files } = pendingFiles.get(p.id)?.value ?? fileOptions(p.options);
      const group = el("fieldset", { class: "dev-perms dev-file-options" });
      group.append(el("legend", {}, "Quick file transfers"));
      const toggle = (key, label, allowed) => {
        const box = check(label, files[key], (value) => {
          if (!attached(group)) return;
          const current = pendingFiles.get(p.id)?.value?.files ?? files;
          const next = { ...current, [key]: value };
          if (value && (key === "edge_send" || key === "cross_screen")) {
            const other = key === "edge_send" ? "cross_screen" : "edge_send";
            next[other] = false;
            const otherInput = group.querySelector('[data-option="' + other + '"]');
            if (otherInput) otherInput.checked = false;
          }
          void savePeer(pendingFiles, p.id, { files: next });
        }, { "data-option": key, class: "ui-switch", role: "switch" });
        box.querySelector("input").disabled = !allowed && !files[key];
        group.append(box);
      };
      const os = ctx.os ?? localOs();
      if (os === "windows" || os === "macos") {
        const mac = os === "macos";
        toggle("cross_screen", `Drag files across screens to ${name}`, p.my_perms?.files_send);
        if (!mac) toggle("edge_send", `Send files at the screen edge to ${name}`, p.my_perms?.files_send);
        const sides = [...new Set((state.layout?.routes ?? [])
          .filter(r => r.from[0] === "self" && r.to[0] === p.id).map(r => r.side))];
        const reason = !p.my_perms?.files_send ? "Allow sending files above."
          : !p.online ? "Connect this device directly to use its edge."
          : !p.their_perms?.files_receive || !p.caps?.includes("file_receive") ? `Allow receiving files on ${name}.`
          : !sides.length ? "Place the displays next to each other."
          : (files.cross_screen || mac) && !p.caps?.includes("folder_drag") ? "Cross-screen drag needs a compatible Tetituts build on both devices (Windows or macOS)."
          : files.cross_screen || mac ? `Drag from ${mac ? "Finder" : "Explorer"} past the ${sides.join(" or ")} edge. Hold until the copy pointer reaches an open ${p.os === "macos" ? "Finder" : p.os === "windows" ? "Explorer" : "local"} folder on ${name}, then release. Press Esc to cancel.`
          : `Drag from Explorer to the ${sides.join(" or ")} edge to send immediately, before you release the mouse.${p.receive_label ? " Folder: " + p.receive_label : ""}`;
        group.append(el("p", { class: "dev-hint", "data-field": "edge-hint" }, reason),
          btn("edge-layout", "Arrange displays", () => ctx.show("layout", { device: p.id })));
        toggle("allow_drop", `Let ${name} drop files into open folders`, p.my_perms?.files_receive);
        group.append(el("p", { class: "dev-hint" }, mac
          ? "Use empty space in a local Finder folder. Allow Accessibility on this Mac to receive drops and Input Monitoring to drag from Finder."
          : "Enable this on the receiver. Drop in open local folders or on the Windows desktop. You can still review incoming files."));
        if (mac && ["accessibility", "listen_events"].some(key =>
          ["denied", "not_determined"].includes(state.os_permissions?.[key]))) {
          group.append(btn("drag-permissions", "Review Mac permissions", () => ctx.show("onboarding")));
        }
      }
      toggle("accept_direct", `Automatically accept direct file transfers from ${name}`, p.my_perms?.files_receive);
      group.append(el("p", { class: "dev-hint" }, !p.my_perms?.files_receive ? "Allow receiving files above."
        : state.settings?.auto_accept_files ? "Automatic acceptance is already on for all allowed devices in Settings."
        : "This device can save files without asking, including manual sends and allowed drops into other folders."));
      details.append(group);
    }
    details.append(os, manage);
    const diagnostics = disclosure("diagnostics", "Connection details");
    if (p.last_error) diagnostics.append(el("p", { "data-field": "last_error" }, `Previous error · ${p.last_error}`));
    if (p.addresses?.length) diagnostics.append(el("p", { "data-field": "addresses" }, `Known addresses · ${p.addresses.join(", ")}`));
    const caps = (p.caps ?? []).map((c) => CAPS[c] ?? c).join(", ");
    diagnostics.append(el("p", { "data-field": "caps" }, `Capabilities · ${caps || "unknown"}`));
    if (r && p.os) {
      const label = supportFor(state?.support, { os: p.os, role: "target", feature: "inject", route: r.kind });
      if (label) diagnostics.append(el("p", { "data-field": "control-support" }, `Remote control · ${label}`));
    }
    diagnostics.append(btn("review-network", "Network & Tailscale", () => ctx.show("connect")));
    const tools = el("div", { class: "dev-tools" });
    tools.append(details, diagnostics);
    row.append(tools);
    for (const action of row.querySelectorAll("[data-action]")) {
      if (action.getAttribute("data-action") !== "focus") action.setAttribute("aria-label", `${action.textContent} · ${name}`);
    }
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
    const { select: sel, current: addrOf } = addressPicker(c, list, {
      "data-action": "address", "aria-label": `Address for ${c.name || "this device"}`,
    });
    const toEndpoint = (addr) => {
      const parsed = parseManual(addr, state?.me?.port || DEFAULT_PORT);
      return { type: "ip", value: parsed.ok ? parsed.canonical : addr };
    };
    if (c.source === "ble") { if (c.ble_id) endpoint = { type: "ble", value: c.ble_id }; }
    else if (list.length) endpoint = toEndpoint(addrOf());
    const b = btn("pair", c.paired_hint ? "Pair again" : "Pair", () => {
      const ep = c.source === "ble" ? endpoint : list.length ? toEndpoint(addrOf()) : null;
      if (!ep || !attached(b) || pairing.pending()) return;
      pairing.start(ep, () => say(`Pairing with ${c.name || "this device"}…`))
        .catch(e => sayError(e?.message || "Could not start pairing."));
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
  function renderAdd() {
    add.hidden = !state || (!firstUse && !adding && !winOpen());
    addDevice.hidden = !state || firstUse || winOpen();
    addDevice.textContent = add.hidden ? "Add device" : "Done";
    addDevice.setAttribute("aria-expanded", String(!add.hidden));
    heading.textContent = firstUse ? "Add your first device" : "Paired devices";
    peersEl.hidden = firstUse;
  }
  function showAddDevice() {
    if (!state) return heading;
    adding = true;
    renderAdd();
    if (winOpen()) return winEl.querySelector('[data-action="pairing-close"]');
    const candidates = Array.from(candEl.querySelectorAll("[data-candidate]"));
    const first = candidates.find(row => !row.querySelector('[data-field="paired"]') && usable(row.querySelector('[data-action="pair"]')));
    return first?.querySelector('[data-action="pair"]') ?? candEl.querySelector('[id="dev-h-cand"]');
  }
  function renderWindow() {
    const pv = state?.pairing;
    const change = open => event => {
      const button = event.currentTarget ?? event.target;
      if (dead || !attached(button) || button.hasAttribute("aria-disabled") || winOpen() === open) return;
      say("");
      pairing.setWindow(open).catch(e => sayError(e?.message || "Could not change the pairing window."));
    };
    const info = el("div");
    info.append(el("h3", { id: "dev-h-win", class: "group-title", "data-icon": "computer" }, "Incoming pairing"));
    const kids = [info];
    if (winOpen()) {
      info.append(el("p", { "data-field": "countdown" }, countdownText()));
      info.append(el("p", {}, `On the other computer, select Pair next to ${state?.me?.name || "this computer’s name"}.`));
      info.append(el("p", { "data-field": "attempts" }, `Attempts remaining: ${pv.attempts_left}`));
      kids.push(btn("pairing-close", "Close pairing", change(false)));
    } else {
      const listening = state?.me?.listening !== false;
      info.append(listening
        ? el("p", {}, "Allow another computer to pair with this one for 60 seconds.")
        : el("p", { id: "dev-listen-off", "data-field": "listening-off" }, "Incoming connections are off. Turn on “Accept incoming connections” in Settings to pair from another computer."));
      if (pv?.closed_reason) info.append(el("p", { "data-field": "closed_reason" }, CLOSED[pv.closed_reason] ?? pv.closed_reason));
      if (!listening) kids.push(btn("settings", "Open Settings", () => ctx.show("settings")));
      kids.push(btn("pairing-open", "Allow pairing on this computer", change(true),
        listening ? {} : { disabled: "", "aria-describedby": "dev-listen-off", "data-tooltip": "Turn on “Accept incoming connections” in Settings" }));
    }
    addresses.update(state?.me);
    const id = state?.me?.id;
    const code = deviceCode(state, id);
    localDetails.hidden = !code && addresses.root.hidden;
    localSummary.textContent = [code && `This computer’s ID · ${code}`, !addresses.root.hidden && "Local addresses"].filter(Boolean).join(" · ");
    localId.hidden = !id;
    if (localId.textContent !== id) localId.textContent = id ?? "";
    winControls.replaceChildren(...kids);
    pairing.syncWindow(winOpen());
    if (winOpen() && !timer) timer = setInterval(tick, 1000);
    else if (!winOpen() && timer) stopTimer();
  }
  function stopTimer() { if (timer) { clearInterval(timer); timer = null; } }
  function tick() {
    if (dead) return stopTimer();
    const c = winEl.querySelector('[data-field="countdown"]');
    // Memperbarui teks di tempat menjaga fokus pada tombol penutup.
    if (c && winOpen()) c.textContent = countdownText();
    else { renderWindow(); renderAdd(); }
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
  function updateChoices(d) {
    for (const option of d.box.querySelectorAll("[data-preset]")) {
      option.setAttribute("aria-pressed", String(option.getAttribute("data-preset") === d.goal));
      option.disabled = !!d.sent;
    }
    for (const input of d.box.querySelectorAll("[data-dperm]")) {
      input.disabled = !!d.sent;
      if (d.sent) input.setAttribute("disabled", "");
      else input.removeAttribute("disabled");
      const key = input.getAttribute("data-dperm");
      input.checked = key === "make_controller" ? d.make : d.perms[key];
      if (input.checked) input.setAttribute("checked", "");
      else input.removeAttribute("checked");
    }
    d.summary.textContent = pairingSummary(d);
  }
  function renderActs(d) {
    updateChoices(d);
    const kids = [];
    const a = btn("pair-accept", "Codes match · Pair", () => d === dlg && answer(true), { "aria-describedby": "dev-pair-summary" });
    const r = btn("pair-reject", "Codes differ", () => d === dlg && answer(false));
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
    const box = el("div", { class: "dev-dialog", role: "dialog", "aria-modal": "true", "aria-labelledby": "dev-dlg-title", "aria-describedby": "dev-pair-code dev-pair-name", tabindex: "-1", "data-attempt": String(d.attempt) });
    box.append(el("h3", { id: "dev-dlg-title" }, "Compare pairing codes"));
    const sas = el("p", { class: "dev-code", id: "dev-pair-code" });
    sas.append(el("span", { class: "sr-only" }, `Pairing code ${Array.from(d.code).join(" ")}`),
      el("span", { "aria-hidden": "true", "data-field": "code" }, d.code));
    box.append(sas);
    box.append(el("p", { id: "dev-pair-name", "data-field": "peer_name" }, `Device name: ${d.name}`));
    box.append(el("p", { class: "dev-hint", "data-field": "name_note" },
      "This device name is unverified. Choose “Codes match” only if both screens show the same code."));
    if (d.changed) {
      box.append(el("p", { class: "dev-hint", role: "alert", "data-field": "changed_note" },
        "A new request replaced the previous one. Check the code and device name again."));
    }
    const who = d.name || "this device";
    const goals = el("div", { class: "dev-goals", role: "group", "aria-labelledby": "dev-goals-title" });
    for (const [key, label, perms] of pairingChoices(d, (ctx.os ?? localOs()) !== "linux")) {
      goals.append(btn("pair-goal", label, () => {
        if (d.sent || d !== dlg) return;
        d.goal = key;
        d.perms = allPerms(perms);
        d.make = key === "control" && d.initiator && !state?.me?.controller;
        updateChoices(d);
      }, { "data-preset": key }));
    }
    box.append(el("h4", { id: "dev-goals-title" }, "What should these computers share?"), goals);
    d.summary = el("p", { id: "dev-pair-summary", role: "status" });
    const customize = el("details", { "data-field": "customize" });
    customize.append(el("summary", {}, "Customize permissions"));
    const fs = el("fieldset", {});
    fs.append(el("legend", {}, `Permissions for ${who}`));
    const edit = (key, value) => {
      if (d.sent || d !== dlg) return;
      if (key === "make_controller") d.make = value;
      else d.perms[key] = value;
      d.goal = "custom";
      updateChoices(d);
    };
    if (d.initiator) {
      fs.append(check("Enable “Control other devices” on this computer", d.make, v => edit("make_controller", v), { "data-dperm": "make_controller" }));
      fs.append(el("p", { class: "dev-hint", "data-field": "controller_note" },
        "The controller can read the data it forwards, including keystrokes, clipboard contents, and files." +
        (state?.me?.controller ? " This setting is already on. Leaving this unchecked won’t turn it off." : "")));
    }
    for (const [k, label, group] of PERMS) {
      if (group) fs.append(el("h4", {}, group));
      fs.append(check(label(who), d.perms[k], v => edit(k, v), { "data-dperm": k }));
    }
    customize.append(fs);
    box.append(customize);
    // Rincian teknis di balik satu ringkasan: keputusan utama tetap kode + izin.
    const det = el("details", { "data-field": "fingerprint_box" });
    det.append(el("summary", {}, "Security details"));
    det.append(el("p", {}, "Device fingerprint:"), el("code", { "data-field": "fingerprint" }, d.fingerprint));
    det.append(el("p", { class: "dev-hint", "data-field": "stale_note" },
      "This dialog may stay open for up to 120 seconds after the other device declines. Choosing “Codes match” after a decline has no effect."));
    box.append(det, d.summary);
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
    pendingGoal = accept ? {
      outgoing: d.initiator && (d.goal === "control" || d.make),
      shared: d.goal === "shared",
    } : null;
    if (accept) { d.error.textContent = ""; d.sent = args; renderActs(d); } else closeDialog();
    const ok = await run("pairing_confirm", args, accept ? "Waiting for the other device to confirm…" : "Pairing declined.");
    if (!ok && accept && !dead && dlg === d) {
      pendingAnswer = d.sent = null;
      pendingGoal = null;
      renderActs(d);
      d.box.focus?.();
    }
  }
  function focusables(n, out = []) {
    for (const c of Array.from(n.children)) {
      if (c.hidden || (n.tagName === "DETAILS" && !n.hasAttribute("open") && c.tagName !== "SUMMARY")) continue;
      if (["BUTTON", "INPUT", "SUMMARY"].includes(c.tagName) && !c.disabled && !c.hasAttribute("disabled")) out.push(c);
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
  subscriptions.on(doc, "keydown", onKey);
  function onPairing(ev) {
    if (dead || !ev) return;
    if (ev.type === "pairing_prompt") {
      if (pendingAnswer?.attempt === ev.attempt) return;
      pendingAnswer = null;
      pendingGoal = null;
      // Tolak permintaan lama sebelum menampilkan kode pengganti.
      const old = dlg;
      if (old && old.attempt === ev.attempt && old.initiator === !!ev.initiator &&
        old.fingerprint === ev.fingerprint && old.code === ev.code && old.name === ev.name) return;
      if (old?.holdTimer) { clearTimeout(old.holdTimer); old.holdTimer = null; }
      if (old && !old.sent && old.attempt !== ev.attempt) {
        try { Promise.resolve(ctx.ipc.invoke("pairing_confirm", rejectArgs(old.attempt))).catch(() => {}); } catch { /* best-effort */ }
      }
      const active = doc.activeElement;
      const trigger = root.contains(active) || active?.matches?.("button,input,select,a[href],summary") ? active : null;
      dlg = {
        trigger: old ? old.trigger : trigger,
        focus: old ? old.focus : focusKey(),
        ...pairingDecision(ev, state),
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
      if (!dlg && !pendingAnswer && pairing.ignores(ev.attempt)) return;
      if ((dlg && dlg.attempt !== ev.attempt) || (pendingAnswer && pendingAnswer.attempt !== ev.attempt)) return;
      const approved = pendingAnswer?.accept && pendingAnswer.attempt === ev.attempt;
      if (approved && ev.ok && ev.peer) {
        pendingPerms.delete(ev.peer);
        pendingOpts.delete(ev.peer);
        pendingFiles.delete(ev.peer);
        // A re-pair may still have the previous session's permissions in state.
        const current = state?.peers?.find(p => p.id === ev.peer)?.my_perms;
        const previous = current && allPerms(current);
        followup = { id: ev.peer, ...pendingGoal,
          previousPerms: previous && !same(previous, pendingAnswer.perms) ? previous : null };
        adding = false;
        renderNext();
      }
      pendingAnswer = null;
      pendingGoal = null;
      if (dlg?.attempt === ev.attempt) closeDialog();
      if (ev.ok) say("Pairing succeeded");
      else sayError(ev.why === "expired" ? PAIR_EXPIRED : `Pairing failed: ${WHY[ev.why] ?? ev.why ?? "unknown reason"}`, { panel: "devices" });
    }
  }

  // PairingResult can precede the matching AppState. Never select another
  // peer by name and never send test input or files on the user's behalf.
  function renderNext() {
    if (!followup) {
      next.hidden = true;
      next.replaceChildren();
      return;
    }
    const { id, outgoing, shared } = followup;
    const peer = state?.peers?.find(p => p.id === id);
    const perms = allPerms(peer?.my_perms);
    if (peer?.my_perms && !same(perms, followup.previousPerms)) followup.previousPerms = null;
    const name = deviceLabel(state, id, "the paired computer");
    const controls = el("div", { class: "dev-actions" });
    const jump = (label, panel) => controls.append(btn(`next-${panel}`, label, () => ctx.show(panel)));
    const finish = (label, action = "finish") => controls.append(btn(action, label, () => {
      followup = null;
      renderNext();
      heading.focus?.();
    }));
    const wantsInput = outgoing || perms.control || perms.broadcast;
    let message;
    if (!peer || peer.pending_pair) message = "Waiting for this device to finish pairing.";
    else if (followup.previousPerms || pendingPerms.has(id) || !peer.my_perms) message = `Checking permissions for ${name}…`;
    else if (!peer.online) {
      message = `${name} is paired but not connected.`;
      controls.append(btn("next-connect", "Review connection", () => showDevice(id)?.focus?.()));
    } else if (state.controlled_by?.peer === id && (!perms.control || (state.controlled_by.broadcast && !perms.broadcast))) {
      message = `Waiting for the previous control session with ${name} to end.`;
    } else if (!wantsInput) {
      message = `Connected to ${name}.`;
      if (perms.files_send || perms.files_receive || perms.clip_read || perms.clip_write) {
        message += " Review the destination and permissions in Sharing.";
        jump("Open Sharing", "transfer");
      } else {
        message += ` No access granted to ${name}.`;
        controls.append(btn("next-permissions", "Review permissions", () => showDevice(id)?.focus?.()));
      }
    } else if ((ctx.os ?? localOs()) === "macos" && ["accessibility", "listen_events", "post_events"]
      .some(k => ["denied", "not_determined"].includes(state.os_permissions?.[k]))) {
      message = "Check this Mac’s input permissions to use the mouse and keyboard.";
      jump("Review permissions", "onboarding");
    } else if (shared && !state.settings?.shared_pointer) {
      message = "Turn on “Share one pointer across devices” on both computers.";
      jump("Open Settings", "settings");
    } else if (!shared && !outgoing && perms.control) {
      message = `To try controlling this computer, use the mouse and keyboard on ${name}. You can take back control from the tray.`;
    } else {
      const guidance = crossing(state, id);
      const reason = shared
        ? (!peer.their_perms?.control || !peer.my_perms?.control ? "Allow control on both computers." :
          !peer.caps?.includes("shared_pointer") || !state.pointer_on ? "Check shared pointer settings on both computers." : "")
        : controlReason(state, peer, ctx.os);
      if (reason || !guidance || followup.help) {
        message = reason || `Check the display positions and the edge connecting this computer to ${name}.`;
        jump("Arrange displays", "layout");
        jump("Open Settings", "settings");
      } else {
        const chord = formatChord(state.settings?.chord, ctx.os ?? localOs());
        message = `Return using the tray${chord ? ` or ${chord}` : ""}. ${guidance} Check that the pointer moves to ${name} and back.`;
        finish("It worked", "trial-done");
        controls.append(btn("next-help", "It didn’t work", () => {
          followup.help = true;
          renderNext();
          next.querySelector("button")?.focus?.();
        }));
      }
    }
    finish("Finish later");
    next.hidden = false;
    next.replaceChildren(el("p", {}, message), controls);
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
    const connection = k.s === "data-peer" && ["connect", "disconnect"].includes(k.v)
      ? usable(c?.querySelector("[data-connection]")) : null;
    const next = connection ?? usable(c?.querySelector(`[${k.at}="${k.v}"]`)) ?? usable(c?.querySelector('[data-action="forget-cancel"]'))
      ?? firstUsable ?? usable(c?.querySelector("summary"))
      ?? (k.s === "data-cand-id" ? root.querySelector('[id="dev-h-cand"]') : null);
    next?.focus?.();
    return !!next;
  }
  function missingPeer() {
    say("This device is no longer paired. Choose another device or pair it again.");
    return heading;
  }
  function showDevice(id, permission) {
    const row = Array.from(peersEl.querySelectorAll("[data-peer]")).find(p => p.getAttribute("data-peer") === id);
    if (!row) return missingPeer();
    const link = row.querySelector("[data-connection]");
    if (!permission && link && !state.peers.find(p => p.id === id)?.online) return link;
    row.querySelector("details").setAttribute("open", "");
    return permission ? row.querySelector(`[data-perm="${permission}"]`) : row.querySelector("summary");
  }
  function updateControl() {
    for (const button of peersEl.querySelectorAll('[data-action="focus"]')) {
      // Keep keyboard focus on this action until the engine reports a change.
      if (ctx.pendingControl?.()) button.setAttribute("aria-disabled", "true");
      else button.removeAttribute("aria-disabled");
    }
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
    const peers = state?.peers ?? [];
    const paired = new Set(peers.map(p => p.id));
    for (const map of [pendingPerms, pendingOpts, pendingFiles]) {
      for (const id of map.keys()) if (!paired.has(id)) map.delete(id);
    }
    if (!paired.has(forgetAsk)) forgetAsk = null;
    const session = sessionView(state, ctx.os);
    const enabled = sharedPointerEnabled(state, ctx.os);
    const eligible = enabled && peers.some(p => p.online && !p.pending_pair && p.caps?.includes("shared_pointer") && p.my_perms?.control && p.their_perms?.control);
    pointerNote.hidden = !enabled || session.kind !== "unknown";
    if (!hint.hidden && enabled) hintText.textContent = HINT_CONTROLLER_SHARED;
    pointerNote.textContent = pointerNote.hidden ? "" : eligible ? "Shared pointer enabled. Waiting for a pointer holder."
      : "Shared pointer enabled. Connect a compatible device and allow control in both directions.";
    const current = link => peers.some(p => p.id === link.id && connectionState(p) === link.phase);
    for (const link of pendingLinks.values()) if (!current(link)) pendingLinks.delete(link.id);
    if (linkError && !current(linkError)) say("");
    const previous = new Map(Array.from(peersEl.querySelectorAll("[data-peer]"), row => [row.getAttribute("data-peer"), row]));
    const pl = el("ul", { class: "dev-list" });
    const chord = formatChord(state?.settings?.chord, ctx.os ?? localOs());
    pl.append(...peers.map((p) => peerRow(p, previous.get(p.id), chord, session)));
    const shortcut = el("p", { id: "dev-return-shortcut", class: "dev-hint" }, `Return to this computer: ${chord}.`);
    const showHint = session.kind === "local" && chord && peers.some(p => !controlReason(state, p));
    peersEl.replaceChildren(...(showHint ? [shortcut] : []), peers.length ? pl : el("p", { class: "dev-empty" }, "Loading devices…"));
    updateControl();
    firstUse = !!state && !peers.length;
    if (winOpen()) adding = true;
    renderAdd();
    const cands = state?.candidates ?? [];
    // Daftar kandidat dibangun ulang hanya bila isinya berubah: snapshot lain (mis. progres
    // transfer) tidak boleh melepas pemilih alamat yang sedang terbuka.
    const needsNetwork = isMac && ["denied", "not_determined"].includes(osPerm?.local_network);
    const nextCandSig = JSON.stringify([cands, discovery.error ?? null, !!state, state?.me?.port ?? null, needsNetwork]);
    if (nextCandSig !== candSig) {
      candSig = nextCandSig;
      const nearby = el("div", { class: "dev-list-heading" });
      nearby.append(el("h3", { id: "dev-h-cand", class: "group-title", "data-icon": "devices", tabindex: "-1" }, "Nearby devices"),
        btn("connect-address", "Connect by address", () => ctx.show("connect", { manual: true })));
      const cl = el("ul", { class: "dev-list" });
      cl.append(...cands.map(candRow));
      candEl.replaceChildren(nearby);
      if (cands.length) candEl.append(el("p", { class: "dev-hint" },
        "Select Allow pairing on the other computer, then select Pair next to its name here."));
      if (discovery.error) {
        candEl.append(el("p", { class: "dev-error", role: "alert" }, discovery.error),
          btn("lan-retry", "Try again", () => discovery.retry?.()));
      }
      if (cands.length) candEl.append(cl);
      else {
        if (!discovery.error) {
          const empty = el("div", { class: "dev-nearby-empty" });
          empty.append(el("span", { class: "ui-empty-art", "aria-hidden": "true" }),
            el("p", { class: "dev-empty" }, "No devices found yet. Open Tetituts on a computer on the same network and select Allow pairing there."));
          candEl.append(empty);
        }
        const actions = el("div", { class: "dev-actions" });
        if (needsNetwork) actions.append(btn("network-permission", "Check Local Network access", () => ctx.show("onboarding")));
        if (!discovery.error) actions.append(btn("lan-search", "Search again", () => {
          discovery.retry?.();
          if (!discovery.error) say("Looking for nearby computers…");
        }));
        actions.append(btn("network", "Network & Tailscale", () => ctx.show("connect")));
        candEl.append(actions);
      }
    }
    pairing.refresh();
    candEl.hidden = !state;
    winEl.hidden = !state;
    renderWindow();
    renderNext();
    // Elemen terfokus yang masih terpasang tidak perlu (dan tidak boleh) difokus ulang.
    if (!(focusedBefore && attached(focusedBefore))) restoreFocus(fk);
  }

  subscriptions.add(ctx.ipc.listen(ctx.ipc.EVENTS.pairing, onPairing));
  subscriptions.on(discovery, "change", render);
  let lastView;
  function update(s) {
    if (dead) return;
    state = s ?? null;
    // Reconcile only with engine snapshots, never a local redraw of old data.
    for (const p of s?.peers ?? []) {
      if (pendingPerms.has(p.id)) settle(pendingPerms, p.id, allPerms(p.my_perms));
      if (pendingFiles.has(p.id)) settle(pendingFiles, p.id, fileOptions(p.options));
      if (pendingOpts.has(p.id)) settle(pendingOpts, p.id, allOpts(p.options));
    }
    // A transfer can deliver ten snapshots per second. Keep the actual buttons,
    // checkboxes and disclosures under the pointer while their data is unchanged.
    const view = JSON.stringify([ctx.os, s?.me, s?.peers, s?.roster, s?.candidates, s?.pairing, winOpen(),
      s?.focus, s?.controlled_by, s?.shared_controllers, s?.pointer_on, s?.session_blocked,
      s?.settings?.chord, s?.settings?.shared_pointer, s?.settings?.auto_accept_files, s?.os_permissions, s?.layout, s?.support,
      !!(followup && pendingPerms.has(followup.id))]);
    if (view === lastView) return updateControl();
    lastView = view;
    render();
  }
  update(ctx.state?.get?.());

  return {
    updateControl,
    showAddDevice,
    showDevice: id => showDevice(id),
    showFilePermission: id => showDevice(id, "files_send"),
    showClipboardPermission: (id, direction) => showDevice(id, direction === "write" ? "clip_write" : "clip_read"),
    update,
    unmount() {
      if (dead) return;
      dead = true;
      subscriptions.clear();
      pairing.stop();
      stopTimer();
      closeDialog();
      pendingPerms.clear();
      pendingOpts.clear();
      pendingFiles.clear();
      pendingLinks.clear();
      root.replaceChildren();
    },
  };
}

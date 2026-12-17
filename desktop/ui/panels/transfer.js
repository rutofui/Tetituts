import { listenerScope, preventRepeatedEnter } from "../lib/dom.js";
import { deviceLabel } from "../lib/device-label.js";
import { clipboardAccess, clipboardSummary, fileRecipients } from "../lib/sharing.js";
import { transferStatus } from "../lib/transfer-status.js";
import {
  createTransferTracker, fmtBytes, isActive, isTerminal, needsAction, needsAnswer, transferSignature,
} from "../lib/transfers.js";
import { invalidPublishName } from "../lib/validation.js";

const TRANSFER_EVENT = "tetituts://transfer";

const ANSWER_HOLD_MS = 8000;
const RESOLVE_HOLD_MS = 5000;

function errText(e) {
  return (e && typeof e.message === "string" && e.message) || "Something went wrong.";
}

export function mount(root, ctx) {
  const doc = root.ownerDocument;
  const subscriptions = listenerScope();
  let state = null;
  let selected = null; // Recipient and route as reviewed, for either selection gesture.
  let files = [];
  let sending = false;
  let picking = false;
  let dragging = false;
  let dragTarget = null;
  let dragPosition;
  let dropMsg = "";
  const tracker = createTransferTracker();
  let recipients = [];
  const answers = new Map(); // offer -> pending answer or retry message, scoped to that offer
  const cancelling = new Set(); // offer yang permintaan batalnya sudah dikirim
  // offer -> tanda tangan konflik saat transfer_resolve dikirim. Balasan IPC hanya berarti
  // perintah diterima; hasilnya tiba lewat snapshot/event. Kunci dilepas saat konflik itu
  // berubah (fase atau daftar entri), saat perintah gagal, atau setelah RESOLVE_HOLD_MS tanpa
  // perubahan (mis. engine menolak semua nama dengan Notice).
  const resolving = new Map();
  const conflictSig = (t) => JSON.stringify([t.state?.type, t.state?.entries ?? null]);
  const latestResolve = new Map(); // offer -> pengiriman transfer_resolve terbaru (untuk pesan hasil)
  const choices = new Map(); // offer -> Map(entry -> action)
  const drafts = new Map(); // offer -> Map(entry -> teks input nama)
  const notes = new Map(); // offer -> pesan galat/info lokal
  const seenStatus = new Map(); // offer -> teks status terakhir (untuk pengumuman)
  const mono = () => (typeof ctx.now === "function" ? ctx.now() : globalThis.performance.now());
  const cards = new Map(); // offer -> { li, sig, prog, line }: kartu dipakai ulang selama tanda tangannya sama
  const sigs = { zones: null, clip: null, files: null, sending: false };
  let stallTimer = null;
  let dead = false; // N3-1: IPC yang selesai setelah unmount tidak boleh memasang panel/timer lagi
  let clipMsg = "";
  let pausing = null;
  let sendingClip = false;

  function h(tag, attrs, ...kids) {
    const el = doc.createElement(tag);
    for (const [k, v] of Object.entries(attrs ?? {})) if (v !== null && v !== undefined && v !== false) el.setAttribute(k, v === true ? "" : v);
    for (const k of kids) {
      if (k === null || k === undefined || k === false) continue;
      if (typeof k === "string") { const s = doc.createElement("span"); s.textContent = k; el.appendChild(s); } else el.appendChild(k);
    }
    return el;
  }
  function text(tag, attrs, t) { const el = h(tag, attrs); el.textContent = t; return el; }
  function btn(label, onClick, attrs) {
    const b = text("button", { type: "button", ...(attrs ?? {}) }, label);
    b.addEventListener("keydown", preventRepeatedEnter);
    b.addEventListener("click", onClick);
    return b;
  }
  // setText: idempoten (render tiap snapshot), NBSP penanda di akhir diabaikan. shout: pengumuman
  // tindakan pengguna (dipanggil sebelum render); teks yang sama dengan sebelumnya diberi/dilepas
  // NBSP di akhir supaya wilayah aria-live tetap berubah dan diumumkan ulang.
  const setText = (el, t) => { if (el.textContent.replace(/\u00a0$/, "") !== t) el.textContent = t; };
  const shout = (el, t) => { el.textContent = el.textContent === t ? `${t}\u00a0` : t; };
  // Ganti anak hanya bila berbeda: elemen yang sama tidak dilepas (klik, dropdown, fokus aman).
  const sync = (box, kids) => {
    if (kids.length !== box.children.length || kids.some((k, i) => box.children[i] !== k)) box.replaceChildren(...kids);
  };

  // Kerangka tetap: judul dan wilayah aria-live dibuat sekali; render hanya mengganti isi kotak
  // dinamis, jadi pembaca layar melihat wilayah live yang sama antar snapshot.
  const title = (id, icon, label, attrs) => text("h3", { id, class: "group-title", "data-icon": icon, ...attrs }, label);
  const zoneBox = h("div", { role: "group", "aria-labelledby": "tr-recipient" });
  const heading = text("h2", {}, "Sharing");
  const dropHint = text("span", { id: "tr-drop-hint" }, "");
  const dropLive = text("p", { "aria-live": "polite", "data-drop-msg": "" }, "");
  const fileNames = h("ul", { class: "send-files", "aria-label": "Files to send" });
  const send = btn("Send files", sendFiles, { "data-action": "send-files", "data-fk": "send|confirm" });
  const cancel = btn("Cancel sending", () => {
    if (sending) return;
    files = [];
    selected = null;
    dropMsg = "";
    render();
    pick.focus?.();
  }, { "data-fk": "send|cancel" });
  const reviewTitle = text("h4", { id: "tr-tinjau-judul" }, "");
  const review = h("div", { "data-send-review": "", "data-fk": "send|review", tabindex: "-1", "aria-labelledby": "tr-tinjau-judul", role: "group" },
    reviewTitle, fileNames, send, cancel);
  const pick = btn("Choose files…", pickFiles, { "data-action": "pick-files", "data-fk": "send|pick", "aria-describedby": "tr-drop-hint" });
  const dropTitle = text("strong", {}, "Drop files here");
  const dropArea = h("div", { class: "file-drop" }, h("div", {}, dropTitle, dropHint), pick);
  const secZones = h("section", { class: "panel-group", "aria-labelledby": "tr-zona-judul", "data-zones": "" },
    title("tr-zona-judul", "files", "Send files"), dropArea,
    text("h4", { id: "tr-recipient" }, "Recipient"), zoneBox, review, dropLive);
  const listBox = h("div", {});
  const listHeading = title("tr-daftar-judul", "history", "Transfers", { tabindex: "-1" });
  const clearDone = btn("Clear history", () => {
    hide(tracker.visible(state?.transfers).filter(isTerminal).map(t => t.offer));
  }, { "data-fk": "t|clear" });
  const announce = text("p", { "aria-live": "polite", "data-announce": "" }, "");
  const actionList = h("ul", {});
  const secActions = h("section", { class: "panel-group", "aria-labelledby": "tr-action-title", "data-transfers": "pending" },
    title("tr-action-title", "files", "Needs your attention"), actionList);
  const secTransfers = h("section", { class: "panel-group", "aria-labelledby": "tr-daftar-judul", "data-transfers": "" },
    h("div", { class: "transfer-head" }, listHeading, clearDone), listBox, announce);
  const clipScope = text("p", { "data-clip-scope": "" }, "");
  const clipStatus = text("p", { "aria-live": "polite", "data-clip-status": "" }, "");
  const clipRoute = text("p", { "data-clip-route": "" }, "");
  const clipBox = h("div", {});
  const pause = btn("Pause sharing", toggleClipboard, { "data-fk": "c|pause" });
  const clipLive = text("p", { "aria-live": "polite", "data-clip-msg": "" }, "");
  const clipAuto = text("p", { class: "clip-auto" }, "New text may sync automatically to multiple devices, wherever your pointer is.");
  const clipHelp = h("details", { class: "clip-help" },
    text("summary", {}, "How sharing works"),
    text("p", {}, "“Send to” requests a single transfer. It cannot recall earlier copies."),
    text("p", {}, "Text already on the clipboard at launch or copied while paused requires an explicit send. Files need separate file permissions and may follow the controlled device."));
  const secClip = h("section", { class: "panel-group", "aria-labelledby": "tr-clip-judul", "data-clipboard": "" },
    h("div", { class: "transfer-head" }, title("tr-clip-judul", "clipboard", "Clipboard", { tabindex: "-1", "data-clipboard-title": "" }), pause),
    h("div", { class: "clip-summary" }, clipStatus, clipRoute, clipScope, clipLive, clipAuto),
    clipHelp, clipBox);
  const grid = h("div", { class: "transfer-grid" }, secActions, secZones, secClip, secTransfers);

  const nameOf = (id, origin) => deviceLabel(state, id, `device ${String(id ?? "").slice(0, 8)}`, [origin]);
  const routeName = (p, other) => p?.name && deviceLabel(state, p.device, p.name, [p, other]);

  // ---------------------------------------------------------------- data
  function ingestSnapshot(snapshot) {
    recipients = fileRecipients(snapshot);
    ingest(tracker.snapshot(snapshot, mono()));
  }

  function onTransferEvent(payload) {
    if (dead) return;
    const next = tracker.event(state, payload, mono());
    if (!next) return;
    ingest(next);
    render();
  }

  function ingest(next) {
    state = next;
    if (pausing && state?.clipboard?.paused === pausing.on) {
      clearTimeout(pausing.timer);
      pausing = null;
      ctx.refreshClipboard?.();
    }
    const live = new Set();
    for (const t of state?.transfers ?? []) {
      live.add(t.offer);
      const answer = answers.get(t.offer);
      if (answer && (!needsAnswer(t) || answer.sig !== transferSignature(t))) clearAnswer(t.offer);
      if (t.state?.type !== "conflict") { choices.delete(t.offer); drafts.delete(t.offer); }
      const held = resolving.get(t.offer);
      if (held && held.sig !== conflictSig(t)) { clearTimeout(held.timer); resolving.delete(t.offer); }
      if (!isActive(t)) cancelling.delete(t.offer);
    }
    for (const m of [choices, drafts, notes, seenStatus, cards, latestResolve, cancelling]) {
      for (const id of m.keys()) if (!live.has(id)) m.delete(id);
    }
    for (const k of answers.keys()) if (!live.has(k)) clearAnswer(k);
    for (const [k, held] of [...resolving]) if (!live.has(k)) { clearTimeout(held.timer); resolving.delete(k); }
    if (selected !== null && !recipients.some((z) => !z.why && matchesRoute(z))) {
      selected = null;
      dropMsg = "The target device is no longer available. Choose another device.";
    }
  }

  // ---------------------------------------------------------------- zona drop
  function say(msg) {
    dropMsg = msg;
    ctx.notify?.(msg);
    shout(dropLive, msg);
    render();
  }

  function recipientHint(recipients) {
    return recipients.some((x) => !x.why)
      ? "Select a target device to continue." : "Connect a device or check file permissions to continue.";
  }

  function showDrag(active) {
    dragging = active;
    const ready = dragging && !sending;
    if (!ready) previewDrop();
    if (ready) dropArea.setAttribute("data-dragging", "");
    else dropArea.removeAttribute("data-dragging");
    const instruction = files.length ? "Release to replace" : "Release to review";
    setText(dropTitle, ready ? instruction : "Drop files here");
  }

  function matchesRoute(zone) {
    return selected?.id === zone.id && selected.relayed === zone.relayed &&
      selected.via?.controller === zone.via?.controller && selected.via?.session === zone.via?.session &&
      selected.label === zone.label;
  }

  // Wry forwards WebView2 client pixels, AppKit points and GTK widget units.
  // Only Windows needs conversion to the WebView's CSS coordinates.
  function dropAt(position) {
    if (!state?.settings?.experimental?.drag_native || sending || dead
        || !Number.isFinite(position?.x) || !Number.isFinite(position?.y)) return null;
    const scale = state.backends?.session === "windows" ? doc.defaultView?.devicePixelRatio || 1 : 1;
    const node = doc.elementFromPoint?.(position.x / scale, position.y / scale)?.closest?.("[data-file-recipient]");
    if (!node || node.closest("[hidden]")) return null;
    const id = node.getAttribute("data-file-recipient");
    // Dropping on a disabled device must also clear any previous selection.
    return { node, zone: recipients.find(z => z.id === id && !z.why) };
  }

  function previewDrop(position) {
    dragPosition = position;
    const hit = dropAt(position);
    const next = hit?.zone ? hit.node : null;
    if (dragTarget === next) return;
    dragTarget?.removeAttribute("data-file-hover");
    dragTarget = next;
    dragTarget?.setAttribute("data-file-hover", "");
  }

  function drawFiles() {
    // Stale controls (including a second click) cannot remove a file from another batch.
    if (sigs.files === files && sigs.sending === sending) return;
    sigs.files = files;
    sigs.sending = sending;
    const batch = files;
    const names = batch.map(path => path.replace(/^.*[\\/]/, "") || path);
    const counts = new Map();
    for (const name of names) counts.set(name, (counts.get(name) ?? 0) + 1);
    fileNames.replaceChildren(...batch.map((path, index) => {
      const name = names[index];
      const display = counts.get(name) > 1 ? path : name;
      const remove = btn("×", () => {
        if (dead || sending || files !== batch) return;
        files = batch.filter((_, i) => i !== index);
        if (!files.length) selected = null;
        dropMsg = files.length ? `Removed ${name} from the selection. ${files.length} remaining.` : "Selection cleared.";
        render();
        const next = fileNames.children[Math.min(index, files.length - 1)]?.querySelector("button");
        (next ?? pick).focus?.();
      }, { "data-fk": `send|remove|${index}`, "data-action": "remove-file", "data-tooltip": "Remove from selection",
        "aria-label": `Remove ${display} from selection, item ${index + 1} of ${batch.length}`, "aria-disabled": sending ? "true" : null });
      return h("li", {}, text("bdi", { "data-tooltip": display === path ? null : path }, display), remove);
    }));
  }

  function stage(paths, navigate, position) {
    if (dead || !Array.isArray(paths) || !paths.length) return;
    if (sending) return say("A transfer offer is being sent. Wait for it to finish before adding more files.");
    const hit = dropAt(position);
    if (files.length || (navigate && (root.hidden || position)) || hit) selected = hit?.zone ?? null;
    files = [...paths];
    const z = recipients.find(matchesRoute);
    dropMsg = "";
    if (navigate && root.hidden) ctx.show?.("transfer");
    if (!z || z.why) shout(dropLive, recipientHint(recipients));
    render();
    if (root.hidden) ctx.notify?.("Files are ready for review.", { panel: "transfer", label: "Review files", review: true });
    else if (!z || z.why) {
      const available = [...zoneBox.querySelectorAll("button")].filter((b) => !b.hasAttribute("disabled"));
      const firstRecipient = available.find((b) => b.getAttribute("data-fk")?.endsWith("|pick"));
      (firstRecipient ?? available[0] ?? review).focus?.();
    } else review.focus?.();
  }

  async function pickFiles() {
    if (dead || picking || sending) return;
    picking = true;
    pick.setAttribute("aria-disabled", "true");
    pick.setAttribute("aria-busy", "true");
    const previous = files;
    try {
      const paths = await ctx.ipc.invoke("pick_send_files");
      if (files === previous) stage(paths, false);
    } catch (e) {
      if (!dead) say(`Could not choose files. ${errText(e)}`);
    } finally {
      picking = false;
      pick.removeAttribute("aria-busy");
      render();
    }
  }

  async function sendFiles() {
    const z = recipients.find(matchesRoute);
    if (sending || !files.length || !z || z.why) return;
    const paths = files;
    sending = true;
    dropMsg = "";
    render();
    try {
      await ctx.ipc.invoke("files_send", { peer: z.id, paths, relayed: !!z.relayed, ...(z.via && { via: z.via }) });
      if (dead) return;
      files = [];
      selected = null;
      dropMsg = `Requested transfer of ${paths.length} item${paths.length === 1 ? "" : "s"} to ${z.name}.`;
    } catch (e) {
      if (dead) return;
      dropMsg = `Could not send files to ${z.name}. ${errText(e)}`;
    } finally {
      sending = false;
    }
    const returnFocus = !files.length && !root.hidden && review.contains(doc.activeElement);
    shout(dropLive, dropMsg);
    render();
    if (returnFocus) pick.focus?.();
  }

  function drawZones() {
    const z = recipients.find(matchesRoute);
    drawFiles();
    showDrag(dragging);
    review.hidden = !files.length;
    setText(pick, files.length ? "Replace files…" : "Choose files…");
    setText(dropHint, files.length ? "New files replace this selection." : state?.settings?.experimental?.drag_native
      ? "Drop on a device here or on Home to choose it. Review before sending." : "Review before sending.");
    const destination = z ? ` for ${z.name}${z.label ? " · " + z.label : ""}${z.relayed ? " · via " + (z.controller || "controller") : ""}` : " selected";
    setText(reviewTitle, `Review ${files.length} item${files.length === 1 ? "" : "s"}${destination}`);
    setText(send, sending ? "Sending offer…" : z ? `Send files to ${z.name}` : "Send files");
    if (sending) send.setAttribute("aria-busy", "true");
    else send.removeAttribute("aria-busy");
    for (const [button, off] of [[pick, picking || sending], [send, sending || !z || !!z.why], [cancel, sending]]) {
      if (off) button.setAttribute("aria-disabled", "true");
      else button.removeAttribute("aria-disabled");
    }
    setText(dropLive, dropMsg || (files.length && !z ? recipientHint(recipients) : ""));
    const sig = JSON.stringify([recipients, selected, sending]);
    if (sig === sigs.zones) return;
    sigs.zones = sig;
    const kids = [];
    if (!recipients.length) kids.push(h("div", { class: "recipient-empty" },
      h("span", { class: "ui-empty-art", "aria-hidden": "true" }),
      h("div", {}, text("p", {}, "Pair or connect a device to send files."),
        btn("Open Devices", () => ctx.show?.("devices"), { class: "sharing-link", "data-fk": "z|devices" }))));
    for (const z of recipients) {
      const on = matchesRoute(z);
      const li = h("div", { "data-zone": z.id, "data-file-recipient": z.id, class: `zone${on ? " zone-on" : ""}${z.why ? " zone-off" : ""}` });
      const details = h("div", {}, text("strong", {}, z.name));
      if (z.relayed) details.appendChild(text("span", {}, z.controller ? "Via controller · " + z.controller : "Via controller"));
      if (z.label) details.appendChild(text("span", {}, `Destination folder: ${z.label}`));
      if (z.why) details.appendChild(text("span", { class: "zone-why" }, z.why));
      if (z.connect) details.appendChild(btn("Open Devices", () => ctx.show?.("devices", { device: z.id }),
        { class: "sharing-link", "data-fk": `z:${z.id}|open`, "aria-label": `Open Devices to connect ${z.name}` }));
      if (z.fix) details.appendChild(btn("Manage permissions", () => ctx.show?.("devices", { filesFor: z.id }),
        { class: "sharing-link", "data-fk": `z:${z.id}|perms`, "aria-label": `Manage permissions for ${z.name}` }));
      li.appendChild(details);
      const label = on ? "Selected" : "Select";
      li.appendChild(btn(label, () => {
        if (dead || sending || z.why || sig !== sigs.zones) return;
        selected = z;
        dropMsg = "";
        render();
        // Sending requires a separate action after reviewing the destination and files.
        if (files.length) review.focus?.();
      }, { disabled: !!z.why || sending, "aria-label": `${label}: ${z.name}`, "aria-pressed": on ? "true" : "false", "data-fk": `z:${z.id}|pick` }));
      kids.push(li);
    }
    zoneBox.replaceChildren(...kids);
  }

  // ---------------------------------------------------------------- daftar transfer
  function clearAnswer(offer) {
    clearTimeout(answers.get(offer)?.timer);
    answers.delete(offer);
  }

  async function answerOffer(t, li, action) {
    const { offer } = t;
    if (dead || cards.get(offer)?.li !== li || answers.get(offer)?.action) return;
    const request = { action, sig: transferSignature(t) };
    const retry = (error) => {
      if (dead || answers.get(offer) !== request) return;
      clearAnswer(offer);
      answers.set(offer, { error, sig: request.sig });
      render();
      shout(announce, `${t.label}. ${error}`);
    };
    answers.set(offer, request);
    // The IPC acknowledgement is not a state change. Wait for this offer's event
    // or snapshot, and never infer acceptance from a successful command alone.
    request.timer = setTimeout(() => retry("No confirmation yet. Check the transfer before trying again."), ANSWER_HOLD_MS);
    request.timer?.unref?.();
    render();
    try {
      await ctx.ipc.invoke("transfer_answer", { offer, accept: action === "accept", ...(t.review && { token: t.review.token }) });
    } catch (e) {
      retry(`Failed: ${errText(e)} Try again.`);
    }
  }

  // Kembalikan true bila engine menerima perintah. `isCurrent` (opsional): jawaban untuk
  // permintaan yang sudah digantikan tidak boleh menimpa pesan permintaan yang lebih baru.
  async function call(offer, cmd, args, okMsg, isCurrent) {
    let ok = true;
    let err = null;
    try {
      await ctx.ipc.invoke(cmd, args);
    } catch (e) {
      ok = false;
      err = e;
    }
    if (isCurrent && !isCurrent()) return ok;
    if (ok) { if (okMsg) notes.set(offer, okMsg); else notes.delete(offer); }
    else {
      notes.set(offer, `Failed: ${errText(err)}`);
      cancelling.delete(offer);
    }
    render();
    const n = notes.get(offer);
    if (n) shout(announce, n);
    return ok;
  }

  function renderConflict(t, li) {
    const entries = t.state.entries ?? [];
    const ch = choices.get(t.offer) ?? new Map();
    const dr = drafts.get(t.offer) ?? new Map();
    choices.set(t.offer, ch);
    drafts.set(t.offer, dr);
    const fk = (what, entry) => `t:${t.offer}|${what}|${entry}`;
    // Selama transfer_resolve berjalan, pilihan yang dikirim dikunci agar layar sama dengan yang diproses backend.
    const locked = resolving.has(t.offer);
    const lock = (attrs) => (locked ? { ...attrs, "aria-disabled": "true" } : attrs);
    const ul = h("ul", { "data-conflicts": "" });
    const inputs = new Map();
    for (const entry of entries) {
      const row = h("li", { "data-entry": entry });
      row.appendChild(text("span", {}, entry));
      const input = h("input", { type: "text", "aria-label": `New name for ${entry}`, placeholder: "New name", "data-fk": fk("name", entry), readonly: locked });
      input.value = dr.get(entry) ?? "";
      inputs.set(entry, input);
      input.addEventListener("input", () => {
        const card = cards.get(t.offer);
        if (card?.li !== li || resolving.has(t.offer)) return;
        dr.set(entry, input.value);
        // Editing invalidates even a bulk choice. Keep the live input node
        // and its selection, including during IME composition and progress events.
        const cleared = ch.delete(entry);
        if (cleared) {
          for (const button of row.querySelectorAll("button")) button.setAttribute("aria-pressed", "false");
          apply.setAttribute("aria-disabled", "true");
        }
        setText(summary, input.value ? "Select Rename or press Enter to confirm the new name." : "No action selected");
        const hadNote = notes.delete(t.offer);
        if (hadNote) {
          const note = li.querySelector("[data-note]");
          if (note) note.hidden = true;
        }
        if (hadNote || cleared) card.sig = cardSig(t);
      });
      row.appendChild(input);
      const pick = (action) => { if (resolving.has(t.offer)) return; ch.set(entry, action); notes.delete(t.offer); render(); };
      const doRename = () => {
        if (resolving.has(t.offer)) return;
        const name = input.value ?? "";
        dr.set(entry, name);
        if (invalidPublishName(name)) {
          ch.delete(entry);
          notes.set(t.offer, `Enter a valid new name for ${entry}. Avoid reserved names, path separators, and trailing spaces or periods.`);
          render();
          shout(announce, notes.get(t.offer));
          return;
        }
        pick({ type: "rename", name });
      };
      input.addEventListener("keydown", (e) => { if (e.key === "Enter" && !e.isComposing) { e.preventDefault?.(); doRename(); } });
      const c = ch.get(entry);
      const on = (type) => ({ "aria-pressed": String(c?.type === type) }); // pilihan terlihat pada tombolnya
      row.appendChild(btn("Rename", doRename, lock({ "data-fk": fk("rename", entry), ...on("rename") })));
      row.appendChild(btn("Skip", () => pick({ type: "skip" }), lock({ "data-fk": fk("skip", entry), ...on("skip") })));
      row.appendChild(btn("Retry save", () => pick({ type: "retry" }), lock({
        "data-fk": fk("retry", entry), ...on("retry"), "data-tooltip": "Try saving with the same name after moving the existing file",
      })));
      const summary = text("span", { "data-choice": "", "aria-live": "polite" }, c
        ? `Choice: ${c.type === "rename" ? `rename to ${c.name}` : c.type === "skip" ? "skip" : "retry with the same name"}`
        : input.value ? "Select Rename or press Enter to confirm the new name." : "No action selected");
      row.appendChild(summary);
      ul.appendChild(row);
    }
    li.appendChild(text("p", { class: "conflict-help" },
      "Retry save keeps the same name. Move the existing file first to free up that name. Tetituts preserves existing files."));
    if (entries.length > 1) {
      const all = (action) => { if (resolving.has(t.offer)) return; for (const e of entries) ch.set(e, action); notes.delete(t.offer); render(); };
      li.appendChild(h("div", { class: "conflict-bulk", role: "group", "aria-label": "Actions for all conflicting names" },
        btn("Skip all", () => all({ type: "skip" }), lock({ "data-fk": `t:${t.offer}|skip-all` })),
        btn("Retry all saves", () => all({ type: "retry" }), lock({ "data-fk": `t:${t.offer}|retry-all` }))));
    }
    li.appendChild(ul);
    const ready = () => entries.length > 0 && entries.every((entry) => {
      const action = ch.get(entry);
      const value = inputs.get(entry).value;
      return action && value === (dr.get(entry) ?? "")
        && (action.type !== "rename" || (action.name === value && !invalidPublishName(value)));
    });
    const apply = btn("Apply choices", () => {
      if (cards.get(t.offer)?.li !== li || resolving.has(t.offer)) return;
      // Validate the visible value again in case the WebView missed an input event.
      if (!ready()) {
        for (const [entry, input] of inputs) {
          if (input.value !== (dr.get(entry) ?? "")) {
            dr.set(entry, input.value);
            ch.delete(entry);
          }
        }
        notes.set(t.offer, "Choose an action for each conflicting name.");
        render();
        shout(announce, notes.get(t.offer));
        return;
      }
      // Setiap pengiriman punya identitas sendiri: jawaban terlambat dari pengiriman lama
      // tidak boleh melepas kunci pengiriman yang lebih baru.
      const held = { sig: conflictSig(t), timer: null };
      const unlock = () => {
        if (resolving.get(t.offer) !== held) return;
        clearTimeout(held.timer);
        resolving.delete(t.offer);
        if (!dead) render();
      };
      resolving.set(t.offer, held);
      latestResolve.set(t.offer, held);
      render(); // N3-3: tombol memberi tanda sibuk selama menunggu backend
      const actions = entries.map((entry) => ({ entry, action: ch.get(entry) }));
      call(t.offer, "transfer_resolve", { offer: t.offer, actions }, "Choices submitted.", () => resolving.get(t.offer) === held || latestResolve.get(t.offer) === held).then((ok) => {
        if (!ok) return unlock();
        // Engine menerima perintah; batas waktu cadangan dihitung sejak itu.
        if (dead || resolving.get(t.offer) !== held) return;
        held.timer = setTimeout(unlock, RESOLVE_HOLD_MS);
        held.timer?.unref?.();
      });
    }, { "data-fk": `t:${t.offer}|apply`, ...(ready() && !locked ? {} : { "aria-disabled": "true" }), ...(locked ? { "aria-busy": "true" } : {}) });
    li.appendChild(apply);
  }

  function dragHandle(t, entry) {
    const handle = text("span", { "data-drag-copy": "", "data-tooltip": "Drag to a folder to make a copy" }, "Drag to copy");
    let down = null;
    const clear = () => { down = null; };
    handle.addEventListener("pointerdown", (event) => {
      if (event.button !== 0 || event.isPrimary === false) return;
      down = { x: event.clientX, y: event.clientY, id: event.pointerId };
      handle.setPointerCapture?.(event.pointerId);
    });
    for (const type of ["pointerup", "pointercancel", "lostpointercapture"]) handle.addEventListener(type, clear);
    handle.addEventListener("pointermove", (event) => {
      if (!down || down.id !== event.pointerId) return;
      if (!(event.buttons & 1)) return clear();
      if (Math.hypot(event.clientX - down.x, event.clientY - down.y) < 5) return;
      clear();
      if (handle.hasPointerCapture?.(event.pointerId)) handle.releasePointerCapture(event.pointerId);
      if (dead || root.hidden || !root.contains(handle) || !state?.settings?.experimental?.drag_native) return;
      call(t.offer, "transfer_drag", { offer: t.offer, peer: t.peer, entry });
    });
    return handle;
  }

  function renderResults(t, li, entries) {
    const ul = h("ul", { "data-results": "" });
    for (const e of entries) {
      const o = e.outcome?.type;
      let s;
      if (o === "published") s = `Saved${e.outcome.renamed ? ` as ${e.outcome.renamed}` : ""}`;
      else if (o === "skipped") s = "Skipped";
      else s = "Failed";
      const item = text("li", { "data-entry": e.entry, "data-outcome": o ?? "" }, `${e.entry}: ${s}`);
      if (state.settings?.experimental?.drag_native && t.can_drag && t.direction === "receive"
          && t.state.type === "done" && !t.relay && o === "published") {
        item.appendChild(dragHandle(t, e.outcome.renamed ?? e.entry));
      }
      ul.appendChild(item);
    }
    li.appendChild(ul);
    // Hanya bila engine mengetahui folder terbit aktual tawaran ini (bukan papan klip/relay).
    if (t.direction === "receive" && t.can_reveal && entries.some((e) => e.outcome?.type === "published")) {
      li.appendChild(btn("Show files", () => call(t.offer, "transfer_reveal", { offer: t.offer }), {
        "data-fk": `t:${t.offer}|reveal`, "aria-label": `Show ${t.label} in its folder`,
      }));
    }
  }

  function renderTransfer(t, changes) {
    const li = h("li", { "data-transfer": t.offer, "data-state": t.state?.type ?? "", "data-fk": `t:${t.offer}`, tabindex: "-1" });
    const via = nameOf(t.peer, t.origin);
    // PeerName = { device, name } (KLARIFIKASI KEPUTUSAN-KONTRAK); asal dibandingkan lewat device.
    const direct = t.origin?.device === t.peer;
    const from = t.origin?.name && !direct ? `, from ${routeName(t.origin)}` : "";
    const dir = t.direction === "receive"
      ? (direct ? `Receiving from ${via}` : `Receiving via ${via}${from}`)
      : `Sending via ${via}`;
    const summary = needsAnswer(t) ? li.appendChild(h("div", { class: "offer-summary" })) : li;
    summary.appendChild(text("strong", {}, `${dir}: ${t.label}`));
    const st = t.state ?? {};
    const answer = answers.get(t.offer);
    const { status, entries } = transferStatus(t, answer?.action);
    summary.appendChild(text("p", { "data-status": "" }, status));
    const prev = seenStatus.get(t.offer);
    if (needsAction(t)) li.setAttribute("data-awaiting", "");
    if (prev !== status && (prev !== undefined || needsAction(t))) changes.push(`${dir}: ${t.label}. ${status}.`);
    const previousPhase = cards.get(t.offer)?.li.getAttribute("data-state");
    if (previousPhase !== st.type && t.direction === "receive" && needsAction(t) && root.hidden) {
      const prompt = needsAnswer(t) ? "Accept or decline this transfer." : "Resolve file names to finish saving.";
      ctx.notify?.(`${dir}: ${t.label}. ${prompt}`, { panel: "transfer", label: "View transfer", offer: t.offer });
    }
    seenStatus.set(t.offer, status);

    let prog = null, line = null, estimate = null, deadline = null;
    if (needsAnswer(t) && Number.isFinite(t.total) && t.total >= 0) {
      summary.appendChild(text("p", { "data-size": "" }, `Size: ${fmtBytes(t.total)}`));
    }
    if (needsAnswer(t) && t.review?.drop_folder) {
      summary.appendChild(text("p", { "data-drop-folder": "", dir: "auto" }, 'Drop destination: ' + t.review.drop_folder));
    }
    if (needsAnswer(t) && t.review?.entries?.length) {
      const entries = t.review.entries;
      const details = summary.appendChild(h("details", { class: "offer-files" }));
      details.appendChild(text("summary", {}, `${entries.length} items · Review names and sizes`));
      const list = details.appendChild(h("ol", { dir: "ltr" }));
      let index = 0;
      const more = btn("Show more", () => appendPage());
      const appendPage = () => {
        const end = Math.min(index + 50, entries.length);
        while (index < end) {
          const [path, size] = entries[index++];
          list.appendChild(h("li", {}, text("bdi", { dir: "ltr" }, path), text("span", {}, ` · ${fmtBytes(size)}`)));
        }
        more.hidden = index === entries.length;
      };
      details.appendChild(more);
      appendPage();
    }
    if (needsAction(t)) deadline = summary.appendChild(text("p", { "data-deadline": "" }, ""));
    if (["running", "accepted", "suspended", "verified"].includes(st.type) || (st.type === "offered" && t.direction === "send")) {
      prog = li.appendChild(h("progress", { "aria-label": `Progress for ${t.label}` }));
      line = text("span", { "data-progress": "" }, "");
      estimate = text("span", { "data-estimate": "" }, "");
      li.appendChild(h("p", { class: "transfer-metrics" }, line, estimate));
    }

    if (needsAnswer(t)) {
      const actions = li.appendChild(h("div", { class: "offer-actions" }));
      for (const [action, idle, busy] of [["accept", "Accept", "Accepting…"], ["decline", "Decline", "Declining…"]]) {
        const label = answer?.action === action ? busy : idle;
        actions.appendChild(btn(label, () => answerOffer(t, li, action), {
          "aria-disabled": answer?.action ? "true" : null, "aria-busy": answer?.action === action ? "true" : null,
          "data-fk": `t:${t.offer}|${action}`, "aria-label": `${label} ${t.label}. ${dir}`,
        }));
      }
    }
    if (st.type === "conflict") renderConflict(t, li);
    if (entries?.length || st.type === "done") renderResults(t, li, entries);

    if (isActive(t) && !needsAnswer(t)) {
      if (cancelling.has(t.offer)) li.appendChild(text("p", { "data-cancel-sent": "" }, "Waiting for cancellation confirmation."));
      else li.appendChild(btn("Cancel transfer", () => {
        if (cancelling.has(t.offer)) return;
        cancelling.add(t.offer);
        notes.delete(t.offer);
        render();
        shout(announce, `Waiting for confirmation to cancel ${t.label}.`);
        call(t.offer, "transfer_cancel", { offer: t.offer });
      }, { "data-fk": `t:${t.offer}|cancel` }));
    }
    if (isTerminal(t)) {
      li.appendChild(btn("Hide", () => hide([t.offer]), { "data-fk": `t:${t.offer}|hide`, "aria-label": `Hide ${t.label} from the list` }));
    }
    const n = answer?.error ?? notes.get(t.offer);
    if (n) li.appendChild(text("p", { "data-note": "" }, n));
    return { li, prog, line, estimate, deadline };
  }

  // Sisa waktu menjawab tawaran masuk, diperbarui di tempat; kembalikan ms sampai detik berikutnya.
  function fillDeadline(c, t) {
    if (!c.deadline) return Infinity;
    const at = tracker.deadline(t.offer);
    c.deadline.hidden = at === undefined; // engine lama tanpa answer_in_ms: jangan menebak
    if (at === undefined) return Infinity;
    const left = at - mono();
    const secs = Math.max(0, Math.ceil(left / 1000));
    const action = t.state?.type === "conflict" ? "Resolve names" : "Respond";
    setText(c.deadline, secs > 0 ? `${action} in about ${secs} second${secs === 1 ? "" : "s"}.` : "Time to respond is almost up.");
    return secs > 0 ? left - (secs - 1) * 1000 : Infinity;
  }

  function hide(offers) {
    const a = doc.activeElement;
    // Tombol yang ditekan (Sembunyikan di kartu, atau Bersihkan riwayat) bisa hilang: fokus pindah
    // ke kartu tersisa pertama, atau ke judul daftar.
    const hadFocus = a && (listBox.contains(a) || a === clearDone);
    tracker.dismiss(state?.transfers, offers);
    render();
    const lost = !doc.activeElement || (!listBox.contains(doc.activeElement) && doc.activeElement !== clearDone) || clearDone.hidden;
    if (hadFocus && lost) (listBox.querySelector("[data-transfer]") ?? listHeading).focus?.();
    const message = offers.length > 1 ? `${offers.length} transfers hidden.` : "Transfer hidden.";
    if (ctx.toast) ctx.toast(message);
    else shout(announce, message);
  }

  // Semua yang memengaruhi isi kartu selain `done` (progres diperbarui di tempat).
  function cardSig(t) {
    const { done, answer_in_ms, ...rest } = t; // eslint-disable-line no-unused-vars
    const answer = answers.get(t.offer);
    return JSON.stringify([rest, state.settings?.experimental?.drag_native, nameOf(t.peer, t.origin), routeName(t.origin), notes.get(t.offer) ?? null,
      answer?.action, answer?.error, [...(choices.get(t.offer) ?? [])], cancelling.has(t.offer), resolving.has(t.offer)]);
  }

  // Update progress in place and wake when the displayed estimate expires.
  function fillProgress(c, t, now) {
    if (!c.prog) return Infinity;
    const measured = Number.isFinite(t.done) && t.done >= 0;
    const known = Number.isFinite(t.total) && t.total > 0;
    let line = measured ? fmtBytes(t.done) : "";
    if (known && measured) {
      c.prog.setAttribute("max", String(t.total));
      c.prog.setAttribute("value", String(Math.min(t.done, t.total)));
      const pct = Math.min(100, Math.floor((t.done / t.total) * 100));
      line += ` of ${fmtBytes(t.total)} (${pct}%)`;
    } else {
      c.prog.removeAttribute("value");
      c.prog.removeAttribute("max");
    }
    const estimate = tracker.estimate(t, now);
    setText(c.line, line);
    setText(c.estimate, estimate.text);
    return estimate.wake;
  }

  const listUl = h("ul", {});
  const listEmpty = text("p", { class: "transfer-empty" }, "No transfers yet.");
  function drawTransfers() {
    const list = tracker.visible(state?.transfers);
    const changes = [];
    const now = mono();
    let wake = Infinity;
    const lis = list.map((t) => {
      const sig = cardSig(t);
      let c = cards.get(t.offer);
      if (!c || c.sig !== sig) { c = { ...renderTransfer(t, changes), sig }; cards.set(t.offer, c); }
      wake = Math.min(wake, fillProgress(c, t, now), fillDeadline(c, t));
      return c.li;
    });
    // Keep time-sensitive decisions ahead of both sharing tools. Only move
    // the affected rows, never the whole grid or an unrelated focused field.
    const pending = list.filter(needsAction).length;
    secActions.hidden = !pending;
    sync(actionList, lis.slice(0, pending));
    sync(listUl, lis.slice(pending));
    clearDone.hidden = !list.some(isTerminal);
    setText(listEmpty, pending ? "No other transfers." : "No transfers yet.");
    sync(listBox, [list.length > pending ? listUl : listEmpty]);
    if (changes.length) setText(announce, changes.join(" "));
    // Transfer macet tidak memicu snapshot; timer ini yang menghapus laju basi.
    clearTimeout(stallTimer);
    stallTimer = wake === Infinity ? null : setTimeout(render, wake + 1);
    stallTimer?.unref?.();
  }

  // ---------------------------------------------------------------- clipboard
  async function toggleClipboard() {
    if (dead || pausing || !state?.clipboard) return;
    const on = !state.clipboard.paused;
    const request = pausing = { on };
    ctx.refreshClipboard?.();
    clipMsg = "";
    render();
    const fail = message => {
      if (dead || pausing !== request) return;
      pausing = null;
      ctx.refreshClipboard?.();
      clipMsg = message;
      if (root.hidden) ctx.notify?.(clipMsg);
      render();
    };
    try {
      await ctx.ipc.invoke("clipboard_pause", { on });
      // An IPC reply can precede the snapshot. Keep sending blocked until
      // the requested state is observed, including when switching views.
      if (dead || pausing !== request) return;
      request.timer = setTimeout(() => fail("Clipboard status did not change. Check sharing before copying sensitive text."), 5000);
      request.timer.unref?.();
    } catch (e) {
      fail(`Could not ${on ? "pause" : "resume"} sharing. ${errText(e)}`);
    }
  }

  function clipboardRow(p, sig) {
    const access = clipboardAccess(p);
    const name = nameOf(p.id);
    const local = nameOf(state.me?.id);
    const unavailable = p.pending_pair ? "Finish pairing first" : !p.online ? "Device disconnected"
      : !access.text && !access.files ? "Clipboard sharing is unavailable on this device" : "";
    const info = h("div", { class: "clip-info" });
    const fixes = h("div", { class: "clip-fixes" });
    const fix = (direction, label) => fixes.appendChild(btn(label, () => {
      if (!dead && sig === sigs.clip) ctx.show?.("devices", { clipboardFor: p.id, direction });
    }, { class: "sharing-link", "data-fk": `c|fix|${direction}|${p.id}`, "aria-label": `${label} for ${name}` }));
    let outgoing = unavailable;
    if (unavailable) {
      info.appendChild(text("span", {}, unavailable));
      if (!access.connected) fixes.appendChild(btn("Open Devices", () => ctx.show?.("devices", { device: p.id }),
        { class: "sharing-link", "data-fk": `c|open|${p.id}`, "aria-label": `Open Devices to connect ${name}` }));
    } else {
      if (!p.my_perms?.clip_read) {
        outgoing = `Allow ${name} to read this clipboard`;
        fix("read", "Review read access");
      } else if (!access.outgoing) outgoing = `On ${name}, allow ${local} to write to its clipboard`;
      let incoming = "";
      if (!p.my_perms?.clip_write) {
        incoming = `Allow ${name} to write to this clipboard`;
        fix("write", "Review write access");
      } else if (!access.incoming) incoming = `On ${name}, allow ${local} to read its clipboard`;
      if (!access.text) {
        if (!outgoing && !p.my_perms?.files_send) outgoing = "Allow sending files in Workspace → Devices";
        else if (!outgoing && !p.their_perms?.files_receive) outgoing = `Allow receiving files on ${name}`;
        if (!incoming && !p.my_perms?.files_receive) incoming = "Allow receiving files in Workspace → Devices";
        else if (!incoming && !p.their_perms?.files_send) incoming = `Allow sending files on ${name}`;
      }
      info.appendChild(h("div", { class: "clip-access" },
        text("span", { "data-allowed": !outgoing }, `Send · ${outgoing || "Allowed"}`),
        text("span", { "data-allowed": !incoming }, `Receive · ${incoming || "Allowed"}`)));
      if (!access.text) info.appendChild(text("span", {}, "Text sharing unavailable. Files require separate permissions."));
      else if (!access.mesh) info.appendChild(text("span", {}, "Automatic text sharing may require an update on this device."));
    }
    const why = state.clipboard?.paused ? "Sharing paused" : !state.clipboard ? "Checking status" : outgoing;
    if (fixes.children.length) info.appendChild(fixes);
    const sendClip = btn(`Send to ${name}`, async () => {
      if (dead || sig !== sigs.clip || sendingClip || pausing) return;
      if (why) {
        clipMsg = `Could not send the clipboard to ${name}. ${why}.`;
        shout(clipLive, clipMsg);
        return;
      }
      sendingClip = true;
      clipMsg = "";
      render();
      try {
        await ctx.ipc.invoke("clipboard_send", { peer: p.id });
      } catch (e) {
        if (!dead) clipMsg = `Could not send to ${name}. ${errText(e)}`;
      } finally {
        sendingClip = false;
        render();
      }
    }, { "data-fk": `c|send|${p.id}`, "aria-disabled": why || pausing || sendingClip ? "true" : null,
      ...(why ? { "data-tooltip": why, "aria-label": `Send to ${name}, ${why}` } : {}) });
    return h("div", { class: "clipboard-peer", "data-clip-peer": p.id },
      h("div", { class: "transfer-head" }, text("strong", {}, name), sendClip), info);
  }

  function drawClipboard() {
    const cb = state.clipboard;
    const summary = clipboardSummary(state);
    const operation = !cb || cb.paused ? "" : ({
      idle: "",
      sending: "Sending clipboard contents…",
      unconfirmed: "Receipt not confirmed. Check the destination clipboard before sending again.",
      receiving: "Preparing files. You can still use your local clipboard.",
      applied: "Ready to paste",
      too_large: "Clipboard contents are too large to send",
      failed: "Clipboard sharing failed. Check permissions and compatibility on both devices.",
    })[cb.status] ?? "Unknown sharing status";
    setText(clipScope, operation ? summary : "");
    clipScope.hidden = !operation;
    setText(clipStatus, operation || summary);
    const o = routeName(cb?.origin, cb?.recipient), r = routeName(cb?.recipient, cb?.origin);
    setText(clipRoute, `${o ? `From: ${o}` : ""}${o && r ? ". " : ""}${r ? `Recipient: ${r}` : ""}`);
    clipRoute.hidden = !operation || !(o || r);
    setText(clipLive, pausing ? "Waiting for clipboard status…" : clipMsg);
    clipAuto.hidden = !cb || cb.paused || !state.peers?.some(p => {
      const access = clipboardAccess(p);
      return access.connected && access.text && access.outgoing;
    });
    setText(pause, cb?.paused ? "Resume sharing" : "Pause sharing");
    if (pausing) pause.setAttribute("aria-busy", "true");
    else pause.removeAttribute("aria-busy");
    if (!cb || pausing) pause.setAttribute("aria-disabled", "true");
    else pause.removeAttribute("aria-disabled");
    const sig = JSON.stringify([cb?.paused, !!pausing, sendingClip, nameOf(state.me?.id),
      (state.peers ?? []).map(p => [p.id, nameOf(p.id), p.online, p.pending_pair, p.caps,
        p.my_perms, p.their_perms])]);
    if (sig === sigs.clip) return;
    sigs.clip = sig;
    clipBox.replaceChildren(...(state.peers ?? []).map(p => clipboardRow(p, sig)));
  }

  // ---------------------------------------------------------------- render
  // Kotak yang tanda tangannya berubah dibangun ulang; fokus dipulihkan ke elemen setara (kunci data-fk, dengan
  // posisi kursor), atau ke kartu transfernya bila tombolnya hilang.
  function render() {
    if (dead) return;
    const a = doc.activeElement;
    // N3-2: fokus di luar panel ini bukan urusan panel ini.
    const key = a && root.contains(a) ? a.getAttribute?.("data-fk") ?? null : null;
    const fromPending = key && actionList.contains(a);
    const caret = key && typeof a.selectionStart === "number" ? [a.selectionStart, a.selectionEnd] : null;
    if (!state) root.replaceChildren(heading, text("p", {}, "Loading transfers…"));
    else {
      if (root.children[1] !== grid) root.replaceChildren(heading, grid);
      drawZones();
      drawTransfers();
      drawClipboard();
    }
    if (!key) return;
    const keyed = [...root.querySelectorAll("[data-fk]")];
    let b = keyed.find((e) => e.getAttribute("data-fk") === key)
      ?? keyed.find((e) => e.getAttribute("data-fk") === key.split("|")[0])
      ?? (fromPending ? actionList.querySelector("[data-transfer]") ?? listHeading : null);
    // The same recipient may switch between a connection link and a selection button.
    if (key.startsWith("z:") && (!b || b.hasAttribute("disabled"))) {
      const prefix = key.split("|")[0] + "|";
      b = keyed.find(e => e.getAttribute("data-fk").startsWith(prefix) && !e.hasAttribute("disabled"))
        ?? (review.hidden ? pick : review);
    }
    // Bandingkan dengan fokus SEKARANG: node lama yang dipindah (urutan/anggota daftar berubah) kehilangan fokus.
    if (!b || doc.activeElement === b) return;
    b.focus?.({ preventScroll: true });
    // Resolved offers move below both sharing tools. Reveal the new focus once,
    // without scrolling for unrelated progress updates or edits to conflict names.
    if (fromPending && !root.hidden && (b.hasAttribute("data-transfer") || b === listHeading)) {
      b.scrollIntoView?.({ block: "nearest" });
    }
    if (caret && b.getAttribute("data-fk") === key) b.setSelectionRange?.(...caret);
  }

  // GTK WebKit can scroll a second time after focusin, undoing a synchronous
  // correction when a pending offer is taller than the viewport at high zoom.
  let focusTimer;
  function revealDecision({ target }) {
    clearTimeout(focusTimer);
    if (!target.matches?.("button,input,select")) return;
    focusTimer = setTimeout(() => {
      if (dead || root.hidden || doc.activeElement !== target || !actionList.contains(target)) return;
      const viewport = root.closest("main")?.getBoundingClientRect();
      const rect = target.getBoundingClientRect();
      if (viewport && (rect.top < viewport.top || rect.bottom > viewport.bottom
          || rect.left < viewport.left || rect.right > viewport.right)) {
        target.scrollIntoView({ block: "nearest", inline: "nearest" });
      }
    }, 0);
  }
  subscriptions.on(actionList, "focusin", revealDecision);
  subscriptions.add(ctx.on_file_drop?.((paths, position) => stage(paths, true, position), showDrag, previewDrop));
  subscriptions.add(ctx.ipc.listen(TRANSFER_EVENT, onTransferEvent));
  const first = ctx.state?.get?.();
  if (first) ingestSnapshot(first);
  render();

  return {
    toggleClipboard,
    clipboardPending: () => !!pausing,
    showPicker() {
      if (dead || root.hidden || !state) return;
      if (files.length) return review.focus?.();
      if (picking || sending) return;
      selected = null;
      dropMsg = "";
      render();
      pick.focus?.();
      return pickFiles();
    },
    update(snapshot) {
      if (dead) return;
      if (snapshot) ingestSnapshot(snapshot);
      render();
      if (dragging) previewDrop(dragPosition);
    },
    unmount() {
      if (dead) return;
      dead = true;
      subscriptions.clear();
      previewDrop();
      clearTimeout(stallTimer);
      clearTimeout(focusTimer);
      clearTimeout(pausing?.timer);
      for (const offer of answers.keys()) clearAnswer(offer);
      for (const held of resolving.values()) clearTimeout(held.timer);
      resolving.clear();
      root.replaceChildren();
    },
  };
}

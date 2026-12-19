import { listenerScope } from "../lib/dom.js";
import { routeName, sharingName } from "../lib/sharing.js";
import { transferStatus } from "../lib/transfer-status.js";
import {
  createTransferTracker, fmtBytes, isActive, isTerminal, needsAction, needsAnswer, transferSignature,
} from "../lib/transfers.js";
import { invalidPublishName } from "../lib/validation.js";
import { createClipboardSection } from "./transfer/clipboard.js";
import { createFileSender } from "./transfer/send.js";
import { errText, setText, shout, transferElements } from "./transfer/view.js";

const TRANSFER_EVENT = "tetituts://transfer";

const CONFIRM_HOLD_MS = 8000;
const RESOLVE_HOLD_MS = 5000;

export function mount(root, ctx) {
  const doc = root.ownerDocument;
  const subscriptions = listenerScope();
  let state = null;
  const tracker = createTransferTracker();
  const answers = new Map(); // offer -> pending answer or retry message, scoped to that offer
  const cancelling = new Map(); // offer -> cancellation awaiting the engine's state
  // offer -> tanda tangan konflik saat transfer_resolve dikirim. Balasan IPC hanya berarti
  // perintah diterima; hasilnya tiba lewat snapshot/event. Kunci dilepas saat konflik itu
  // berubah (fase atau daftar entri), saat perintah gagal, atau setelah RESOLVE_HOLD_MS tanpa
  // perubahan (mis. engine menolak semua nama dengan Notice).
  const resolving = new Map();
  const conflictSig = (t) => JSON.stringify([t.state?.type, t.state?.entries ?? null]);
  const choices = new Map(); // offer -> Map(entry -> action)
  const drafts = new Map(); // offer -> Map(entry -> teks input nama)
  const notes = new Map(); // offer -> pesan galat/info lokal
  const seenStatus = new Map(); // offer -> teks status terakhir (untuk pengumuman)
  const mono = () => (typeof ctx.now === "function" ? ctx.now() : globalThis.performance.now());
  const cards = new Map(); // offer -> { li, sig, prog, line }: kartu dipakai ulang selama tanda tangannya sama
  let stallTimer = null;
  let dead = false; // N3-1: IPC yang selesai setelah unmount tidak boleh memasang panel/timer lagi

  const { h, text, btn, title } = transferElements(doc);
  // Ganti anak hanya bila berbeda: elemen yang sama tidak dilepas (klik, dropdown, fokus aman).
  const sync = (box, kids) => {
    if (kids.length !== box.children.length || kids.some((k, i) => box.children[i] !== k)) box.replaceChildren(...kids);
  };

  // Kerangka tetap: judul dan wilayah aria-live dibuat sekali; render hanya mengganti isi kotak
  // dinamis, jadi pembaca layar melihat wilayah live yang sama antar snapshot.
  const heading = text("h2", {}, "Sharing");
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
  const sender = createFileSender(root, ctx, render);
  const clipboard = createClipboardSection(root, ctx, render);
  const grid = h("div", { class: "transfer-grid" }, secActions, sender.section, clipboard.section, secTransfers);

  // Only full snapshots carry recipient routes and clipboard confirmations.
  function ingestSnapshot(snapshot) {
    sender.ingest(snapshot);
    clipboard.ingest(snapshot);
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
    const live = new Set();
    for (const t of state?.transfers ?? []) {
      live.add(t.offer);
      const answer = answers.get(t.offer);
      if (answer && (!needsAnswer(t) || answer.sig !== transferSignature(t))) clearRequest(answers, t.offer);
      if (t.state?.type !== "conflict") { choices.delete(t.offer); drafts.delete(t.offer); }
      const held = resolving.get(t.offer);
      if (held && held.sig !== conflictSig(t)) clearRequest(resolving, t.offer);
      const cancel = cancelling.get(t.offer);
      if (cancel && (!isActive(t) || needsAnswer(t) || cancel.peer !== t.peer || cancel.direction !== t.direction)) {
        clearRequest(cancelling, t.offer);
      }
      if (cards.get(t.offer)?.li.getAttribute("data-state") !== t.state?.type) notes.delete(t.offer);
    }
    for (const m of [choices, drafts, notes, seenStatus, cards]) {
      for (const id of m.keys()) if (!live.has(id)) m.delete(id);
    }
    for (const requests of [answers, resolving, cancelling]) {
      for (const id of requests.keys()) if (!live.has(id)) clearRequest(requests, id);
    }
  }

  // ---------------------------------------------------------------- daftar transfer
  function clearRequest(requests, offer) {
    clearTimeout(requests.get(offer)?.timer);
    requests.delete(offer);
  }

  async function answerOffer(t, li, action) {
    const { offer } = t;
    if (dead || cards.get(offer)?.li !== li || answers.get(offer)?.action) return;
    const request = { action, sig: transferSignature(t) };
    const retry = (error) => {
      if (dead || answers.get(offer) !== request) return;
      clearRequest(answers, offer);
      answers.set(offer, { error, sig: request.sig });
      render();
      shout(announce, `${t.label}. ${error}`);
    };
    answers.set(offer, request);
    // The IPC acknowledgement is not a state change. Wait for this offer's event
    // or snapshot, and never infer acceptance from a successful command alone.
    request.timer = setTimeout(() => retry("No confirmation yet. Check the transfer before trying again."), CONFIRM_HOLD_MS);
    request.timer?.unref?.();
    render();
    try {
      await ctx.ipc.invoke("transfer_answer", { offer, accept: action === "accept", ...(t.review && { token: t.review.token }) });
    } catch (e) {
      retry(`Failed: ${errText(e)} Try again.`);
    }
  }

  async function cancelTransfer(t, li) {
    const { offer, peer, direction } = t;
    if (dead || cards.get(offer)?.li !== li || cancelling.has(offer)) return;
    const request = { peer, direction };
    const retry = (message) => {
      if (dead || cancelling.get(offer) !== request) return;
      clearRequest(cancelling, offer);
      notes.set(offer, message);
      render();
      shout(announce, `${t.label}. ${message}`);
    };
    cancelling.set(offer, request);
    notes.delete(offer);
    request.timer = setTimeout(() => retry("Cancellation not confirmed. Check the transfer before trying again."), CONFIRM_HOLD_MS);
    request.timer?.unref?.();
    render();
    shout(announce, `Waiting for confirmation to cancel ${t.label}.`);
    try {
      await ctx.ipc.invoke("transfer_cancel", { offer });
    } catch (e) {
      retry(`Failed: ${errText(e)}`);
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
    if (dead || cancelling.has(offer) || (isCurrent && !isCurrent())) return ok;
    if (ok) { if (okMsg) notes.set(offer, okMsg); else notes.delete(offer); }
    else notes.set(offer, `Failed: ${errText(err)}`);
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
    const locked = resolving.has(t.offer) || cancelling.has(t.offer);
    const editable = () => !dead && !locked && cards.get(t.offer)?.li === li;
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
        if (!editable()) return;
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
      const pick = (action) => { if (!editable()) return; ch.set(entry, action); notes.delete(t.offer); render(); };
      const doRename = () => {
        if (!editable()) return;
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
      const all = (action) => { if (!editable()) return; for (const e of entries) ch.set(e, action); notes.delete(t.offer); render(); };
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
      if (!editable()) return;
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
        clearRequest(resolving, t.offer);
        if (!dead) render();
      };
      resolving.set(t.offer, held);
      render(); // N3-3: tombol memberi tanda sibuk selama menunggu backend
      const actions = entries.map((entry) => ({ entry, action: ch.get(entry) }));
      call(t.offer, "transfer_resolve", { offer: t.offer, actions }, "Choices submitted.", () => resolving.get(t.offer) === held).then((ok) => {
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
    const via = sharingName(state, t.peer, t.origin);
    // PeerName = { device, name } (KLARIFIKASI KEPUTUSAN-KONTRAK); asal dibandingkan lewat device.
    const direct = t.origin?.device === t.peer;
    const from = t.origin?.name && !direct ? `, from ${routeName(state, t.origin)}` : "";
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
      else li.appendChild(btn("Cancel transfer", () => cancelTransfer(t, li), { "data-fk": `t:${t.offer}|cancel` }));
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
    return JSON.stringify([rest, state.settings?.experimental?.drag_native, sharingName(state, t.peer, t.origin), routeName(state, t.origin), notes.get(t.offer) ?? null,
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
      sender.draw();
      drawTransfers();
      clipboard.draw();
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
        ?? sender.focusFallback();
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
  subscriptions.add(ctx.ipc.listen(TRANSFER_EVENT, onTransferEvent));
  const first = ctx.state?.get?.();
  if (first) ingestSnapshot(first);
  render();

  return {
    toggleClipboard: clipboard.toggleClipboard,
    clipboardPending: clipboard.pending,
    showPicker: sender.showPicker,
    update(snapshot) {
      if (dead) return;
      if (snapshot) ingestSnapshot(snapshot);
      render();
      sender.refreshHover();
    },
    unmount() {
      if (dead) return;
      dead = true;
      subscriptions.clear();
      sender.unmount();
      clipboard.unmount();
      clearTimeout(stallTimer);
      clearTimeout(focusTimer);
      for (const requests of [answers, resolving, cancelling]) {
        for (const offer of requests.keys()) clearRequest(requests, offer);
      }
      root.replaceChildren();
    },
  };
}

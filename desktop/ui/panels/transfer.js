import { listenerScope } from "../lib/dom.js";
import { helpButton } from "../lib/help.js";
import { ongoingTransfers, transferDirection } from "../lib/sharing.js";
import { transferStatus } from "../lib/transfer-status.js";
import {
  createTransferTracker, fmtBytes, isActive, isTerminal, needsAction, needsAnswer, transferSignature,
} from "../lib/transfers.js";
import { conflictChoices } from "./transfer/conflicts.js";
import { reviewList } from "./transfer/review.js";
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
  const revealing = new Map();
  const triedNames = new Map(); // offer -> names already submitted for its conflicts
  const reviewKey = t => JSON.stringify([t.direction, t.peer, t.counterparty, t.origin?.device, t.label, t.total, t.state?.type, t.review?.token]);
  const conflictSig = t => JSON.stringify([reviewKey(t), t.state?.entries ?? null]);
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
  const activeUl = h("ul", { class: "ui-rows" }), historyUl = h("ul", { class: "ui-rows" });
  const activeEmpty = text("p", { class: "ui-empty" }, "No transfer has started yet.");
  const activeHeading = title("tr-active-title", "files", "In progress", { tabindex: "-1" });
  const historyHeading = title("tr-history-title", "history", "History", { tabindex: "-1" });
  const clearDone = btn("Clear history", () => {
    hide(tracker.visible(state?.transfers).filter(isTerminal).map(t => t.offer));
  }, { "data-fk": "t|clear" });
  const announce = text("p", { "aria-live": "polite", "data-announce": "" }, "");
  const actionList = h("ul", { class: "ui-rows" });
  const secActions = h("section", { class: "panel-group", "aria-labelledby": "tr-action-title", "data-transfers": "pending" },
    title("tr-action-title", "files", "Needs your attention"), actionList);
  const secActive = h("section", { class: "panel-group", "aria-labelledby": "tr-active-title", "data-transfers": "active" },
    activeHeading, activeEmpty, activeUl);
  const secHistory = h("section", { class: "panel-group", "aria-labelledby": "tr-history-title", "data-transfers": "history" },
    h("div", { class: "transfer-head" }, historyHeading, clearDone), historyUl);
  const sender = createFileSender(root, ctx, render, activeHeading);
  const clipboard = createClipboardSection(root, ctx, render);
  // Decisions can fill the window. This line keeps work under way in view above them.
  let ongoing = null;
  const runningText = text("span", {}, ""), runningNote = text("span", { "data-running-note": "" }, "");
  const running = btn("", () => {
    const row = ongoing && [...activeUl.children].find(li => li.getAttribute("data-transfer") === ongoing.offer);
    (row ?? activeHeading).focus?.();
    (row ?? activeHeading).scrollIntoView?.({ block: "nearest" });
  }, { class: "transfer-running", "data-action": "running-summary" });
  running.append(runningText, runningNote);
  running.hidden = true;
  function drawRunning(list) {
    ongoing = actionList.children.length ? ongoingTransfers(state, list) : null;
    if (ongoing) {
      setText(runningText, ongoing.text);
      setText(runningNote, ongoing.note);
      running.setAttribute("aria-label", [ongoing.text, ongoing.note, "Show below"].filter(Boolean).join(" · "));
    } else if (doc.activeElement === running) listHeading().focus?.();
    running.hidden = !ongoing;
  }
  // Decisions first, then work under way. Empty lists take no space.
  const grid = h("div", { class: "transfer-grid" }, running, secActions, secActive, sender.section, clipboard.section, secHistory, announce);
  const listHeading = () => !secActive.hidden ? activeHeading : !secHistory.hidden ? historyHeading : sender.heading;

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
      const reveal = revealing.get(t.offer);
      if (reveal && (!t.can_reveal || reveal.sig !== transferSignature(t))) clearRequest(revealing, t.offer);
      const answer = answers.get(t.offer);
      if (answer && (!needsAnswer(t) || answer.sig !== transferSignature(t))) clearRequest(answers, t.offer);
      const held = resolving.get(t.offer);
      if (held && held.sig !== conflictSig(t)) clearRequest(resolving, t.offer);
      const cancel = cancelling.get(t.offer);
      if (cancel && (!isActive(t) || needsAnswer(t) || cancel.peer !== t.peer || cancel.direction !== t.direction)) {
        clearRequest(cancelling, t.offer);
      }
      if (cards.get(t.offer)?.li.getAttribute("data-state") !== t.state?.type) notes.delete(t.offer);
    }
    for (const m of [notes, seenStatus, cards, triedNames]) {
      for (const id of m.keys()) if (!live.has(id)) m.delete(id);
    }
    for (const requests of [answers, resolving, cancelling, revealing]) {
      for (const id of requests.keys()) if (!live.has(id)) clearRequest(requests, id);
    }
    ctx.transfersChanged?.(state?.transfers);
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

  function renderConflict(t, li, view, current) {
    if (!triedNames.has(t.offer)) triedNames.set(t.offer, new Set());
    conflictChoices(doc, li, {
      offer: t.offer, entries: t.state.entries ?? [], view, current, tried: triedNames.get(t.offer),
      locked: resolving.has(t.offer) || cancelling.has(t.offer),
      clearNote() {
        if (!notes.delete(t.offer)) return;
        const note = li.querySelector("[data-note]");
        if (note) note.hidden = true;
        cards.get(t.offer).sig = cardSig(t, transferDirection(state, t));
      },
      refresh() {
        notes.delete(t.offer);
        cards.get(t.offer).sig = null;
        render();
      },
      error(message) {
        notes.set(t.offer, message);
        cards.get(t.offer).sig = null;
        render();
        shout(announce, message);
      },
      submit(actions) {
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
        call(t.offer, "transfer_resolve", { offer: t.offer, actions }, "Choices submitted.", () => resolving.get(t.offer) === held).then((ok) => {
          if (!ok) return unlock();
          // Engine menerima perintah; batas waktu cadangan dihitung sejak itu.
          if (dead || resolving.get(t.offer) !== held) return;
          held.timer = setTimeout(unlock, RESOLVE_HOLD_MS);
          held.timer?.unref?.();
        });
      },
    });
  }

  // GTK takes the mouse grab from WebKit when a native drag starts. The
  // next press can arrive as mousedown without pointerdown after either a
  // successful drop or Escape. Keep a single gesture across both event paths.
  let gesture;
  subscriptions.add(() => gesture?.stop());
  function dragHandle(t, entry) {
    const handle = text("span", { "data-drag-copy": "", role: "img",
      "aria-label": `Drag to copy ${entry}`, "data-tooltip": "Drag to a folder to make a copy" }, "Drag to copy");
    function press(event) {
      if (dead || event.button !== 0 || event.isPrimary === false) return;
      const mouse = event.type === "mousedown";
      if (mouse) {
        event.preventDefault?.();
        if (gesture?.handle === handle && !gesture.mouse) return;
      }
      gesture?.stop();
      const held = listenerScope();
      const id = event.pointerId;
      function stop() {
        held.clear();
        if (gesture?.stop === stop) gesture = null;
        if (!mouse && handle.hasPointerCapture?.(id)) handle.releasePointerCapture(id);
      }
      function move(e) {
        if (!mouse && e.pointerId !== id) return;
        if (!(e.buttons & 1)) return stop();
        if (Math.hypot(e.clientX - event.clientX, e.clientY - event.clientY) < 5) return;
        stop();
        if (dead || root.hidden || !root.contains(handle) || !state?.settings?.experimental?.drag_native) return;
        call(t.offer, "transfer_drag", { offer: t.offer, peer: t.peer, entry });
      }
      gesture = { handle, mouse, stop };
      held.on(doc, "keydown", e => { if (e.key === "Escape") stop(); });
      held.on(doc, "visibilitychange", () => { if (doc.visibilityState === "hidden") stop(); });
      held.on(doc, "mousedown", e => { if (!handle.contains(e.target)) stop(); });
      if (doc.defaultView?.addEventListener) held.on(doc.defaultView, "blur", stop);
      if (mouse) {
        held.on(doc, "mouseup", stop);
        held.on(doc, "mousemove", move);
      } else {
        for (const type of ["pointerup", "pointercancel", "lostpointercapture"]) held.on(handle, type, stop);
        held.on(handle, "pointermove", move);
        // A quick release can retire the pointer before WebKit processes
        // this event. Never keep a gesture waiting for a lost pointer.
        try { handle.setPointerCapture?.(id); } catch { stop(); }
      }
    }
    handle.addEventListener("pointerdown", press);
    handle.addEventListener("mousedown", press);
    return handle;
  }

  async function revealFiles(t, li, entry) {
    const { offer } = t;
    if (dead || cards.get(offer)?.li !== li || revealing.has(offer) || cancelling.has(offer)) return;
    const request = { sig: transferSignature(t), entry };
    const finish = message => {
      if (dead || revealing.get(offer) !== request) return;
      clearRequest(revealing, offer);
      if (message && !cancelling.has(offer)) {
        notes.set(offer, message);
        shout(announce, message);
      }
      render();
    };
    revealing.set(offer, request);
    request.timer = setTimeout(() => finish("The file manager hasn’t responded. Check its window or try again."), CONFIRM_HOLD_MS);
    request.timer?.unref?.();
    if (notes.get(offer) === announce.textContent.trimEnd()) setText(announce, "");
    notes.delete(offer);
    render();
    try {
      await ctx.ipc.invoke("transfer_reveal", entry == null ? { offer } : { offer, entry });
      finish();
    } catch (err) {
      finish(errText(err));
    }
  }

  function renderResults(t, li, entries, view, current) {
    const ul = h("ul", { "data-results": "" });
    const canShow = t.direction === "receive" && t.can_reveal;
    const perItem = canShow && entries.filter(e => e.outcome?.type === "published").length > 1;
    const pending = revealing.get(t.offer);
    const row = e => {
      const o = e.outcome?.type;
      let s;
      if (o === "published") s = `Saved${e.outcome.renamed ? ` as ${e.outcome.renamed}` : ""}`;
      else if (o === "skipped") s = "Skipped";
      else if (o === "unfinished") s = "Not saved";
      else s = "Failed";
      const attrs = { "data-entry": e.entry, "data-outcome": o ?? "" };
      const summary = `${e.entry}: ${s}`;
      const actions = perItem && o === "published" ? h("span", { class: "result-actions" }) : null;
      const item = actions
        ? h("li", { ...attrs, class: "saved-result" }, text("span", { class: "result-name" }, summary), actions)
        : text("li", attrs, summary);
      if (o === "published") {
        const name = e.outcome.renamed ?? e.entry;
        if (state.settings?.experimental?.drag_native && t.can_drag && t.direction === "receive"
            && t.state.type === "done" && !t.relay) (actions ?? item).appendChild(dragHandle(t, name));
        if (actions) {
          const busy = pending?.entry === name;
          const label = busy ? "Locating…" : "Show in folder";
          actions.appendChild(btn(label, () => {
            if (current() && ul.contains(item)) revealFiles(t, li, name);
          }, {
            class: "sharing-link", "data-show-entry": "", "data-fk": `t:${t.offer}|item|${name}`,
            "aria-label": `${label} · ${name}`,
            "aria-disabled": pending || cancelling.has(t.offer) ? "true" : null, "aria-busy": busy ? "true" : null,
          }));
        }
      }
      return item;
    };
    reviewList(doc, {
      container: li, list: ul, items: entries, view, key: `t:${t.offer}|results`, label: "transfer results",
      names: e => [e.entry, e.outcome?.renamed], unsaved: e => e.outcome?.type !== "published", row, current,
    });
    // Hanya bila engine mengetahui folder terbit aktual tawaran ini (bukan papan klip/relay).
    if (canShow && entries.some((e) => e.outcome?.type === "published")) {
      const busy = pending && pending.entry == null;
      const label = busy ? "Locating files…" : "Show files";
      li.appendChild(btn(label, () => revealFiles(t, li), {
        "aria-disabled": pending || cancelling.has(t.offer) ? "true" : null, "aria-busy": busy ? "true" : null,
        "data-fk": `t:${t.offer}|reveal`, "aria-label": `${label} · ${t.label}`,
      }));
    }
  }

  function renderTransfer(t, changes, dir) {
    const li = h("li", { "data-transfer": t.offer, "data-state": t.state?.type ?? "", "data-fk": `t:${t.offer}`, tabindex: "-1" });
    const current = () => !dead && cards.get(t.offer)?.li === li;
    const key = reviewKey(t);
    const previous = cards.get(t.offer)?.review;
    const review = previous?.key === key ? previous : { key, offer: {}, conflicts: {}, results: {} };
    const summary = needsAnswer(t) ? li.appendChild(h("div", { class: "offer-summary" })) : li;
    summary.appendChild(text("strong", {}, `${dir}: ${t.label}`));
    const st = t.state ?? {};
    const answer = answers.get(t.offer);
    const { status, entries } = transferStatus(t, answer?.action);
    const saved = st.type === "done" && st.entries?.length && st.entries.every(e => e.outcome?.type === "published");
    summary.appendChild(text("p", { "data-status": "", "data-complete": saved ? "" : null }, status));
    const prev = seenStatus.get(t.offer);
    if (needsAction(t)) li.setAttribute("data-awaiting", "");
    if (prev !== status && (prev !== undefined || needsAction(t))) {
      const sentence = /[.?!…]$/.test(status) ? status : status + ".";
      changes.push(`${dir}: ${t.label}. ${sentence}`);
    }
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
      details.open = !!review.offer.open;
      details.addEventListener("toggle", () => { if (current()) review.offer.open = details.open; });
      reviewList(doc, {
        container: details, list: h("ol", { dir: "ltr" }), items: entries, view: review.offer,
        key: `t:${t.offer}|offer`, label: "offered items", current, names: ([path]) => [path],
        row: ([path, size]) => h("li", {}, text("bdi", { dir: "ltr" }, path), text("span", {}, ` · ${fmtBytes(size)}`)),
        note: "Accept or decline applies to the entire transfer, including items outside this search.",
      });
    }
    if (needsAction(t)) deadline = summary.appendChild(text("p", { "data-deadline": "" }, ""));
    if (["preparing", "running", "accepted", "suspended", "verified"].includes(st.type) || (st.type === "offered" && t.direction === "send")) {
      let title = `Progress for ${t.label}`;
      if (st.type === "preparing") title = `Checking files for ${t.label}`;
      if (st.type === "accepted" && t.destination_progress) title = `Preparing the destination folder for ${t.label}`;
      if (st.type === "verified") title = t.direction === "receive"
        ? `Saving ${t.label}` : `Waiting for the recipient to save ${t.label}`;
      prog = li.appendChild(h("progress", { "aria-label": title }));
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
    if (st.type === "conflict") renderConflict(t, li, review.conflicts, current);
    if (entries?.length || st.type === "done") renderResults(t, li, entries, review.results, current);

    if (isActive(t) && !needsAnswer(t)) {
      if (cancelling.has(t.offer)) li.appendChild(text("p", { "data-cancel-sent": "" }, "Waiting for cancellation confirmation."));
      else li.appendChild(btn("Cancel transfer", () => cancelTransfer(t, li), { "data-fk": `t:${t.offer}|cancel` }));
    }
    if (isTerminal(t)) {
      li.appendChild(btn("Hide", () => hide([t.offer]), { "data-fk": `t:${t.offer}|hide`, "aria-label": `Hide ${t.label} from the list` }));
    }
    const n = answer?.error ?? notes.get(t.offer);
    if (n) li.appendChild(text("p", { "data-note": "" }, n));
    if (st.type === "failed" || st.type === "conflict") {
      const help = helpButton(doc, ctx, st.type === "failed" ? "transfers" : "conflicts", t.label);
      help.setAttribute("data-fk", `t:${t.offer}|help`);
      li.appendChild(help);
    }
    return { li, prog, line, estimate, deadline, review };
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
    const remaining = secs < 60 ? `${secs} second${secs === 1 ? "" : "s"}`
      : `${Math.floor(secs / 60)} min${secs % 60 ? ` ${secs % 60} sec` : ""}`;
    if (secs <= 30) c.deadline.setAttribute("data-soon", ""); else c.deadline.removeAttribute("data-soon");
    setText(c.deadline, secs > 0 ? `${action} in about ${remaining}.` : "Time to respond is almost up.");
    return secs > 0 ? left - (secs - 1) * 1000 : Infinity;
  }

  function hide(offers) {
    const a = doc.activeElement;
    // Tombol yang ditekan (Sembunyikan di kartu, atau Bersihkan riwayat) bisa hilang: fokus pindah
    // ke kartu tersisa pertama, atau ke judul daftar.
    const hadFocus = a && (historyUl.contains(a) || a === clearDone);
    for (const offer of offers) clearRequest(revealing, offer);
    tracker.dismiss(state?.transfers, offers);
    render();
    const lost = !doc.activeElement || (!historyUl.contains(doc.activeElement) && doc.activeElement !== clearDone) || secHistory.hidden;
    if (hadFocus && lost) (historyUl.querySelector("[data-transfer]") ?? listHeading()).focus?.();
    const message = offers.length > 1 ? `${offers.length} transfers hidden.` : "Transfer hidden.";
    if (ctx.toast) ctx.toast(message);
    else shout(announce, message);
  }

  // Semua yang memengaruhi isi kartu selain `done` (progres diperbarui di tempat).
  function cardSig(t, dir) {
    const { done, preparation, destination_progress, saving, answer_in_ms, ...rest } = t; // eslint-disable-line no-unused-vars
    const answer = answers.get(t.offer);
    return JSON.stringify([rest, Boolean(t.state.type === "accepted" && destination_progress),
      state.settings?.experimental?.drag_native, dir, notes.get(t.offer) ?? null,
      answer?.action, answer?.error, cancelling.has(t.offer), resolving.has(t.offer), revealing.has(t.offer)]);
  }

  // Update progress in place and wake when the displayed estimate expires.
  function fillProgress(c, t, now) {
    if (!c.prog) return Infinity;
    // Destination setup counts manifest entries on either peer. The local
    // save pass counts top-level decisions, including skips and conflicts.
    const setup = t.state.type === "accepted" && t.destination_progress;
    if (setup || t.state.type === "verified") {
      const counter = setup || (t.direction === "receive" && t.saving);
      const processed = setup ? setup.prepared : counter?.processed;
      const total = counter?.total;
      let line = "";
      if (Number.isSafeInteger(processed) && Number.isSafeInteger(total)
          && total > 0 && processed >= 0 && processed <= total) {
        line = `${setup ? "Prepared" : "Processed"} ${processed} of ${total} item${total === 1 ? "" : "s"}`;
        c.prog.setAttribute("max", String(total));
        c.prog.setAttribute("value", String(processed));
        c.prog.setAttribute("aria-valuetext", line);
      } else {
        c.prog.removeAttribute("value");
        c.prog.removeAttribute("max");
        c.prog.removeAttribute("aria-valuetext");
      }
      setText(c.line, line);
      setText(c.estimate, "");
      return Infinity;
    }
    const preparing = t.state.type === "preparing";
    const done = preparing ? t.preparation?.checked : t.done;
    const total = preparing ? t.preparation?.total : t.total;
    const measured = Number.isFinite(done) && done >= 0;
    const known = Number.isFinite(total) && total > 0;
    let line = measured ? fmtBytes(done) : "";
    if (known && measured) {
      c.prog.setAttribute("max", String(total));
      c.prog.setAttribute("value", String(Math.min(done, total)));
      const pct = Math.min(100, Math.floor((done / total) * 100));
      line += ` of ${fmtBytes(total)} (${pct}%)`;
    } else {
      c.prog.removeAttribute("value");
      c.prog.removeAttribute("max");
    }
    if (preparing) {
      const count = t.preparation?.entries;
      const items = count ? `${count} item${count === 1 ? "" : "s"}` : "";
      const status = known && measured ? `Checking ${line}`
        : total === 0 ? "Preparing empty files and folders…" : "Reading file list…";
      setText(c.line, items ? `${items} · ${status}` : status);
      setText(c.estimate, "");
      return Infinity;
    }
    const estimate = tracker.estimate(t, now);
    setText(c.line, line);
    setText(c.estimate, estimate.text);
    return estimate.wake;
  }

  function drawTransfers() {
    const list = tracker.visible(state?.transfers);
    const changes = [];
    const now = mono();
    let wake = Infinity;
    const scroll = [];
    const lis = list.map((t) => {
      const dir = transferDirection(state, t);
      const sig = cardSig(t, dir);
      let c = cards.get(t.offer);
      if (!c || c.sig !== sig) {
        const previous = c;
        c = { ...renderTransfer(t, changes, dir), sig };
        cards.set(t.offer, c);
        if (previous?.review === c.review) {
          for (const el of previous.li.querySelectorAll("[data-paged]")) {
            if (!el.scrollTop) continue;
            const next = [...c.li.querySelectorAll("[data-paged]")].find(node => node.getAttribute("data-fk") === el.getAttribute("data-fk"));
            if (next) scroll.push([next, el.scrollTop]);
          }
        }
      }
      wake = Math.min(wake, fillProgress(c, t, now), fillDeadline(c, t));
      return c.li;
    });
    // Keep time-sensitive decisions and running work ahead of both sharing
    // tools. Only move the affected rows, never an unrelated focused field.
    const only = match => lis.filter((_, i) => match(list[i]));
    const active = only(t => !needsAction(t) && !isTerminal(t)), history = only(isTerminal);
    sync(actionList, only(needsAction));
    sync(activeUl, active);
    sync(historyUl, history);
    secActions.hidden = !actionList.children.length;
    activeEmpty.hidden = !!active.length;
    // An unconfirmed offer keeps this place visible: Check transfers leads here.
    secActive.hidden = !active.length && !sender.unconfirmed();
    if (secActive.hidden && doc.activeElement === activeHeading) sender.heading.focus?.();
    secHistory.hidden = !history.length;
    drawRunning(list);
    for (const [list, top] of scroll) list.scrollTop = top;
    if (changes.length) setText(announce, changes.join(" "));
    // Transfer macet tidak memicu snapshot; timer ini yang menghapus laju basi.
    clearTimeout(stallTimer);
    stallTimer = wake === Infinity ? null : setTimeout(render, wake + 1);
    stallTimer?.unref?.();
  }

  // One primary action: the first decision someone waits for, otherwise sending.
  function markPrimary() {
    const waiting = actionList.querySelector("[data-awaiting]");
    const next = !waiting ? grid.querySelector('[data-action="send-files"]')
      : waiting.querySelector(`[data-fk="t:${waiting.getAttribute("data-transfer")}|accept"]`) ?? waiting.querySelector("[data-apply-choices]");
    for (const button of grid.querySelectorAll("button")) {
      if (button === next) button.classList.add("ui-primary");
      else if (button.classList.contains("ui-primary")) button.classList.remove("ui-primary");
    }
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
    if (!state) root.replaceChildren(text("p", {}, "Loading transfers…"));
    else {
      if (root.children[0] !== grid) root.replaceChildren(grid);
      sender.draw();
      drawTransfers();
      clipboard.draw();
      markPrimary();
    }
    if (!key) return;
    const keyed = [...root.querySelectorAll("[data-fk]")];
    let b = keyed.find((e) => e.getAttribute("data-fk") === key)
      ?? keyed.find((e) => e.getAttribute("data-fk") === key.split("|")[0])
      ?? (fromPending ? actionList.querySelector("[data-transfer]") ?? listHeading() : null);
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
    if (fromPending && !root.hidden && (b.hasAttribute("data-transfer") || b === listHeading())) {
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
    clipboardRecovery: clipboard.recovery,
    checkClipboard: clipboard.checkClipboard,
    showPicker: sender.showPicker,
    restartBlock: sender.restartBlock,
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
      for (const requests of [answers, resolving, cancelling, revealing]) {
        for (const offer of requests.keys()) clearRequest(requests, offer);
      }
      root.replaceChildren();
    },
  };
}

import { createSelectionList, selectionError } from "./selection.js";
import { fileRecipients } from "../../lib/sharing.js";
import { helpButton } from "../../lib/help.js";
import { errText, setAriaFlag, setText, shout, transferElements } from "./view.js";

// The picker and native drop share one draft. A route change invalidates the
// reviewed destination without discarding the files to be sent.
export function createFileSender(root, ctx, render, activeHeading) {
  const doc = root.ownerDocument;
  const { h, text, btn, title } = transferElements(doc);
  let dead = false;
  let state = null;
  const sigs = { zones: null };
  let recipients = [];
  let selected = null; // Recipient and route as reviewed, for either selection gesture.
  let files = [];
  let folderSelected = false;
  let nativeDrop = false;
  let revision = 0;
  let expires = 0;
  let expiryTimer;
  const now = () => ctx.now?.() ?? Date.now();
  const expired = () => files.length > 0 && now() >= expires;
  let sending = null;
  let picking = false;
  let dragging = false;
  let dragTarget = null;
  let dragPosition;
  // `failure` is the message that reported one. The next message hides its help.
  let dropMsg = "", failure = "";
  const failed = message => failure = message;

  const zoneBox = h("div", { role: "group", "aria-labelledby": "tr-recipient" });
  const dropHint = text("span", { id: "tr-drop-hint" }, "");
  const dropLive = text("p", { id: "tr-offer-status", "aria-live": "polite", "data-drop-msg": "" }, "");
  const fileNames = createSelectionList(doc, removeFile);
  const send = btn("Send files", sendFiles, { "data-action": "send-files", "data-fk": "send|confirm" });
  const check = btn("Check transfers", checkTransfers, {
    "data-fk": "send|check", "aria-describedby": "tr-offer-status",
  });
  const clear = btn("Clear selection", clearSelection, { "data-fk": "send|clear" });
  const reviewTitle = text("h3", { id: "tr-tinjau-judul" }, "");
  const folderNote = text("p", { id: "tr-folder-note" }, "This includes files in subfolders. Check for private or hidden files before sending.");
  const review = h("div", { "data-send-review": "", "data-fk": "send|review", tabindex: "-1", "aria-labelledby": "tr-tinjau-judul", role: "group" },
    reviewTitle, fileNames.element, folderNote, send, check, clear);
  const pick = btn("Choose files…", () => pickFiles(), { "data-action": "pick-files", "data-fk": "send|pick", "aria-describedby": "tr-drop-hint" });
  const pickFolder = btn("Choose folder…", () => pickFiles(true), { "data-action": "pick-folder", "data-fk": "send|folder", "aria-describedby": "tr-drop-hint" });
  const dropTitle = text("strong", {}, "Drop files here");
  const dropHelp = helpButton(doc, ctx, "transfers", "sending files");
  dropHelp.setAttribute("data-fk", "send|help");
  dropHelp.hidden = true;
  const dropArea = h("div", { class: "file-drop" }, h("div", {}, dropTitle, dropHint), pick, pickFolder);
  const heading = title("tr-zona-judul", "files", "Send files", { tabindex: "-1" });
  const section = h("section", { class: "panel-group", "aria-labelledby": "tr-zona-judul", "data-zones": "" },
    heading, dropArea,
    text("h3", { id: "tr-recipient" }, "Recipient"), zoneBox, review, dropLive, dropHelp);

  function ingest(snapshot) {
    state = snapshot;
    recipients = fileRecipients(snapshot);
    if (selected !== null && !recipients.some((z) => !z.why && matchesRoute(z))) {
      const same = recipients.find(z => z.id === selected.id);
      selected = null;
      if (sending) return;
      dropMsg = same
        ? `The reviewed destination is no longer available. Check the folder and select ${same.name} again.`
        : "The target computer is no longer available. Choose another computer.";
    }
  }

  function say(msg) {
    dropMsg = msg;
    ctx.notify?.(msg, msg === failure ? { help: "transfers" } : {});
    shout(dropLive, msg);
    render();
  }

  function recipientHint() {
    if (recipients.some(x => !x.why)) return "Select a target computer to continue.";
    if (recipients.some(x => x.connecting)) return "Connecting… Select a recipient when the connection is ready.";
    return "Connect a computer or check file access to continue.";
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
      selected.session === zone.session && selected.label === zone.label;
  }

  // WebView2 reports physical client pixels. GTK and AppKit report window
  // units, which diverge from CSS pixels after zoom, even on a 1x display.
  // The full-width WebView lets us account for zoom without also applying
  // the monitor scale a second time on WebKit. AppKit leaves outerWidth at
  // zero, so the app sends the width of the window with the drag.
  function dropScale(position) {
    const win = doc.defaultView;
    if (state.backends?.session === "windows") return win?.devicePixelRatio || 1;
    const width = win?.visualViewport?.width || win?.innerWidth;
    const outer = win?.outerWidth || position.windowWidth;
    return width > 0 && outer > 0 ? outer / width : 1;
  }

  function dropAt(position) {
    if (!state || sending || dead
        || !Number.isFinite(position?.x) || !Number.isFinite(position?.y)) return null;
    const scale = dropScale(position);
    const node = doc.elementFromPoint?.(position.x / scale, position.y / scale)?.closest?.("[data-file-recipient]");
    if (!node || node.closest("[hidden]")) return null;
    // Sharing already accepts files. A drop on a specific recipient selects
    // it for review. Targets outside Sharing require the Home integration.
    if (!zoneBox.contains(node) && !state.settings?.experimental?.drag_native) return null;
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

  function removeFile(batch, index, name) {
    if (dead || sending || files !== batch) return false;
    files = batch.filter((_, i) => i !== index);
    if (!files.length) {
      selected = null;
      clearTimeout(expiryTimer);
    }
    dropMsg = files.length ? `Removed ${name} from the selection. ${files.length} remaining.` : "Selection cleared.";
    render();
    if (!files.length) pick.focus?.();
    return true;
  }

  function stage(paths, navigate, position, folder = false) {
    if (dead || !Array.isArray(paths) || !paths.length) return;
    if (sending) return say(sending.delayed ? pendingMessage(sending)
      : "A transfer offer is being sent. Wait for it to finish before adding more files.");
    const issue = selectionError(paths);
    if (issue) {
      selected = null;
      return say(issue + (files.length ? " Your previous selection is still here." : ""));
    }
    const hit = dropAt(position);
    if (files.length || (navigate && (root.hidden || position)) || hit) selected = hit?.zone ?? null;
    files = [...new Set(paths)];
    folderSelected = folder;
    nativeDrop = navigate;
    revision++;
    const z = recipients.find(matchesRoute);
    dropMsg = paths.length !== files.length ? "Duplicate paths were included only once." : "";
    // Mirror the native grant for feedback. The runtime independently
    // checks its monotonic deadline even when a suspended WebView wakes up.
    clearTimeout(expiryTimer);
    const lifetime = 10 * 60 * 1000;
    expires = now() + lifetime;
    expiryTimer = setTimeout(() => { if (!dead && !sending) render(); }, lifetime);
    expiryTimer.unref?.();
    if (navigate && root.hidden) ctx.show?.("transfer");
    if (!z || z.why) shout(dropLive, recipientHint());
    render();
    if (root.hidden) ctx.notify?.("Files are ready for review.", { panel: "transfer", label: "Review files", review: true });
    else if (!z || z.why) {
      const available = [...zoneBox.querySelectorAll("button")].filter((b) => !b.hasAttribute("disabled"));
      const firstRecipient = available.find((b) => b.getAttribute("data-fk")?.endsWith("|pick"));
      (firstRecipient ?? available[0] ?? review).focus?.();
    } else review.focus?.();
  }

  async function pickFiles(folder = false) {
    if (dead || picking || sending) return;
    picking = true;
    const button = folder ? pickFolder : pick;
    button.setAttribute("aria-busy", "true");
    render();
    const previous = files;
    try {
      const paths = await ctx.ipc.invoke("pick_send_files", folder ? { folder: true } : undefined);
      if (files === previous) stage(paths, false, undefined, folder);
    } catch (e) {
      if (!dead && files === previous) say(failed(`Could not choose ${folder ? "a folder" : "files"}. ${errText(e)}`));
    } finally {
      picking = false;
      button.removeAttribute("aria-busy");
      render();
    }
  }

  // Before the command replies, a transfer to the same device may be
  // unrelated. A status check must never retry or cancel a file offer.
  function pendingMessage(request) {
    return `No confirmation yet for the transfer to ${request.recipient.name}. ` +
      "Look for it under In progress before sending again. Clearing the selection won’t cancel a transfer.";
  }

  async function checkTransfers(event) {
    const request = sending;
    if (dead || !request?.delayed || request.checking || event.detail > 1) return;
    request.checking = true;
    dropMsg = pendingMessage(request);
    render();
    if (!root.hidden) {
      activeHeading.focus?.();
      activeHeading.scrollIntoView?.({ block: "nearest" });
    }
    try {
      await ctx.state.refresh();
    } catch {
      if (dead || sending !== request) return;
      dropMsg = failed("Could not refresh the transfers. " + pendingMessage(request));
    }
    if (dead || sending !== request) return;
    request.checking = false;
    render();
  }

  function clearSelection(event) {
    // Clearing a draft is always safe. Once an offer was requested, wait
    // until its reply is overdue and say that it may still start.
    if (dead || (sending && !sending.delayed) || (sending && event?.detail > 1)) return;
    clearTimeout(sending?.timer);
    clearTimeout(expiryTimer);
    dropMsg = sending ? "Selection cleared. A transfer may still start. Look for it under In progress before sending again." : "";
    sending = null;
    files = [];
    selected = null;
    render();
    if (!root.hidden) pick.focus?.();
  }

  async function sendFiles() {
    const z = recipients.find(matchesRoute);
    if (dead || picking || sending || !files.length || fileNames.conflicted() || !z || z.why) return;
    if (expired()) return render();
    const paths = files;
    const request = sending = { recipient: z };
    request.timer = setTimeout(() => {
      if (dead || sending !== request) return;
      request.delayed = true;
      dropMsg = failed(pendingMessage(request));
      const moveFocus = !root.hidden && doc.activeElement === clear;
      render();
      if (moveFocus) check.focus?.();
    }, 5000);
    request.timer.unref?.();
    dropMsg = "";
    render();
    try {
      const session = z.via?.session ?? z.session;
      await ctx.ipc.invoke("files_send", {
        peer: z.id, paths, relayed: !!z.relayed, ...(z.via && { via: z.via }),
        ...(session && { review: { session, receive_label: z.label ?? "" } }),
      });
      if (dead || sending !== request) return;
      clearTimeout(expiryTimer);
      files = [];
      selected = null;
      dropMsg = `Requested transfer of ${paths.length} item${paths.length === 1 ? "" : "s"} to ${z.name}.`;
    } catch (e) {
      if (dead || sending !== request) return;
      if (e?.code === "belum_tersedia") selected = null;
      dropMsg = failed(`Could not send files to ${z.name}. ${errText(e)}`);
    }
    clearTimeout(request.timer);
    sending = null;
    const active = doc.activeElement;
    const returnFocus = !root.hidden && (active === check || active === clear ||
      (!files.length && review.contains(active)));
    shout(dropLive, dropMsg);
    render();
    if (returnFocus) (files.length ? review : pick).focus?.();
  }

  function draw() {
    const z = sending?.recipient ?? recipients.find(matchesRoute);
    const delayed = !!sending?.delayed;
    fileNames.update(files, !!sending, revision);
    const stale = !sending && expired();
    showDrag(dragging);
    review.hidden = !files.length;
    setText(pick, files.length ? "Replace files…" : "Choose files…");
    setText(pickFolder, files.length ? "Replace with folder…" : "Choose folder…");
    setText(dropHint, files.length ? "New files or folders replace this selection." : state?.settings?.experimental?.drag_native
      ? "Drop on a computer here or on Home to choose it. Review before sending."
      : "Drop on a recipient to choose it. Review before sending.");
    const destination = z ? ` for ${z.name}${z.label ? " · " + z.label : ""}${z.relayed ? " · via " + (z.controller || "controller") : ""}` : " selected";
    const folder = folderSelected && files.length > 0;
    folderNote.hidden = !files.length || (!folder && !nativeDrop);
    if (!folderNote.hidden) setText(folderNote, folder
      ? "This includes files in subfolders. Check for private or hidden files before sending."
      : "Dropped folders include subfolders and hidden files. Check the selection before sending.");
    if (!folderNote.hidden) review.setAttribute("aria-describedby", "tr-folder-note");
    else review.removeAttribute("aria-describedby");
    const selection = folder ? "folder" : `${files.length} item${files.length === 1 ? "" : "s"}`;
    setText(reviewTitle, folder && !z ? "Review selected folder" : `Review ${selection}${destination}`);
    const sendLabel = folder ? "Send folder" : fileNames.large() ? `Send all ${files.length} items` : "Send files";
    setText(send, delayed ? "Awaiting confirmation…" : sending ? "Sending offer…" : z ? `${sendLabel} to ${z.name}` : sendLabel);
    setAriaFlag(send, "aria-busy", sending);
    setAriaFlag(pick, "aria-disabled", picking || sending);
    setAriaFlag(pickFolder, "aria-disabled", picking || sending);
    setAriaFlag(send, "aria-disabled", picking || sending || stale || fileNames.conflicted() || !z || z.why);
    if (delayed) send.setAttribute("aria-describedby", "tr-offer-status");
    else if (fileNames.conflicted()) send.setAttribute("aria-describedby", "tr-name-conflicts");
    else send.removeAttribute("aria-describedby");
    setAriaFlag(clear, "aria-disabled", sending && !delayed);
    if (delayed) clear.setAttribute("aria-describedby", "tr-offer-status");
    else clear.removeAttribute("aria-describedby");
    check.hidden = !delayed;
    setAriaFlag(check, "aria-busy", sending?.checking);
    setAriaFlag(check, "aria-disabled", sending?.checking);
    setText(check, sending?.checking ? "Checking transfers…" : "Check transfers");
    setText(dropLive, stale ? "This selection expired after 10 minutes. Choose or drop the files again." :
      dropMsg || (files.length && !z ? recipientHint() : ""));
    dropHelp.hidden = stale || !dropMsg || dropMsg !== failure;
    const sig = JSON.stringify([recipients, selected, !!sending]);
    if (sig === sigs.zones) return;
    sigs.zones = sig;
    const kids = [];
    if (!recipients.length) kids.push(h("div", { class: "ui-empty" },
      h("span", { class: "ui-empty-art", "aria-hidden": "true" }),
      h("div", {}, text("p", {}, "Connect a computer to send files."),
        btn("Open Devices", () => ctx.show?.("devices"), { class: "sharing-link", "data-fk": "z|devices" }))));
    for (const z of recipients) {
      const on = matchesRoute(z);
      const li = h("div", { "data-zone": z.id, "data-file-recipient": z.id, class: `zone${on ? " zone-on" : ""}${z.why ? " zone-off" : ""}` });
      const details = h("div", {}, text("strong", {}, z.name));
      if (z.relayed) details.appendChild(text("span", {}, z.controller ? "Via controller · " + z.controller : "Via controller"));
      if (z.label) details.appendChild(text("span", {}, `Destination folder: ${z.label}`));
      if (z.why) details.appendChild(text("span", { class: "zone-why" }, z.why));
      if (z.connect) details.appendChild(btn("Open Devices", () => ctx.show?.("devices", { device: z.id }),
        { class: "sharing-link", "data-fk": `z:${z.id}|open`, "aria-label": `Open Devices for ${z.name}` }));
      if (z.fix) details.appendChild(btn("Manage access", () => ctx.show?.("devices", { filesFor: z.id }),
        { class: "sharing-link", "data-fk": `z:${z.id}|perms`, "aria-label": `Manage access for ${z.name}` }));
      li.appendChild(details);
      const label = on ? "Selected" : "Select";
      li.appendChild(btn(label, () => {
        if (dead || sending || z.why || sig !== sigs.zones) return;
        selected = z;
        dropMsg = "";
        render();
        // Sending requires a separate action after reviewing the destination and files.
        if (files.length) review.focus?.();
      }, { disabled: !!z.why || !!sending, "aria-label": `${label}: ${z.name}`, "aria-pressed": on ? "true" : "false", "data-fk": `z:${z.id}|pick` }));
      kids.push(li);
    }
    zoneBox.replaceChildren(...kids);
  }

  const unsubscribe = ctx.on_file_drop?.((paths, position) => stage(paths, true, position), showDrag, previewDrop);
  return {
    section,
    ingest,
    draw,
    refreshHover() {
      if (dragging) previewDrop(dragPosition);
    },
    restartBlock: () => picking ? "Finish choosing files before restarting."
      : sending ? "Wait for the transfer offer to finish."
      : files.length ? "Send or clear your file selection before restarting." : null,
    heading,
    unconfirmed: () => !!sending?.delayed,
    focusFallback: () => review.hidden ? pick : review,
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
    unmount() {
      dead = true;
      clearTimeout(sending?.timer);
      sending = null;
      clearTimeout(expiryTimer);
      if (typeof unsubscribe === "function") unsubscribe();
      previewDrop();
    },
  };
}

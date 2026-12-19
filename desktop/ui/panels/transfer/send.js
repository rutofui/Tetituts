import { fileRecipients } from "../../lib/sharing.js";
import { errText, setAriaFlag, setText, shout, transferElements } from "./view.js";

// The picker and native drop share one draft. A route change invalidates the
// reviewed destination without discarding the files to be sent.
export function createFileSender(root, ctx, render) {
  const doc = root.ownerDocument;
  const { h, text, btn, title } = transferElements(doc);
  let dead = false;
  let state = null;
  const sigs = { zones: null, files: null, sending: false };
  let recipients = [];
  let selected = null; // Recipient and route as reviewed, for either selection gesture.
  let files = [];
  let folderSelected = false;
  let sending = false;
  let picking = false;
  let dragging = false;
  let dragTarget = null;
  let dragPosition;
  let dropMsg = "";

  const zoneBox = h("div", { role: "group", "aria-labelledby": "tr-recipient" });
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
  const folderNote = text("p", { id: "tr-folder-note" }, "This includes files in subfolders. Check for private or hidden files before sending.");
  const review = h("div", { "data-send-review": "", "data-fk": "send|review", tabindex: "-1", "aria-labelledby": "tr-tinjau-judul", role: "group" },
    reviewTitle, fileNames, folderNote, send, cancel);
  const pick = btn("Choose files…", () => pickFiles(), { "data-action": "pick-files", "data-fk": "send|pick", "aria-describedby": "tr-drop-hint" });
  const pickFolder = btn("Choose folder…", () => pickFiles(true), { "data-action": "pick-folder", "data-fk": "send|folder", "aria-describedby": "tr-drop-hint" });
  const dropTitle = text("strong", {}, "Drop files here");
  const dropArea = h("div", { class: "file-drop" }, h("div", {}, dropTitle, dropHint), pick, pickFolder);
  const section = h("section", { class: "panel-group", "aria-labelledby": "tr-zona-judul", "data-zones": "" },
    title("tr-zona-judul", "files", "Send files"), dropArea,
    text("h4", { id: "tr-recipient" }, "Recipient"), zoneBox, review, dropLive);

  function ingest(snapshot) {
    state = snapshot;
    recipients = fileRecipients(snapshot);
    if (selected !== null && !recipients.some((z) => !z.why && matchesRoute(z))) {
      selected = null;
      dropMsg = "The target device is no longer available. Choose another device.";
    }
  }

  function say(msg) {
    dropMsg = msg;
    ctx.notify?.(msg);
    shout(dropLive, msg);
    render();
  }

  function recipientHint() {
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

  function stage(paths, navigate, position, folder = false) {
    if (dead || !Array.isArray(paths) || !paths.length) return;
    if (sending) return say("A transfer offer is being sent. Wait for it to finish before adding more files.");
    const hit = dropAt(position);
    if (files.length || (navigate && (root.hidden || position)) || hit) selected = hit?.zone ?? null;
    files = [...paths];
    folderSelected = folder;
    const z = recipients.find(matchesRoute);
    dropMsg = "";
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
      if (!dead && files === previous) say(`Could not choose ${folder ? "a folder" : "files"}. ${errText(e)}`);
    } finally {
      picking = false;
      button.removeAttribute("aria-busy");
      render();
    }
  }

  async function sendFiles() {
    const z = recipients.find(matchesRoute);
    if (dead || picking || sending || !files.length || !z || z.why) return;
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

  function draw() {
    const z = recipients.find(matchesRoute);
    drawFiles();
    showDrag(dragging);
    review.hidden = !files.length;
    setText(pick, files.length ? "Replace files…" : "Choose files…");
    setText(pickFolder, files.length ? "Replace with folder…" : "Choose folder…");
    setText(dropHint, files.length ? "New files or folders replace this selection." : state?.settings?.experimental?.drag_native
      ? "Drop on a device here or on Home to choose it. Review before sending." : "Review before sending.");
    const destination = z ? ` for ${z.name}${z.label ? " · " + z.label : ""}${z.relayed ? " · via " + (z.controller || "controller") : ""}` : " selected";
    const folder = folderSelected && files.length > 0;
    folderNote.hidden = !folder;
    if (folder) review.setAttribute("aria-describedby", "tr-folder-note");
    else review.removeAttribute("aria-describedby");
    const selection = folder ? "folder" : `${files.length} item${files.length === 1 ? "" : "s"}`;
    setText(reviewTitle, folder && !z ? "Review selected folder" : `Review ${selection}${destination}`);
    const sendLabel = folder ? "Send folder" : "Send files";
    setText(send, sending ? "Sending offer…" : z ? `${sendLabel} to ${z.name}` : sendLabel);
    setAriaFlag(send, "aria-busy", sending);
    setAriaFlag(pick, "aria-disabled", picking || sending);
    setAriaFlag(pickFolder, "aria-disabled", picking || sending);
    setAriaFlag(send, "aria-disabled", picking || sending || !z || z.why);
    setAriaFlag(cancel, "aria-disabled", sending);
    setText(dropLive, dropMsg || (files.length && !z ? recipientHint() : ""));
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

  const unsubscribe = ctx.on_file_drop?.((paths, position) => stage(paths, true, position), showDrag, previewDrop);
  return {
    section,
    ingest,
    draw,
    refreshHover() {
      if (dragging) previewDrop(dragPosition);
    },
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
      if (typeof unsubscribe === "function") unsubscribe();
      previewDrop();
    },
  };
}

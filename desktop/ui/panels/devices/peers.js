import { deviceLabel } from "../../lib/device-label.js";
import { controlReason, showControl } from "../../lib/control.js";
import { sessionReceiverLabel } from "../../lib/session.js";
import { PERMS, allPerms } from "../../lib/pairing.js";
import { localOs, supportFor } from "../../lib/support.js";
import { CAPS, CONNECTION, PLATFORMS, SOURCES, THEIR, connectionState } from "./labels.js";

const allOpts = (o) => ({ auto_connect: !!o?.auto_connect, swap_ctrl_cmd: !!o?.swap_ctrl_cmd });
const fileOptions = (o, perms) => ({ files: {
  edge_send: !!(perms?.files_send && o?.files?.edge_send),
  cross_screen: !!(perms?.files_send && o?.files?.cross_screen),
  allow_drop: !!(perms?.files_receive && o?.files?.allow_drop),
  accept_direct: !!(perms?.files_receive && o?.files?.accept_direct),
} });
export const same = (a, b) => JSON.stringify(a) === JSON.stringify(b);

export function createPeerRows(ctx, { el, btn, check, attached }, {
  getState, resultVersion, connectionButton, onPermissionChange, resolvePairing, render, run, say, sayError,
}) {
  let forgetAsk = null;
  // Each command replaces a whole group. Keep the latest edit visible while
  // serializing writes for the same peer and group, independently of other peers.
  const pendingPerms = new Map();
  const pendingOpts = new Map();
  const pendingFiles = new Map();

  // The engine can commit a file option and revoke its permission between
  // two snapshots. Never merge that old opt-in into a later options command.
  function reconcileFileAccess(id, perms) {
    if (perms?.files_send && perms.files_receive) return;
    const edit = pendingFiles.get(id);
    const peer = getState()?.peers?.find(p => p.id === id);
    const previous = edit?.saved ?? fileOptions(peer?.options, peer?.my_perms);
    const current = edit?.value ?? previous;
    const allowed = fileOptions(current, perms);
    // A delayed reply can become the fallback if a later write fails. Its
    // effective value must also reflect any intervening revocation.
    if (edit?.sending) edit.sending = fileOptions(edit.sending, perms);
    if (edit) {
      const fallback = fileOptions(previous, perms);
      if (!same(previous, fallback)) edit.saved = fallback;
    }
    if (same(allowed, current)) return;
    // Hold the cleared options until the engine snapshot catches up, even
    // if the user re-enables the permission before the next snapshot.
    if (edit) edit.value = allowed;
    else pendingFiles.set(id, { value: allowed, saved: allowed });
  }
  function settle(map, id, now) {
    const edit = map.get(id);
    if (!edit) return;
    // A rapid undo can match a snapshot from before the first save. Keep
    // subsequent writes pending until their own command has completed.
    if (edit.sending && edit.saved) edit.observed = now;
    else if (same(edit.value, now) && (!edit.sending || same(edit.sending, now))) map.delete(id);
  }

  async function savePeer(map, id, value, fileAccess = false) {
    const before = resultVersion();
    const edit = map.get(id) ?? {};
    if (fileAccess) edit.fileAccess = true;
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
        edit.saved = edit.sending;
        if (permissions) reconcileFileAccess(id, sent);
      } catch (error) {
        if (map.get(id) !== edit) return;
        if (!same(edit.sending, edit.value)) continue;
        // A successful earlier save may not have reached AppState yet.
        if (edit.saved) edit.value = edit.saved;
        else map.delete(id);
        edit.sending = null;
        if (edit.observed) settle(map, id, edit.observed);
        if (permissions) resolvePairing();
        sayError(error?.message || "Something went wrong.");
        render();
        return;
      }
      if (!same(edit.sending, edit.value)) continue;
      edit.sending = null;
      if (edit.observed) {
        settle(map, id, edit.observed);
        if (permissions) onPermissionChange(id);
      }
      if (permissions) resolvePairing();
      if (edit.fileAccess) render();
      if (before === resultVersion()) say(permissions ? "Permissions updated." : "Options updated.");
      return;
    }
  }

  function peerRow(p, previous, chord, session, state, followup) {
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
    if (phase === "connected" && showControl(state, p, ctx.os) &&
        !(followup && (!state.me.controller || (followup.id === p.id && !followup.outgoing)))) {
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
        discard(p.id);
        render();
        run("peer_forget", { peer: p.id }, "Device forgotten.");
      }));
      manage.append(btn("forget-cancel", "Cancel", () => { forgetAsk = null; render(); }));
    } else {
      manage.append(btn("forget", "Forget device", () => { forgetAsk = p.id; render(); }));
    }

    const mine = pendingPerms.get(p.id)?.value ?? allPerms(p.my_perms);
    let quickFiles;
    const fs = el("fieldset", { class: "dev-perms" });
    fs.append(el("legend", {}, `Permissions for ${name}`));
    fs.append(el("p", { class: "dev-hint" }, "Changes take effect immediately."));
    for (const [k, label, group] of PERMS) {
      if (group) fs.append(el("h4", {}, group));
      fs.append(check(label(name), mine[k], () => {
        if (!attached(fs)) return;
        const perms = Object.fromEntries(PERMS.map(([pk]) => [pk, !!fs.querySelector(`[data-perm="${pk}"]`)?.checked]));
        // Quick options replace both directions at once. Wait for the
        // permission command before constructing another group of options.
        const fileAccess = k === "files_send" || k === "files_receive";
        if (fileAccess && quickFiles) quickFiles.disabled = true;
        void savePeer(pendingPerms, p.id, perms, fileAccess);
        onPermissionChange(p.id, true);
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
      const access = {
        files_send: mine.files_send && p.my_perms?.files_send,
        files_receive: mine.files_receive && p.my_perms?.files_receive,
      };
      const { files } = fileOptions(pendingFiles.get(p.id)?.value ?? p.options, access);
      const group = el("fieldset", { class: "dev-perms dev-file-options" });
      quickFiles = group;
      const change = pendingPerms.get(p.id);
      group.disabled = !!(change?.fileAccess && change.sending);
      group.append(el("legend", {}, "Quick file transfers"));
      const toggle = (key, label, allowed) => {
        const box = check(label, files[key], (value) => {
          if (!allowed || group.disabled || !attached(group)) return;
          const current = fileOptions(pendingFiles.get(p.id)?.value ?? { files }, access).files;
          const next = { ...current, [key]: value };
          if (value && (key === "edge_send" || key === "cross_screen")) {
            const other = key === "edge_send" ? "cross_screen" : "edge_send";
            next[other] = false;
            const otherInput = group.querySelector('[data-option="' + other + '"]');
            if (otherInput) otherInput.checked = false;
          }
          void savePeer(pendingFiles, p.id, { files: next });
        }, { "data-option": key, class: "ui-switch", role: "switch" });
        box.querySelector("input").disabled = !allowed;
        group.append(box);
      };
      const os = ctx.os ?? localOs();
      if (os === "windows" || os === "macos") {
        const mac = os === "macos";
        toggle("cross_screen", `Drag files across screens to ${name}`, access.files_send);
        if (!mac) toggle("edge_send", `Send files at the screen edge to ${name}`, access.files_send);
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
        toggle("allow_drop", `Let ${name} drop files into open folders`, access.files_receive);
        group.append(el("p", { class: "dev-hint" }, mac
          ? "Use empty space in a local Finder folder. Allow Accessibility on this Mac to receive drops and Input Monitoring to drag from Finder."
          : "Enable this on the receiver. Drop in open local folders or on the Windows desktop. You can still review incoming files."));
        if (mac && ["accessibility", "listen_events"].some(key =>
          ["denied", "not_determined"].includes(state.os_permissions?.[key]))) {
          group.append(btn("drag-permissions", "Review Mac permissions", () => ctx.show("onboarding")));
        }
      }
      toggle("accept_direct", `Automatically accept direct file transfers from ${name}`, access.files_receive);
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

  function discard(id) {
    pendingPerms.delete(id);
    pendingOpts.delete(id);
    pendingFiles.delete(id);
  }

  function prune(paired) {
    for (const map of [pendingPerms, pendingOpts, pendingFiles]) {
      for (const id of map.keys()) if (!paired.has(id)) map.delete(id);
    }
    if (!paired.has(forgetAsk)) forgetAsk = null;
  }

  function reconcile(s) {
    // Reconcile only with engine snapshots, never a local redraw of old data.
    for (const p of s?.peers ?? []) {
      if (pendingPerms.has(p.id)) settle(pendingPerms, p.id, allPerms(p.my_perms));
      if (pendingFiles.has(p.id)) {
        reconcileFileAccess(p.id, p.my_perms);
        settle(pendingFiles, p.id, fileOptions(p.options, p.my_perms));
      }
      if (pendingOpts.has(p.id)) settle(pendingOpts, p.id, allOpts(p.options));
    }
  }

  function clear() {
    pendingPerms.clear();
    pendingOpts.clear();
    pendingFiles.clear();
  }

  return { peerRow, discard, prune, reconcile, clear, permissionsPending: id => pendingPerms.has(id) };
}

import { helpButton } from "../../lib/help.js";
import { peerKeyboard } from "../../lib/keyboard.js";
import { CONNECTION, connectionState, deviceLabel } from "../../lib/device-label.js";
import { controlReason, macInputNeeds, needsWaylandEdge, showControl, waylandEdgeHint } from "../../lib/control.js";
import { sessionReceiverLabel } from "../../lib/session.js";
import { PERMS, allPerms } from "../../lib/pairing.js";
import { sessionOs, supportFor } from "../../lib/support.js";
import { ACCESS, CAPS, PLATFORMS, SHORTCUTS } from "./labels.js";

import { routeLabel, standbyLabel } from "./route.js";

const allOpts = (o) => ({ auto_connect: !!o?.auto_connect, swap_ctrl_cmd: !!o?.swap_ctrl_cmd });
const fileOptions = (o, perms) => ({ files: {
  edge_send: !!(perms?.files_send && o?.files?.edge_send),
  cross_screen: !!(perms?.files_send && o?.files?.cross_screen),
  allow_drop: !!(perms?.files_receive && o?.files?.allow_drop),
  accept_direct: !!(perms?.files_receive && o?.files?.accept_direct),
  ...(perms?.files_send && o?.files?.edge_send && o?.files?.on_contact && { on_contact: true }),
} });
export const same = (a, b) => JSON.stringify(a) === JSON.stringify(b);

function edgeHint(state, p, name, mac, files, canSend) {
  if (!canSend) return "Allow files from this computer above.";
  if (!p.online) return "Connect to it directly to use its edge.";
  if (!p.their_perms?.files_receive || !p.caps?.includes("file_receive")) return `Allow receiving files on ${name}.`;
  const sides = new Set((state.layout?.routes ?? [])
    .filter(r => (r.from[0] === "self" || r.from[0] === state.me?.id) && r.to[0] === p.id)
    .map(r => r.side));
  if (!sides.size) return "Place the displays next to each other.";
  const edge = [...sides].join(" or ") + " edge";
  if (!files.cross_screen && (mac || !files.edge_send)) {
    return `Edge transfers are off. ${mac ? "Turn on drag" : "Choose one option above"} to use the ${edge}.`;
  }
  if (files.cross_screen) {
    if (!p.caps?.includes("folder_drag")) return "Cross-screen drag needs a compatible Tetituts build on both computers (Windows or macOS).";
    const missing = mac && macInputNeeds(state.os_permissions, { source: true, target: false }).label;
    if (missing) return `Allow ${missing} on this Mac to drag files from Finder.`;
    const folder = p.os === "macos" ? "Finder" : p.os === "windows" ? "Explorer" : "local";
    return `On ${name}, allow drops into open folders. Drag from ${mac ? "Finder" : "Explorer"} past the ${edge}. Release over empty space in an open ${folder} folder on ${name}. Press Esc to cancel.`;
  }
  const target = p.receive_label ? `${name} · ${p.receive_label}` : name;
  return files.on_contact
    ? `Touch the ${edge} in Explorer to send to ${target} immediately, before you release the mouse. Esc cannot undo a send.`
    : `Release on the ${edge} strip to send a copy to ${target}. Move away or press Esc before release to cancel.`;
}

export function createPeerRows(ctx, { el, btn, check, attached }, {
  peersEl, getState, resultVersion, connectionButton, onPermissionChange, resolvePairing, render, run, say, reportSaveError, openPeer,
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
  // A write can reach the engine even when the reply or its state event
  // never gets here. Recheck the saved group once. Never repeat a write.
  const uncertain = new Map();
  const groups = [pendingPerms, pendingOpts, pendingFiles];
  // Forgetting changes trust only after the engine can save the peer list.
  // Keep this row read-only until we see the result. Never replay a removal
  // or an edit queued against the previous pairing.
  const forgetting = new Map();

  function stopForgetting(id) {
    const task = forgetting.get(id);
    if (task) clearTimeout(task.timer);
    forgetting.delete(id);
  }

  function removalWarning(id, task) {
    const message = task.rejected
      ? "Could not forget the computer. It may still have access."
      : "Could not confirm removal. The computer may still have access.";
    const tip = task.storage ? " Check storage and write access, then try again." : "";
    failed(forgetting, id, message + tip, task.before).task = task;
  }

  async function checkRemoval(id, task) {
    if (forgetting.get(id) !== task || task.reading) return;
    task.reading = true;
    task.observed = false;
    const afterReply = task.acknowledged;
    clearTimeout(task.timer);
    try { await ctx.state.refresh(); }
    catch { /* A fresh event can still settle the operation. */ }
    if (forgetting.get(id) !== task) return;
    if (task.acknowledged && !afterReply) {
      task.reading = false;
      return checkRemoval(id, task);
    }
    // An absent device was handled in reconcile. If no snapshot arrived at
    // all, require a read before another attempt or any permission changes.
    stopForgetting(id);
    if (!task.observed) uncertain.set(id, { removal: true, held: task.held });
    for (const [map, initial] of task.previous ?? []) requireChange(map, id, initial);
    for (const [map, edit] of task.edits) {
      if (edit.appliedFrom) requireChange(map, id, edit.appliedFrom);
    }
    removalWarning(id, task);
    resolvePairing();
    render();
  }

  async function forget(id) {
    if (forgetting.has(id) || uncertain.get(id)?.removal) return;
    forgetAsk = null;
    clearFailure(forgetting, id);
    const previous = uncertain.get(id)?.previous;
    uncertain.delete(id);
    const task = { before: resultVersion(), held: new Map(), edits: new Map(), previous };
    forgetting.set(id, task);
    for (const map of groups) {
      const edit = map.get(id);
      if (!edit) continue;
      task.edits.set(map, edit);
      task.held.set(map, edit.sending ?? edit.saved ?? edit.value);
      forgetEdit(map, id);
    }
    task.timer = setTimeout(() => checkRemoval(id, task), 5000);
    task.timer.unref?.();
    render();
    try {
      await ctx.ipc.invoke("peer_forget", { peer: id });
    } catch (error) {
      task.rejected = true;
      task.storage = error?.code === "gagal_simpan";
      // The timeout read may already have finished. Replace only this
      // attempt's warning and leave any pending read or new pairing alone.
      if (failures.get(id)?.get(forgetting)?.task === task) {
        removalWarning(id, task);
        render();
        return;
      }
      await checkRemoval(id, task);
      return;
    }
    task.acknowledged = true;
    await checkLateReply(forgetting, id, task);
  }

  // A successful command can finish after the timeout read returned the old
  // value. Only recheck if its original warning still belongs to this device.
  async function checkLateReply(map, id, task) {
    const current = () => !map.has(id) && !forgetting.has(id) &&
      (failures.get(id)?.get(map)?.task === task || failures.get(id)?.get(forgetting)?.task?.edits.get(map) === task);
    if (!current()) return;
    if (task.appliedFrom && requireChange(map, id, task.appliedFrom)) render();
    try { await ctx.state.refresh(); }
    catch {
      if (!current() || uncertain.has(id)) return;
      uncertain.set(id, { removal: map === forgetting });
      render();
    }
  }

  // The same peer can have several independent edits in flight. Keep each
  // error on its row across redraws, until that group is saved or discarded.
  const failures = new Map();
  function clearFailure(map, id) {
    const entries = failures.get(id);
    if (!entries?.has(map)) return false;
    entries.get(map).dismiss();
    entries.delete(map);
    if (!entries.size) failures.delete(id);
    return true;
  }
  function failed(map, id, message, before, expected) {
    clearFailure(map, id);
    if (!failures.has(id)) failures.set(id, new Map());
    const group = map === pendingPerms ? "Access"
      : map === pendingOpts ? "Connection and keyboard"
      : map === pendingFiles ? "File shortcuts" : null;
    const detail = group ? `${group} · ${message}` : message;
    const dismiss = reportSaveError(id, message, detail, before);
    const issue = { detail, dismiss, expected };
    failures.get(id).set(map, issue);
    return issue;
  }
  const valueOf = (map, p) => map === pendingPerms ? allPerms(p.my_perms)
    : map === pendingOpts ? allOpts(p.options) : fileOptions(p.options, p.my_perms);

  // A successful write or an actor conflict means this group no longer
  // has its reviewed value. A cached read showing it is not confirmation.
  // Keep independent groups separate and never retry the original command.
  function requireChange(map, id, initial) {
    const peer = getState()?.peers?.find(p => p.id === id);
    if (!peer || !same(valueOf(map, peer), initial)) return false;
    const request = uncertain.get(id) ?? {};
    (request.previous ??= new Map()).set(map, initial);
    uncertain.set(id, request);
    return true;
  }

  function showSaving(id, hint = peersEl.querySelector(`[data-peer="${id}"]`)?.querySelector('[data-field="change-status"]')) {
    if (!hint) return;
    const saving = groups.some(map => map.get(id)?.sending);
    const label = forgetting.has(id) ? "Waiting for removal…"
      : uncertain.has(id) ? "Check the saved settings before making changes."
      : saving ? "Saving changes…" : "Changes take effect immediately.";
    if (hint.textContent === label) return;
    hint.setAttribute("aria-live", saving ? "polite" : "off");
    hint.textContent = label;
  }

  function forgetEdit(map, id) {
    const edit = map.get(id);
    if (edit?.timer != null) clearTimeout(edit.timer);
    if (map.delete(id)) showSaving(id);
  }

  async function recheck(id, request) {
    if (uncertain.get(id) !== request || request.reading) return;
    request.reading = true;
    // Check again is a read-only user action. A late reply while inspecting
    // the saved values must not submit another edit behind the user's back.
    for (const map of groups) {
      const pending = map.get(id)?.waiting;
      if (pending) pending.reviewing = true;
    }
    request.sync();
    try { await ctx.state.refresh(); }
    catch { /* Keep the warning until a fresh snapshot reaches reconcile. */ }
    if (uncertain.get(id) !== request) return;
    request.reading = false;
    request.sync();
  }

  // After a timeout, a different peer's update may still contain the value
  // from before the first write. Only its reply or a confirmed transition to
  // the submitted value can release the user's next edit.
  function releaseQueued(map, id, edit, current) {
    if (!edit.waiting || same(edit.waiting.initial, current) || !same(edit.sending, current)) return false;
    forgetEdit(map, id);
    if (same(current, edit.value)) {
      clearFailure(map, id);
    } else {
      map.set(id, { saved: current });
      void savePeer(map, id, edit.value, current, edit.fileAccess, edit.waiting.before);
    }
    return true;
  }

  function watch(map, id, edit, before, initial) {
    if (edit.timer != null) clearTimeout(edit.timer);
    const timer = edit.timer = setTimeout(async () => {
      let available = true;
      const inFlight = !!edit.sending;
      const currentEdit = () => map.get(id) === edit && edit.timer === timer;
      try {
        await ctx.state.refresh();
        // The first read may have started just before the command completed.
        if (currentEdit() && inFlight && !edit.sending && edit.saved) await ctx.state.refresh();
      } catch { available = false; }
      if (!currentEdit()) return;
      const peer = getState()?.peers?.find(p => p.id === id);
      if (!peer) return;
      const current = valueOf(map, peer);
      if (edit.sending && !same(edit.sending, edit.value)) {
        edit.waiting = { initial, before };
        if (available && releaseQueued(map, id, edit, current)) return;
        if (available && !same(initial, current)) {
          // A different update won. Replacing the whole group would silently
          // undo a setting that wasn't part of the user's queued change.
          forgetEdit(map, id);
          failed(map, id, "These settings changed. Review them before trying again.", before);
          if (map === pendingPerms) resolvePairing();
          render();
          return;
        }
        if (!uncertain.has(id)) uncertain.set(id, {});
        failed(map, id, "Still waiting for an earlier save. Your latest change has not been applied yet.", before);
        render();
        return;
      }
      forgetEdit(map, id);
      if (!available && !uncertain.has(id)) uncertain.set(id, {});
      if (!available || !same(current, edit.value)) {
        if (edit.appliedFrom) requireChange(map, id, edit.appliedFrom);
        const issue = failed(map, id, "Could not confirm changes. Review the saved settings before trying again.", before, edit.value);
        if (edit.sending) issue.task = edit;
      } else clearFailure(map, id);
      if (map === pendingPerms) resolvePairing();
      render();
    }, 5000);
    timer.unref?.();
  }

  function settle(map, id, now) {
    const edit = map.get(id);
    if (!edit) return false;
    if (edit.waiting) {
      if (!edit.waiting.reviewing && (same(now, edit.waiting.initial) || same(now, edit.sending))) {
        return releaseQueued(map, id, edit, now);
      }
      // The user chose to review, or this group was edited elsewhere.
      // Keep an explicit warning even if the snapshot happens to match the
      // last choice. A still-pending first write may arrive after that read.
      forgetEdit(map, id);
      failed(map, id, "Could not confirm your last change. Check the saved settings before trying again.", edit.waiting.before);
      return true;
    }
    // A rapid undo can match a snapshot from before the first save. Keep
    // subsequent writes pending until their own command has completed.
    if (edit.sending && edit.saved) edit.observed = now;
    else if (same(edit.value, now) && (!edit.sending || same(edit.sending, now))) {
      forgetEdit(map, id);
      // An event can confirm a retry before the command replies. A fallback
      // after a failed undo can also match; it must not clear the error.
      return !!edit.sending && clearFailure(map, id);
    }
    return false;
  }

  async function savePeer(map, id, value, reviewed, fileAccess = false, before = resultVersion()) {
    const edit = map.get(id) ?? { initial: reviewed };
    if (fileAccess) edit.fileAccess = true;
    edit.value = value;
    map.set(id, edit);
    if (edit.sending) return;
    const permissions = map === pendingPerms;
    while (map.get(id) === edit) {
      const sent = edit.sending = edit.value;
      edit.observed = null;
      edit.waiting = null;
      showSaving(id);
      const initial = edit.saved ?? edit.initial;
      watch(map, id, edit, before, initial);
      try {
        if (permissions) await ctx.ipc.invoke("peer_set_perms", { peer: id, perms: sent, before: initial });
        else await ctx.ipc.invoke("peer_set_options", { peer: id, ...sent, before: initial });
        if (!same(initial, sent)) edit.appliedFrom = initial;
        if (map.get(id) !== edit) return checkLateReply(map, id, edit);
        edit.saved = edit.sending;
        if (permissions) reconcileFileAccess(id, sent);
        if (edit.waiting?.reviewing) return;
      } catch (error) {
        if (map.get(id) !== edit) return;
        if (error?.code === "settings_conflict") {
          forgetEdit(map, id);
          const stale = requireChange(map, id, initial);
          failed(map, id, "These settings changed. Review them before trying again.", before);
          if (permissions) resolvePairing();
          render();
          if (stale) {
            try { await ctx.state.refresh(); }
            catch { /* Check again remains available for a read-only retry. */ }
          }
          return;
        }
        // If the first write was rejected, an undo back to the confirmed
        // original value is already satisfied. Do not submit it again.
        if (edit.waiting?.reviewing) return;
        if (edit.waiting && same(edit.waiting.initial, edit.value)) {
          forgetEdit(map, id);
          clearFailure(map, id);
          if (permissions) resolvePairing();
          render();
          return;
        }
        if (!same(edit.sending, edit.value)) continue;
        // A successful earlier save may not have reached AppState yet.
        if (edit.saved) edit.value = edit.saved;
        else forgetEdit(map, id);
        edit.sending = null;
        if (edit.observed) settle(map, id, edit.observed);
        if (permissions) resolvePairing();
        failed(map, id, error?.message || "Could not save changes. Try again.", before);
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
      showSaving(id);
      if (clearFailure(map, id) || edit.fileAccess) render();
      if (before === resultVersion() && !failures.size) say(permissions ? "Access updated." : "Options updated.");
      return;
    }
  }

  function peerRow(p, previous, chord, session, state, followup, opened) {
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
    if (r) meta.append(el("span", { "data-field": "route" }, routeLabel(r)));
    const standby = r && standbyLabel(p);
    if (standby) meta.append(el("span", { "data-field": "standby" }, standby));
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
    if (phase === "disconnected" && p.last_error) {
      const hint = el("p", { class: "dev-hint", "data-field": "offline-help" },
        "Check that Tetituts is open on the other computer and both computers can reach each other.");
      const help = helpButton(peersEl.ownerDocument, ctx, "offline", name);
      help.setAttribute("data-fk", `${p.id}:offline-help`);
      notes.push(hint, help);
    }

    const acts = el("div", { class: "dev-actions" });
    const request = uncertain.get(p.id);
    const removal = forgetting.get(p.id);
    const locked = !!removal || !!request?.removal;
    const held = removal?.held ?? request?.held;
    if (removal) notes.push(el("p", { class: "dev-hint", role: "status", "data-field": "forget-status" },
      "Forgetting computer… It may still have access until removal is confirmed."));
    if (!locked && phase === "connected" && showControl(state, p, ctx.os) &&
        !(followup && (!state.me.controller || (followup.id === p.id && !followup.outgoing)))) {
      const why = controlReason(state, p, ctx.os) || (needsWaylandEdge(state) && waylandEdgeHint(state, p.id));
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
      } else if (!followup && chord && session.kind === "local") focus.setAttribute("aria-describedby", "dev-return-shortcut");
      acts.append(focus);
    }
    // Keep Disconnect available while we check whether access was revoked.
    if (p.online || p.connecting || (!locked && !p.pending_pair)) {
      const link = connectionButton(p, phase);
      link.setAttribute("aria-label", `${link.textContent} · ${name}`);
      acts.append(link);
    }
    const manageButton = btn("details", "Manage", () => attached(row) && openPeer(p.id), { "aria-label": `Manage ${name}` });
    // The page itself is titled with the name.
    manageButton.hidden = identity.querySelector("strong").hidden = !!opened;
    acts.append(manageButton);
    if (request) {
      const warning = el("div", { class: "dev-actions" });
      const note = el("span", { "data-field": "save-warning", role: "status" });
      const retry = btn("check-settings", "Check again", () => attached(retry) && recheck(p.id, request));
      // Keep the focused button in place while the read is pending.
      request.sync = () => {
        note.textContent = request.reading ? "Checking saved settings…"
          : request.removal ? "The computer may still have access. Check whether it is still paired."
          : "Could not confirm changes. Check the saved settings before making more changes.";
        retry.setAttribute("aria-disabled", String(!!request.reading));
        retry.setAttribute("aria-busy", String(!!request.reading));
      };
      request.sync();
      warning.append(note, retry);
      notes.push(warning);
    }
    for (const issue of failures.get(p.id)?.values() ?? []) {
      if (request && issue.expected) continue; // The read-only recheck already explains the uncertainty.
      notes.push(el("p", { class: "dev-error", "data-field": "save-error" }, issue.detail));
    }
    row.append(info, acts, ...notes);

    // The page for one computer. The list keeps it ready but hidden, so an
    // edit in progress and open sections survive going back and forth.
    const body = el("div", { class: "dev-page" });
    body.hidden = !opened;
    const pane = (title, attrs) => {
      const section = el("section", { class: "panel-group dev-pane", "aria-label": title, ...attrs });
      section.append(el("h3", {}, title));
      return section;
    };
    // Sections that most people set once. The summary says what is on.
    const disclosure = (key, title) => {
      const box = el("details", { class: "panel-group dev-pane dev-details", "data-pane": key });
      if (previous?.querySelector(`[data-pane="${key}"]`)?.hasAttribute("open")) box.setAttribute("open", "");
      const summary = el("summary", { "data-action": key });
      const status = el("span", { class: "dev-pane-state", "data-field": `${key}-state` });
      summary.append(el("strong", {}, title), status);
      box.append(summary);
      return { box, say: text => {
        if (status.textContent !== text) status.textContent = text;
        summary.setAttribute("aria-label", `${title}, ${text}`);
      } };
    };

    const mine = held?.get(pendingPerms) ?? pendingPerms.get(p.id)?.value ?? allPerms(p.my_perms);
    const theirs = p.their_perms && allPerms(p.their_perms);
    let quickFiles;
    const access = pane("Access", { "data-pane": "access" });
    const changeStatus = el("p", { class: "dev-hint", "data-field": "change-status" });
    showSaving(p.id, changeStatus);
    const table = el("table", { class: "dev-access" });
    const headings = el("tr");
    const direction = (from, to) => {
      const cell = el("th", { scope: "col" });
      cell.append(el("span", {}, from), el("span", { "aria-hidden": "true" }, " → "), el("span", { class: "sr-only" }, " to "), el("span", {}, to));
      return cell;
    };
    headings.append(el("td"), direction(name, "This computer"), direction("This computer", name));
    const tbody = el("tbody");
    const cells = [];
    const syncAccess = () => { for (const sync of cells) sync(); };
    const granted = key => !!table.querySelector(`[data-perm="${key}"]`)?.checked;
    for (const { title, hint, ways } of ACCESS) {
      const line = el("tr");
      const head = el("th", { scope: "row" }, title);
      if (hint) head.append(el("span", { class: "dev-hint" }, hint));
      line.append(head);
      for (const { own, other } of ways) {
        const cell = el("td");
        const id = `dev-access-${own ?? "their-" + other}-${p.id}`;
        const status = el("span", { class: "dev-access-state", id, ...(other && { "data-their": other }) });
        if (own) {
          const toggle = check(status, mine[own], () => {
            if (uncertain.has(p.id) || forgetting.has(p.id) || !attached(table)) return;
            const perms = Object.fromEntries(PERMS.map(([key]) => [key, granted(key)]));
            // File shortcuts replace both directions at once. Wait for the
            // access command before constructing another group of options.
            const fileAccess = own === "files_send" || own === "files_receive";
            if (fileAccess && quickFiles) quickFiles.disabled = true;
            syncAccess();
            void savePeer(pendingPerms, p.id, perms, mine, fileAccess);
            onPermissionChange(p.id, true);
          }, { "data-perm": own, class: "ui-switch", role: "switch",
            "aria-label": PERMS.find(([key]) => key === own)[1](name), "aria-describedby": id });
          cell.append(toggle);
        } else cell.append(status);
        cells.push(() => {
          const allowed = !other || theirs?.[other];
          const text = own && !granted(own) ? "Off"
            : other && !theirs ? "Checking…"
            : own === "broadcast" && !granted("control") ? "Needs mouse and keyboard"
            : allowed ? "Allowed" : own ? "Off on the other computer" : "Not allowed there";
          if (status.textContent !== text) status.textContent = text;
          status.setAttribute("data-allowed", String(text === "Allowed"));
        });
        line.append(cell);
      }
      tbody.append(line);
    }
    const thead = el("thead");
    thead.append(headings);
    table.append(thead, tbody);
    syncAccess();
    access.append(changeStatus, table);
    if (theirs && ACCESS.some(({ ways }) => ways.some(({ other }) => other && !theirs[other]))) {
      access.append(el("p", { class: "dev-hint", "data-field": "their-access-hint" },
        "To allow what is off there, open Devices on the other computer."));
    }

    const o = held?.get(pendingOpts) ?? pendingOpts.get(p.id)?.value ?? allOpts(p.options);
    const os = el("div", { class: "dev-options" });
    const local = sessionOs(state.backends, ctx.os);
    const keys = peerKeyboard(local, p.os, o.swap_ctrl_cmd);
    const keyHintId = `dev-keyboard-${p.id}`;
    const keyHint = el("p", { id: keyHintId, class: "dev-hint", "data-field": "keyboard-mapping" }, keys.hint);
    const link = disclosure("diagnostics", "Connection and keyboard");
    const linkState = auto => link.say(auto ? "Connects automatically" : "Connects when you ask");
    const sendOpt = () => {
      if (uncertain.has(p.id) || forgetting.has(p.id) || !attached(os)) return;
      const on = (k) => !!os.querySelector(`[data-option="${k}"]`)?.checked;
      const v = { auto_connect: on("auto_connect"), swap_ctrl_cmd: on("swap_ctrl_cmd") };
      keyHint.textContent = peerKeyboard(local, p.os, v.swap_ctrl_cmd).hint;
      linkState(v.auto_connect);
      void savePeer(pendingOpts, p.id, v, o);
    };
    os.append(check("Connect automatically", o.auto_connect, sendOpt, { "data-option": "auto_connect", class: "ui-switch", role: "switch" }));
    os.append(check(keys.label, o.swap_ctrl_cmd, sendOpt, {
      "data-option": "swap_ctrl_cmd", class: "ui-switch", role: "switch", "aria-describedby": keyHintId,
    }), keyHint);
    linkState(o.auto_connect);
    link.box.append(os);

    const shortcuts = disclosure("shortcuts", "File shortcuts");
    if (!p.pending_pair) {
      const allowedFiles = {
        files_send: mine.files_send && p.my_perms?.files_send,
        files_receive: mine.files_receive && p.my_perms?.files_receive,
      };
      const { files } = fileOptions(held?.get(pendingFiles) ?? pendingFiles.get(p.id)?.value ?? p.options, allowedFiles);
      const group = el("fieldset", { class: "dev-perms dev-file-options" });
      quickFiles = group;
      const change = pendingPerms.get(p.id);
      group.disabled = !!(change?.fileAccess && change.sending);
      group.append(el("legend", { class: "sr-only" }, "File shortcuts"));
      const mac = local === "macos";
      const hint = el("p", { class: "dev-hint", "data-field": "edge-hint" });
      const summarize = next => shortcuts.say(Object.keys(SHORTCUTS).filter(key => next[key]).map(key => SHORTCUTS[key]).join(", ") || "Off");
      let contact;
      const showTrigger = next => {
        if (!contact) return;
        contact.hidden = !next.edge_send;
        const input = contact.querySelector("input");
        input.checked = !!next.on_contact;
        input.disabled = !allowedFiles.files_send || !next.edge_send;
      };
      const toggle = (key, label, allowed, note) => {
        const box = check(label, files[key], (value) => {
          if (!allowed || group.disabled || uncertain.has(p.id) || forgetting.has(p.id) || !attached(group)) return;
          const current = fileOptions(pendingFiles.get(p.id)?.value ?? { files }, allowedFiles).files;
          const next = { ...current, [key]: value };
          if (value && (key === "edge_send" || key === "cross_screen")) {
            const other = key === "edge_send" ? "cross_screen" : "edge_send";
            next[other] = false;
            const otherInput = group.querySelector('[data-option="' + other + '"]');
            if (otherInput) otherInput.checked = false;
          }
          if (!next.edge_send || !next.on_contact) delete next.on_contact;
          showTrigger(next);
          summarize(next);
          hint.textContent = edgeHint(state, p, name, mac, next, allowedFiles.files_send);
          void savePeer(pendingFiles, p.id, { files: next }, { files });
        }, { "data-option": key, class: "ui-switch", role: "switch", ...(note && { "aria-describedby": note }) });
        box.querySelector("input").disabled = !allowed;
        group.append(box);
        return box;
      };
      if (local === "windows" || local === "macos") {
        toggle("cross_screen", "Drag files across screens", allowedFiles.files_send);
        if (!mac) {
          toggle("edge_send", "Send files at the screen edge", allowedFiles.files_send);
          contact = toggle("on_contact", "Send immediately on contact, before release", allowedFiles.files_send);
          showTrigger(files);
        }
        hint.textContent = edgeHint(state, p, name, mac, files, allowedFiles.files_send);
        group.append(hint,
          btn("edge-layout", "Arrange displays", () => ctx.show("layout", { device: p.id })));
        toggle("allow_drop", "Let it drop files into open folders here", allowedFiles.files_receive, `dev-drop-${p.id}`);
        group.append(el("p", { class: "dev-hint", id: `dev-drop-${p.id}` }, mac
          ? "Use empty space in a local Finder folder. Allow Accessibility on this Mac to receive drops and Input Monitoring to drag from Finder."
          : "Enable this on the receiver. Drop in open local folders or on the Windows desktop. You can still review incoming files."));
        if (mac && macInputNeeds(state.os_permissions, { source: allowedFiles.files_send, target: allowedFiles.files_receive }).label) {
          group.append(btn("drag-permissions", "Open System permissions", () => ctx.show("onboarding")));
        }
      }
      toggle("accept_direct", "Accept its direct file transfers automatically", allowedFiles.files_receive, `dev-accept-${p.id}`);
      group.append(el("p", { class: "dev-hint", id: `dev-accept-${p.id}` }, !p.my_perms?.files_receive ? "Allow files to this computer above."
        : state.settings?.auto_accept_files ? "Automatic acceptance is already on for all allowed computers in Settings."
        : "It can save files without asking, including manual sends and allowed drops into other folders."));
      shortcuts.box.append(group);
      summarize(files);
    }

    if (p.last_error) link.box.append(el("p", { "data-field": "last_error" }, `Previous error · ${p.last_error}`));
    if (p.addresses?.length) link.box.append(el("p", { "data-field": "addresses" }, `Known addresses · ${p.addresses.join(", ")}`));
    const caps = (p.caps ?? []).map((c) => CAPS[c] ?? c).join(", ");
    link.box.append(el("p", { "data-field": "caps" }, `Capabilities · ${caps || "unknown"}`));
    if (r && p.os) {
      const label = supportFor(state?.support, { os: p.os, role: "target", feature: "inject", route: r.kind });
      if (label) link.box.append(el("p", { "data-field": "control-support" }, `Remote control · ${label}`));
    }
    link.box.append(btn("review-network", "Try another way to connect", () => ctx.show("connect")));

    const remove = pane("Remove", { "data-pane": "remove" });
    const manage = el("div", { class: "dev-actions" });
    if (forgetAsk === p.id && !locked) {
      manage.append(el("span", { "data-field": "forget-ask" }, `Forget ${name}? To connect again, you’ll need to pair it again.`));
      manage.append(btn("forget-confirm", "Yes, forget computer", event => {
        if (event.detail > 1 || forgetAsk !== p.id || !attached(manage)) return;
        void forget(p.id);
      }));
      manage.append(btn("forget-cancel", "Cancel", () => {
        if (!attached(manage)) return;
        forgetAsk = null;
        render();
      }));
    } else {
      const button = btn("forget", removal ? "Forgetting computer…" : "Forget computer", event => {
        if (locked || event.detail > 1 || !attached(manage)) return;
        forgetAsk = p.id;
        render();
      });
      if (locked) button.setAttribute("aria-disabled", "true");
      if (removal) button.setAttribute("aria-busy", "true");
      manage.append(el("span", { class: "dev-hint" }, "Ends the pairing and all access between both computers."), button);
    }
    remove.append(manage);

    body.append(access, ...(p.pending_pair ? [] : [shortcuts.box]), link.box, remove);
    if (request || removal) {
      for (const input of body.querySelectorAll("input")) input.disabled = true;
    }
    row.append(body);
    return row;
  }

  function discard(id) {
    if (forgetAsk === id) forgetAsk = null;
    stopForgetting(id);
    clearFailure(forgetting, id);
    uncertain.delete(id);
    for (const map of groups) {
      clearFailure(map, id);
      forgetEdit(map, id);
    }
  }

  function prune(paired) {
    for (const map of [forgetting, failures, uncertain, ...groups]) {
      for (const id of map.keys()) if (!paired.has(id)) discard(id);
    }
    if (!paired.has(forgetAsk)) forgetAsk = null;
  }

  function reconcile(s) {
    // Reconcile only with engine snapshots, never a local redraw of old data.
    let recovered = false;
    if (s?.peers) {
      // A timeout warning still belongs to the original removal. Its
      // confirmation may arrive during a manual check, after the timer ended.
      const removals = new Map(forgetting);
      for (const [id, errors] of failures) {
        const task = errors.get(forgetting)?.task;
        if (task && !task.rejected && !removals.has(id)) removals.set(id, task);
      }
      for (const [id, task] of removals) {
        if (s.peers.some(p => p.id === id)) {
          if (task.reading) task.observed = true;
          continue;
        }
        discard(id);
        if (task.before === resultVersion() && !failures.size) say("Computer forgotten.");
        recovered = true;
      }
    }
    for (const p of s?.peers ?? []) {
      if (pendingFiles.has(p.id)) reconcileFileAccess(p.id, p.my_perms);
      for (const map of groups) {
        const expected = failures.get(p.id)?.get(map)?.expected;
        if (!expected && !map.has(p.id)) continue;
        const value = valueOf(map, p);
        if (expected && same(expected, value)) recovered = clearFailure(map, p.id) || recovered;
        if (settle(map, p.id, value)) recovered = true;
      }
    }
    if (s?.peers) for (const [id, request] of uncertain) {
      if (request.previous?.size) {
        const peer = s.peers.find(p => p.id === id);
        if (!peer) continue;
        for (const [map, initial] of request.previous) {
          if (!same(valueOf(map, peer), initial)) request.previous.delete(map);
        }
        if (request.previous.size) continue;
      }
      if (groups.some(map => map.get(id)?.waiting)) continue;
      uncertain.delete(id);
      recovered = true;
    }
    return recovered;
  }

  function clear() {
    uncertain.clear();
    for (const id of forgetting.keys()) stopForgetting(id);
    for (const id of failures.keys()) discard(id);
    for (const map of groups) for (const id of map.keys()) forgetEdit(map, id);
  }

  return { peerRow, discard, prune, reconcile, clear,
    permissionsPending: id => pendingPerms.has(id) || uncertain.has(id) || forgetting.has(id) };
}

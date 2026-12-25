import { listenerScope, liveStatus } from "../lib/dom.js";
import { connectionState, deviceLabel } from "../lib/device-label.js";
import { captureFailed, captureIssue, controlReason, crossingGuide, macInputNeeds, macInputRoles, sharedInputReason, SHARED_START } from "../lib/control.js";
import { sessionView, sharedPointerEnabled } from "../lib/session.js";
import { BROADCAST_NEEDS_CONTROL, allPerms, pairingRequests, pairingWindow } from "../lib/pairing.js";
import { formatChord } from "../lib/keyboard.js";
import { helpButton } from "../lib/help.js";
import { sessionOs } from "../lib/support.js";
import { createPairingDialog } from "./devices/dialog.js";
import { HINT_CONTROLLER, HINT_CONTROLLER_SHARED } from "./devices/labels.js";

import { createPeerRows, same } from "./devices/peers.js";
import { routeLabel, slowRouteNotice } from "./devices/route.js";
import { createDeviceView } from "./devices/view.js";

export function mount(root, ctx) {
  const doc = root.ownerDocument;
  const subscriptions = listenerScope();
  const checkRoute = slowRouteNotice(ctx.notify);
  let pairingMessage = null;
  const pairing = pairingRequests(ctx, root, {
    onPairing(event, dial) {
      if (event.type === "pairing_prompt") pairingResultVersion++;
      if (dial?.earlier && pairingMessage === dial.endpoint) say("");
      onPairing(event, dial);
    },
    onDismiss: attempt => dismissComparison(attempt),
    onWindowChange() { renderAdd(); resolvePairing(); },
    onEarlier: (name, message) => reportEarlier(name, message),
    onOtherPair(endpoint) {
      if (pairingMessage?.type === endpoint.type && pairingMessage.value === endpoint.value) say("");
    },
  });
  let state = null;
  let dead = false;
  let windowTimer;
  // A pairing result can arrive before the command that caused it returns.
  let pairingResultVersion = 0;
  let followup = null;
  const pendingLinks = new Map();

  const getState = () => state;
  const view = createDeviceView(root, missingPeer);
  const { el, btn, attached, focusKey, restoreFocus, usable } = view;
  const status = el("p", { class: "dev-status", "data-device-status": "", ...liveStatus });
  // A failure in the status line always comes with a way to look it up.
  const statusHelp = el("div", { class: "dev-status-help" });
  statusHelp.hidden = true;
  function offerHelp(topic) {
    if (!topic && !root.hidden && statusHelp.contains(doc.activeElement)) heading.focus?.();
    statusHelp.replaceChildren(...(topic ? [helpButton(doc, ctx, topic)] : []));
    statusHelp.hidden = !topic;
  }
  // The shell announces where the pointer is. Add only setup guidance here.
  const pointerNote = el("p", { class: "dev-hint", "data-role": "pointer-note" });
  pointerNote.hidden = true;
  const permBanner = el("div", { class: "dev-hint dev-perm-banner", "data-role": "macos-perm-banner" });
  permBanner.hidden = true;
  const hint = el("div", { class: "dev-hint dev-controller" });
  const hintText = el("span", { "data-hint": "controller", id: "dev-controller-hint" });
  hint.append(hintText, btn("settings", "Open Settings", () => ctx.show("settings")));
  const head = el("div", { class: "dev-head" });
  const heading = el("h2", { id: "dev-h-peers", tabindex: "-1" }, "Your computers");
  // Pairing happens in one place. While it is going on, this only leads there.
  const addDevice = btn("add-device", "Connect a computer", () =>
    ctx.show("connect", pairingActive() ? {} : { start: true }));
  // One computer's page replaces the list. Its title is the computer's name.
  let opened = null;
  const allPeers = btn("all-computers", "All computers", () => {
    const id = opened;
    openPeer(null);
    (Array.from(peersEl.querySelectorAll("[data-peer]")).find(p => p.getAttribute("data-peer") === id)
      ?.querySelector('[data-action="details"]') ?? heading).focus?.();
  });
  allPeers.hidden = true;
  head.append(allPeers, heading, addDevice);
  const peersEl = el("section", { class: "dev-section panel-group", "aria-labelledby": "dev-h-peers", "data-section": "peers" });
  const next = el("div", { class: "dev-next", "data-section": "after-pairing" });
  next.hidden = true;

  // Pemberitahuan shell untuk galat terakhir; ditarik saat pesan berikutnya menggantikannya.
  let errNotice = 0;
  let linkError = null;
  let saveNotice = null;
  const dropNotice = () => {
    saveNotice = null;
    if (errNotice) { ctx.dismiss_notice?.(errNotice); errNotice = 0; }
  };
  const say = (t, endpoint = null) => {
    if (dead) return;
    pairingMessage = endpoint;
    linkError = null;
    dropNotice();
    offerHelp(null);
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
  function sayError(t, opts, endpoint = null, notification = t) {
    if (dead) return;
    pairingMessage = endpoint;
    linkError = null;
    dropNotice();
    offerHelp(opts?.help);
    status.setAttribute("aria-live", "off");
    status.textContent = t;
    if (statusVisible()) {
      status.setAttribute("aria-live", "polite");
      status.textContent = "";
      status.textContent = t;
    } else errNotice = ctx.notify?.(notification, opts) ?? 0;
  }
  function reportSaveError(id, message, detail, before) {
    const opts = { panel: "devices", device: id, label: "Open Devices", help: "access" };
    const notification = `${deviceLabel(state, id)} · ${detail}`;
    // Keep a new comparison or result in the main status. Its notification
    // and the failed save have independent lifetimes, even on another tab.
    if (before !== pairingResultVersion) {
      const notice = ctx.notify?.(notification, opts);
      return () => { if (notice) ctx.dismiss_notice?.(notice); };
    }
    sayError(message, opts, null, notification);
    const token = saveNotice = {};
    return () => { if (saveNotice === token) say(""); };
  }
  const commandError = e => e?.code === "bukan_pengendali" ? HINT_CONTROLLER
    : (typeof e?.message === "string" && e.message) || "Something went wrong.";
  // A failed request can finish after the user has already compared a code
  // with another device. Keep that result and report the problem separately.
  const linkNotices = new Map();
  function clearLinkNotice(id) {
    const pending = linkNotices.get(id);
    if (pending) ctx.dismiss_notice?.(pending.notice);
    linkNotices.delete(id);
  }
  function linkProblem(link, message) {
    if (!finishLink(link)) return;
    if (link.before === pairingResultVersion) {
      sayError(message, { help: "offline" });
      linkError = link;
    } else {
      const notice = ctx.notify?.(`${deviceLabel(state, link.id)} · ${message}`,
        { panel: "devices", device: link.id, label: "Open Devices" });
      if (notice) linkNotices.set(link.id, { ...link, notice });
    }
  }
  async function run(cmd, args, link) {
    const before = pairingResultVersion;
    try {
      await ctx.ipc.invoke(cmd, args);
    } catch (e) {
      if (dead) return;
      if (link) linkProblem(link, commandError(e));
      else if (before === pairingResultVersion) sayError(commandError(e), { help: "access" });
      else ctx.notify?.(commandError(e), { help: "access" });
    }
  }

  function finishLink(request) {
    if (pendingLinks.get(request.id) !== request) return false;
    clearTimeout(request.timer);
    pendingLinks.delete(request.id);
    const button = peersEl.querySelector(`[data-peer="${request.id}"]`)?.querySelector("[data-connection]");
    button?.removeAttribute("aria-disabled");
    button?.removeAttribute("aria-busy");
    return true;
  }

  // IPC acknowledges the command. Only a snapshot can say whether a link is up
  // or the engine is still retrying, including automatic retries after a failure.
  function connectionButton(p, phase) {
    const action = p.online || p.connecting ? "disconnect" : "connect";
    const label = p.online ? "Disconnect" : p.connecting ? "Cancel connection attempt" : "Reconnect";
    const markPending = () => {
      button.setAttribute("aria-disabled", "true");
      button.setAttribute("aria-busy", "true");
    };
    const button = btn(action, label, async event => {
      // A second click may land on the opposite action after a state change.
      if (event.detail > 1 || pendingLinks.has(p.id) || !attached(button)) return;
      if (linkError?.id === p.id) say("");
      clearLinkNotice(p.id);
      const request = { id: p.id, phase, before: pairingResultVersion };
      pendingLinks.set(p.id, request);
      markPending();
      request.timer = setTimeout(async () => {
        try { await ctx.state.refresh(); }
        catch { /* The user can retry explicitly if the phase is still unknown. */ }
        linkProblem(request, `Could not confirm the connection change for ${deviceLabel(state, p.id)}. Check the other computer before trying again.`);
      }, 5000);
      request.timer.unref?.();
      await run(`peer_${action}`, { peer: p.id }, request);
    }, { "data-connection": "", "aria-describedby": `dev-status-${p.id}` });
    if (pendingLinks.has(p.id)) markPending();
    return button;
  }

  const rows = createPeerRows(ctx, view, {
    peersEl, getState, resultVersion: () => pairingResultVersion, connectionButton, onPermissionChange,
    resolvePairing: () => resolvePairing(), render, run, say, reportSaveError,
    openPeer: id => { openPeer(id); heading.focus?.(); },
  });
  const { dlgSlot, earlier, reportEarlier, onKey, resolvePairing, onPairing, dismissComparison, stopDialog } = createPairingDialog(root, ctx, view, {
    heading, pairing, getState, isDead: () => dead, permissionsPending: rows.permissionsPending,
    onResult, say, sayError, commandError,
  });
  root.replaceChildren(head, status, statusHelp, earlier, next, pointerNote, peersEl, permBanner, hint, dlgSlot);
  subscriptions.on(doc, "keydown", onKey);

  const pairingActive = () => {
    const { canStop, missing } = pairingWindow(ctx, state?.pairing);
    return canStop || missing;
  };
  function renderAdd() {
    const { open, missing } = pairingWindow(ctx, state?.pairing);
    const label = missing ? "Review pairing" : open ? "Accepting requests · View" : "Connect a computer";
    if (addDevice.textContent !== label) addDevice.textContent = label;
    // The tab above already leads there. Repeat it only when the list is empty
    // or pairing is going on.
    const focused = doc.activeElement === addDevice;
    addDevice.hidden = !state || !!opened || (state.peers.length > 0 && !pairingActive());
    if (focused && addDevice.hidden && !root.hidden) heading.focus?.();
    clearTimeout(windowTimer);
    if (!open) return;
    windowTimer = setTimeout(renderAdd, Math.min(state.pairing.open_until - Date.now() + 50, 2 ** 31 - 1));
    windowTimer.unref?.();
  }

  function onPermissionChange(id, edited = false) {
    if (followup?.id !== id) return;
    if (edited) followup.previousPerms = null;
    renderNext();
  }

  function onResult(ev, pendingAnswer, pendingGoal, background = false) {
    pairingResultVersion++;
    const approved = pendingAnswer?.accept && pendingAnswer.attempt === ev.attempt;
    if (approved && ev.ok && ev.peer) {
      rows.discard(ev.peer);
      clearLinkNotice(ev.peer);
      const pending = pendingLinks.get(ev.peer);
      if (pending) finishLink(pending);
      if (background && followup) { render(); return; }
      // A re-pair may still have the previous session's permissions in state.
      const current = state?.peers?.find(p => p.id === ev.peer)?.my_perms;
      const previous = current && allPerms(current);
      followup = { id: ev.peer, ...pendingGoal,
        previousPerms: previous && !same(previous, pendingAnswer.perms) ? previous : null };
      render();
    }
  }

  // This is a diagram of the two involved displays, not a draggable draft.
  // The segment and arrow use the applied route, including partial overlaps.
  function edgeDiagram(guide) {
    const { number, destination, side, vertical, offset, fraction } = guide;
    const art = el("div", { class: "dev-crossing", "aria-hidden": "true", "data-crossing": side });
    const from = el("span", { class: "dev-origin" }, String(number));
    const bar = el("i", { "data-segment": side });
    bar.style[vertical ? "top" : "left"] = offset * 100 + "%";
    bar.style[vertical ? "height" : "width"] = fraction * 100 + "%";
    bar.append(el("b", {}, { left: "←", right: "→", top: "↑", bottom: "↓" }[side]));
    from.append(bar);
    art.append(from, el("span", {}, String(destination)));
    return art;
  }

  const SIDE_LABEL = { left: "Left", right: "Right", above: "Above", below: "Below" };
  const layoutDoc = () => JSON.stringify(state?.layout?.doc);
  // The engine places every new computer on the right. Ask once where it
  // really is, so the first trial does not start from the wrong edge.
  function sideQuestion() {
    if (!followup || followup.placed) return null;
    return followup.placing?.choices ?? ctx.sideChoices?.(followup.id) ?? null;
  }
  const focusNext = () => {
    if (!root.hidden) next.querySelector("button")?.focus?.();
  };
  async function place(side, choices) {
    const target = followup;
    if (!target || target.placing || dead) return;
    if (side === choices.side) {
      target.placed = true;
      renderNext();
      return focusNext();
    }
    target.placing = { side, choices };
    target.placeFailed = false;
    target.layoutBefore = layoutDoc();
    renderNext();
    next.querySelector(`[data-action="place-${side}"]`)?.focus?.();
    const saved = await ctx.placeDevice(target.id, side).catch(() => false);
    target.placing = null;
    if (saved) target.placed = true;
    else {
      target.placeFailed = true;
      target.layoutBefore = null;
    }
    if (dead || followup !== target) return;
    const held = next.contains(doc.activeElement);
    renderNext();
    if (held) focusNext();
  }
  function sideControls({ choices, busy }) {
    const group = el("div", { class: "dev-sides", role: "group", "aria-labelledby": "dev-next-text" });
    for (const { side, taken } of choices.sides) {
      const button = btn(`place-${side}`, SIDE_LABEL[side], () => {
        if (!taken && attached(button)) place(side, choices);
      }, { "aria-pressed": String(side === (busy ?? choices.side)) });
      if (taken) {
        button.setAttribute("aria-label", `${SIDE_LABEL[side]} is occupied by ${taken}`);
        button.setAttribute("data-tooltip", `${SIDE_LABEL[side]} is occupied by ${taken}`);
      }
      if (taken || busy) button.setAttribute("aria-disabled", "true");
      if (busy === side) button.setAttribute("aria-busy", "true");
      group.append(button);
    }
    return group;
  }
  let shownSides = "";
  const sidesKey = () => JSON.stringify([sideQuestion(), !!followup?.placing]);
  function syncPlacement() {
    if (dead || !followup || followup.placing || sidesKey() === shownSides) return;
    const fk = focusKey();
    const before = doc.activeElement;
    renderNext();
    if (fk && !attached(before)) restoreFocus(fk);
  }

  // PairingResult can precede the matching AppState. Never select another
  // peer by name and never send test input or files on the user's behalf.
  function renderNext() {
    shownSides = sidesKey();
    // Setup guidance belongs to the list and to the computer it is about.
    if (!followup || (opened && opened !== followup.id)) {
      next.hidden = true;
      next.replaceChildren();
      return;
    }
    const { id, outgoing, shared, request } = followup;
    const peer = state?.peers?.find(p => p.id === id);
    const perms = allPerms(peer?.my_perms);
    if (peer?.my_perms && !same(perms, followup.previousPerms)) followup.previousPerms = null;
    const name = deviceLabel(state, id, "the paired computer");
    const controls = el("div", { class: "dev-actions" });
    const jump = (label, panel, options) => controls.append(btn(`next-${panel}`, label, () => ctx.show(panel, options)));
    const finish = (label, action = "finish") => controls.append(btn(action, label, () => {
      followup = null;
      render();
      heading.focus?.();
    }));
    const inputRoles = { source: !!(shared || outgoing), target: perms.control };
    const missingInput = sessionOs(state?.backends, ctx.os) === "macos" && macInputNeeds(state?.os_permissions, inputRoles).label;
    // The peer only advertises this capability while its setting and input adapters are ready.
    const remotePointerReady = peer?.caps?.includes("shared_pointer");
    const recovery = sessionOs(state?.backends, ctx.os) === "macos"
      ? "Return using the menu bar" : "Choose Return to this computer";
    let message, diagram, sides;
    if (!peer || peer.pending_pair) message = "Waiting for the other computer to finish pairing.";
    else if (followup.previousPerms || rows.permissionsPending(id) || !peer.my_perms) message = `Checking access for ${name}…`;
    else if (!peer.online) {
      message = peer.connecting ? `Connecting to ${name}…` : `${name} is paired but not connected.`;
      controls.append(btn("next-connect", "Review connection", () => showDevice(id)?.focus?.()));
    } else if (state.controlled_by?.peer === id && (!perms.control || (state.controlled_by.broadcast && !perms.broadcast))) {
      message = `Waiting for the previous control session with ${name} to end.`;
    } else if (shared && (peer.os === "linux" || !perms.control)) {
      message = peer.os === "linux"
        ? `Shared pointer isn’t supported on Linux. Review the access you granted to ${name}.`
        : `Shared pointer needs control in both directions. This computer hasn’t allowed ${name} to control it.`;
      controls.append(btn("next-permissions", "Review access", () => showDevice(id, "control")?.focus?.()));
    } else if (!outgoing && perms.broadcast && !perms.control) {
      message = `${BROADCAST_NEEDS_CONTROL} Review the access you granted to ${name}.`;
      controls.append(btn("next-permissions", "Review access", () => showDevice(id, "control")?.focus?.()));
    } else if (!outgoing && !perms.control) {
      message = `Connected to ${name}.`;
      if (perms.files_send || perms.files_receive || perms.clip_read || perms.clip_write) {
        message += " Review the destination and access in Sharing.";
        jump("Open Sharing", "transfer");
      } else {
        message += ` No access granted to ${name}.`;
        controls.append(btn("next-permissions", "Review access", () => showDevice(id)?.focus?.()));
      }
    } else if ((shared || outgoing) && !peer.their_perms?.control) {
      message = `${name} hasn’t allowed mouse and keyboard control. On ${name}, open Devices and allow it for this computer.`;
    } else if (missingInput) {
      message = `Allow ${missingInput} on this Mac to use the mouse and keyboard.`;
      jump("Open System permissions", "onboarding", { inputRoles });
    } else if (state.session_blocked) {
      message = sessionView(state, ctx.os).message;
    } else if (shared && !state.settings?.shared_pointer) {
      message = `Turn on “Shared pointer” in Settings on ${remotePointerReady ? "this computer" : "both computers"}.`;
      jump("Open Settings", "settings", { sharedPointer: true });
    } else if ((shared || outgoing) && captureIssue(state)) {
      message = captureIssue(state);
      if (captureFailed(state)) jump("Open Settings", "settings", { capture: true });
    } else if (shared && sharedInputReason(state, ctx.os)) {
      message = sharedInputReason(state, ctx.os);
      jump("Open System permissions", "onboarding", { inputRoles });
    } else if (shared && !remotePointerReady) {
      message = `On ${name}, check that “Shared pointer” is on in Settings and Tetituts has its system permissions.`;
    } else if (!shared && !outgoing) {
      message = `To try controlling this computer, use the mouse and keyboard on ${name}. To stop, choose Take back control at the top of this window.`;
    } else {
      const session = sessionView(state, ctx.os);
      const holder = state.pointer_on ?? (session.kind === "remote" ? state.focus.peer : null);
      const remote = holder && holder !== state.me.id;
      const guide = remote ? holder === id && crossingGuide(state, state.me.id, id) : crossingGuide(state, id);
      const reason = shared
        ? (!state.pointer_on ? SHARED_START : "")
        : controlReason(state, peer, ctx.os);
      const recoverFirst = session.kind === "broadcast" || (!shared && session.kind === "incoming");
      if (recoverFirst || (remote && !guide)) {
        message = `${session.message}. Choose “${session.label}” before testing the edge from this computer.`;
      } else if (!remote && !reason && (sides = sideQuestion())) {
        message = `Where is ${name}? Choose its side of this computer.`;
        controls.append(btn("place-skip", "Skip", () => {
          if (!followup || followup.placing) return;
          followup.placed = true;
          renderNext();
          focusNext();
        }));
      } else if (followup.placeFailed) {
        message = `The position of ${name} wasn’t saved. Your change is still in Arrange displays.`;
        jump("Arrange displays", "layout", { device: id });
        controls.append(btn("place-skip", "Skip", () => {
          if (followup) followup.placeFailed = false;
          renderNext();
          focusNext();
        }));
      } else if (followup.layoutBefore && followup.layoutBefore === layoutDoc()) {
        message = "Updating the screen edges…";
      } else if (reason || !guide) {
        message = reason || `Check the display positions and the edge connecting this computer to ${name}.`;
        jump("Arrange displays", "layout");
        jump("Open Settings", "settings");
      } else if (followup.help && !remote) {
        diagram = edgeDiagram(guide);
        message = `Release all keys and mouse buttons. ${guide.text} If the screens are on the wrong side, choose Arrange displays.`;
        controls.append(btn("next-retry", "Try again", () => {
          followup.help = false;
          renderNext();
          next.querySelector("button")?.focus?.();
        }));
        jump("Arrange displays", "layout");
        jump("Open Settings", "settings");
      } else {
        diagram = edgeDiagram(guide);
        followup.help = false;
        const chord = formatChord(state.settings?.chord, sessionOs(state?.backends, ctx.os));
        message = remote
          ? `The pointer is on ${name}. ${guide.text} Check that the pointer returns to this computer.`
          : `${recovery}${chord ? ` or press ${chord}` : ""}. ${guide.text} Check that the pointer moves to ${name} and back.`;
        finish("It worked", "trial-done");
        controls.append(btn("next-position", "Change position", () => {
          if (remote || !ctx.sideChoices?.(id)) return ctx.show("layout", { device: id });
          Object.assign(followup, { placed: false, layoutBefore: null });
          renderNext();
          focusNext();
        }));
        controls.append(btn("next-help", "It didn’t work", () => {
          followup.help = true;
          renderNext();
          next.querySelector("button")?.focus?.();
        }));
      }
    }
    if (request && peer?.online && !peer.pending_pair && peer.their_perms) {
      const missing = [];
      if (request.clipboard && perms.clip_read && !peer.their_perms.clip_write) missing.push("clipboard text");
      if (request.files && perms.files_send && !peer.their_perms.files_receive) missing.push("file offers");
      if (missing.length) message += ` ${name} hasn’t allowed ${missing.join(" or ")} from this computer.`;
      const back = [];
      if (request.clipboard_return && perms.clip_write && !peer.their_perms.clip_read) back.push("clipboard text");
      if (request.files_return && perms.files_receive && !peer.their_perms.files_send) back.push("files");
      if (back.length) message += ` ${name} isn’t sharing ${back.join(" or ")} with this computer.`;
    }
    finish("Finish later");
    next.hidden = false;
    next.replaceChildren(...(diagram ? [diagram] : []), el("p", { id: "dev-next-text" }, message),
      ...(sides ? [sideControls({ choices: sides, busy: followup.placing?.side })] : []), controls);
  }

  function missingPeer() {
    say("That computer is no longer paired. Choose another one or connect it again.");
    return heading;
  }
  function openPeer(id) {
    if (opened === id) return;
    opened = id;
    render();
  }
  function showDevice(id, permission, connection) {
    const peer = state?.peers?.find(p => p.id === id);
    if (!peer) { openPeer(null); return missingPeer(); }
    openPeer(id);
    const row = Array.from(peersEl.querySelectorAll("[data-peer]")).find(p => p.getAttribute("data-peer") === id);
    const link = row.querySelector("[data-connection]");
    if (!permission && link && !peer.online) return link;
    const recheck = row.querySelector('[data-action="check-settings"]');
    if (recheck) return recheck;
    if (connection) {
      const pane = row.querySelector('[data-pane="diagnostics"]');
      pane.setAttribute("open", "");
      return pane.querySelector("summary");
    }
    return permission ? row.querySelector(`[data-perm="${permission}"]`) : heading;
  }
  function updateControl() {
    for (const button of peersEl.querySelectorAll('[data-action="focus"]')) {
      // Keep keyboard focus on this action until the engine reports a change.
      if (ctx.pendingControl?.()) button.setAttribute("aria-disabled", "true");
      else button.removeAttribute("aria-disabled");
    }
  }

  function render() {
    const fk = focusKey();
    const focusedBefore = fk ? doc.activeElement : null;

    const peers = state?.peers ?? [];
    const paired = new Set(peers.map(p => p.id));
    if (state && !paired.has(opened)) opened = null;
    const title = opened ? deviceLabel(state, opened) : "Your computers";
    if (heading.textContent !== title) heading.textContent = title;
    allPeers.hidden = !opened;
    if (opened) peersEl.setAttribute("data-view-page", "device");
    else peersEl.removeAttribute("data-view-page");
    if (followup && paired.has(followup.id)) followup.seen = true;
    else if (followup?.seen) followup = null;
    const enabled = sharedPointerEnabled(state, ctx.os);
    const needMacPerm = !followup && sessionOs(state?.backends, ctx.os) === "macos" &&
      macInputNeeds(state?.os_permissions, macInputRoles(state)).label;
    permBanner.hidden = !needMacPerm;
    if (needMacPerm) {
      permBanner.replaceChildren(
        el("span", {}, "Mouse and keyboard control needs system permissions on this Mac. You can still connect computers and review incoming files."),
        btn("open-onboarding", "Open System permissions", () => ctx.show("onboarding")),
      );
    } else {
      permBanner.replaceChildren();
    }
    hint.hidden = !!followup || !peers.length || state?.me?.controller !== false;
    hintText.textContent = hint.hidden ? "" : HINT_CONTROLLER;
    rows.prune(paired);
    const session = sessionView(state, ctx.os);
    const eligible = enabled && peers.some(p => p.online && !p.pending_pair && p.caps?.includes("shared_pointer") && p.my_perms?.control && p.their_perms?.control);
    pointerNote.hidden = !!followup || !enabled || session.kind !== "unknown";
    if (!hint.hidden && enabled) hintText.textContent = HINT_CONTROLLER_SHARED;
    pointerNote.textContent = pointerNote.hidden ? "" : eligible ? sharedInputReason(state, ctx.os) || `Shared pointer enabled. ${SHARED_START}`
      : "Shared pointer enabled. Connect a compatible computer and allow control in both directions.";
    const current = link => peers.some(p => p.id === link.id && connectionState(p) === link.phase);
    for (const link of pendingLinks.values()) if (!current(link)) finishLink(link);
    for (const link of linkNotices.values()) if (!current(link)) clearLinkNotice(link.id);
    if (linkError && !current(linkError)) say("");
    const previous = new Map(Array.from(peersEl.querySelectorAll("[data-peer]"), row => [row.getAttribute("data-peer"), row]));
    const pl = el("ul", { class: "dev-list ui-rows" });
    const chord = formatChord(state?.settings?.chord, sessionOs(state?.backends, ctx.os));
    pl.append(...peers.map((p) => {
      const row = rows.peerRow(p, previous.get(p.id), chord, session, state, followup, p.id === opened);
      row.hidden = !!opened && p.id !== opened;
      return row;
    }));
    const shortcut = el("p", { id: "dev-return-shortcut", class: "dev-hint" }, `Return to this computer: ${chord}.`);
    const showHint = !followup && session.kind === "local" && chord && peers.some(p => !controlReason(state, p, ctx.os));
    peersEl.replaceChildren(...(showHint ? [shortcut] : []), peers.length ? pl : el("p", { class: "ui-empty" }, !state ? "Loading computers…"
      : "No computers yet. Connect one to share your mouse, keyboard, clipboard and files."));
    updateControl();
    renderAdd();
    renderNext();
    // A focused element that is still attached must not be focused again.
    if (!(focusedBefore && attached(focusedBefore))) restoreFocus(fk);
  }

  let lastView, lastLatency;
  function update(s) {
    if (dead) return;
    state = s ?? null;
    const recovered = rows.reconcile(s);
    if (s) checkRoute(s.peers, id => deviceLabel(s, id));
    resolvePairing();
    // A transfer can deliver ten snapshots per second. Keep the actual buttons,
    // checkboxes and disclosures under the pointer while their data is unchanged.
    // Heartbeats change the round trip estimate without changing any action
    // on a row. Keep a pointer-down or keyboard selection on the same node.
    const latency = [];
    const devices = s?.peers?.map(p => {
      if (!p.online || !p.route) return p;
      const { rtt_ms, ...route } = p.route;
      latency.push(rtt_ms);
      return { ...p, route };
    });
    const samples = latency.join(",");
    const view = JSON.stringify([ctx.os, s?.me, devices, s?.roster, s?.pairing,
      s?.focus, s?.controlled_by, s?.shared_controllers, s?.pointer_on, s?.session_blocked,
      s?.backends?.session, s?.backends?.wayland, s?.backends?.caps, s?.capture,
      s?.settings?.chord, s?.settings?.shared_pointer, s?.settings?.auto_accept_files, s?.os_permissions, s?.layout, s?.support,
      !!(followup && rows.permissionsPending(followup.id))]);
    const measured = samples !== lastLatency;
    lastLatency = samples;
    if (!recovered && view === lastView) {
      if (measured) {
        const routes = new Map(s.peers.map(p => [p.id, p.online && p.route]));
        for (const row of peersEl.querySelectorAll("[data-peer]")) {
          const route = routes.get(row.getAttribute("data-peer"));
          const label = row.querySelector('[data-field="route"]');
          if (route && label) {
            const text = routeLabel(route);
            if (label.textContent !== text) label.textContent = text;
          }
        }
      }
      return updateControl();
    }
    lastView = view;
    render();
  }
  update(ctx.state?.get?.());

  return {
    updateControl,
    syncPlacement,
    get page() { return opened; },
    // The Devices tab always leads to the list. Back returns to one computer.
    showPage(id) { openPeer(state?.peers?.some(p => p.id === id) ? id : null); },
    showDevice,
    showFilePermission: id => showDevice(id, "files_send"),
    showClipboardPermission: (id, direction) => showDevice(id, direction === "write" ? "clip_write" : "clip_read"),
    update,
    unmount() {
      if (dead) return;
      dead = true;
      subscriptions.clear();
      pairing.stop();
      clearTimeout(windowTimer);
      stopDialog();
      rows.clear();
      dropNotice();
      for (const link of pendingLinks.values()) finishLink(link);
      for (const id of linkNotices.keys()) clearLinkNotice(id);
      root.replaceChildren();
    },
  };
}

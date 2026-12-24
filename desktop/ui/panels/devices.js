import { lanDiscovery, localAddressList } from "../lib/discovery.js";
import { listenerScope, liveStatus } from "../lib/dom.js";
import { connectionState, deviceCode, deviceLabel } from "../lib/device-label.js";
import { captureFailed, captureIssue, controlReason, crossingGuide, macInputNeeds, macInputRoles, sharedInputReason, SHARED_START } from "../lib/control.js";
import { sessionView, sharedPointerEnabled } from "../lib/session.js";
import { BROADCAST_NEEDS_CONTROL, allPerms, pairingRequests, pairingRetryHint, pairingWindow } from "../lib/pairing.js";
import { formatChord } from "../lib/keyboard.js";
import { sessionOs } from "../lib/support.js";
import { createPairingDialog } from "./devices/dialog.js";
import { HINT_CONTROLLER, HINT_CONTROLLER_SHARED } from "./devices/labels.js";
import { createNearbyDevices } from "./devices/nearby.js";
import { createPeerRows, same } from "./devices/peers.js";
import { routeLabel, slowRouteNotice } from "./devices/route.js";
import { createDeviceView } from "./devices/view.js";

export function mount(root, ctx) {
  const doc = root.ownerDocument;
  const subscriptions = listenerScope();
  const checkRoute = slowRouteNotice(ctx.notify);
  const discovery = lanDiscovery(ctx);
  let pairingMessage = null;
  const pairing = pairingRequests(ctx, root, {
    onPairing(event, dial) {
      if (event.type === "pairing_prompt") pairingResultVersion++;
      if (dial?.earlier && pairingMessage === dial.endpoint) say("");
      onPairing(event, dial);
    },
    onDismiss: attempt => dismissComparison(attempt),
    onWindowChange() { renderAdd(); renderWindow(); resolvePairing(); },
    onOtherPair(endpoint) {
      if (pairingMessage?.type === endpoint.type && pairingMessage.value === endpoint.value) say("");
    },
  });
  const addresses = localAddressList(doc, ctx.notify, ctx.toast);
  let state = null;
  let dead = false;
  let timer = null;
  // A pairing result can arrive before the command that caused it returns.
  let pairingResultVersion = 0;
  let followup = null;
  let adding = false;
  const pendingLinks = new Map();

  const getState = () => state;
  const view = createDeviceView(root, missingPeer);
  const { el, btn, attached, focusKey, restoreFocus, usable } = view;
  const status = el("p", { class: "dev-status", "data-device-status": "", ...liveStatus });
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
  const add = el("div", { class: "dev-add", id: "dev-add" });
  const next = el("div", { class: "dev-next", "data-section": "after-pairing" });
  next.hidden = true;
  const winEl = el("section", { class: "dev-section panel-group", "aria-labelledby": "dev-h-win", "data-section": "pairing-window" });
  const winControls = el("div", { class: "dev-window-actions" });
  const retry = pairing.retryButton();
  const localDetails = el("details", { class: "dev-details" });
  const localSummary = el("summary", { "data-field": "local-code" });
  const localId = el("code", { "data-field": "local-id" });
  localDetails.append(localSummary, localId, addresses.root);
  winEl.append(winControls, localDetails);
  let firstUse;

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
    status.setAttribute("aria-live", "off");
    status.textContent = t;
    if (statusVisible()) {
      status.setAttribute("aria-live", "polite");
      status.textContent = "";
      status.textContent = t;
    } else errNotice = ctx.notify?.(notification, opts) ?? 0;
  }
  function reportSaveError(id, message, detail, before) {
    const opts = { panel: "devices", device: id, label: "Review device" };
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
      sayError(message);
      linkError = link;
    } else {
      const notice = ctx.notify?.(`${deviceLabel(state, link.id)} · ${message}`,
        { panel: "devices", device: link.id, label: "Review device" });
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
      else if (before === pairingResultVersion) sayError(commandError(e));
      else ctx.notify?.(commandError(e));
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
        linkProblem(request, `Could not confirm the connection change for ${deviceLabel(state, p.id)}. Check the other device before trying again.`);
      }, 5000);
      request.timer.unref?.();
      await run(`peer_${action}`, { peer: p.id }, request);
    }, { "data-connection": "", "aria-describedby": `dev-status-${p.id}` });
    if (pendingLinks.has(p.id)) markPending();
    return button;
  }

  const { candEl, renderCandidates } = createNearbyDevices(doc, ctx, view, {
    discovery, pairing, getState, say, sayError,
    showEarlierFailure(endpoint, name, message) {
      if (pairingMessage === endpoint) say("");
      reportEarlier(name, message);
    },
  });
  const rows = createPeerRows(ctx, view, {
    peersEl, getState, resultVersion: () => pairingResultVersion, connectionButton, onPermissionChange,
    resolvePairing: () => resolvePairing(), render, run, say, reportSaveError,
  });
  const { dlgSlot, earlier, reportEarlier, onKey, resolvePairing, onPairing, dismissComparison, stopDialog } = createPairingDialog(root, ctx, view, {
    heading, pairing, getState, isDead: () => dead, permissionsPending: rows.permissionsPending,
    onResult, say, sayError, commandError,
  });
  add.append(candEl, winEl);
  root.replaceChildren(head, status, earlier, pairing.statusCheck(), next, add, pointerNote, peersEl, permBanner, hint, dlgSlot);
  subscriptions.on(doc, "keydown", onKey);

  const winOpen = () => pairingWindow(ctx, state?.pairing).canStop;
  const countdownText = () =>
    `Time left to receive requests: ${Math.max(0, Math.ceil((state.pairing.open_until - Date.now()) / 1000))} s.`;
  function renderAdd() {
    const showWindow = winOpen() || pairingWindow(ctx, state?.pairing).missing;
    add.hidden = !state || (!firstUse && !adding && !showWindow);
    addDevice.hidden = !state || firstUse || showWindow;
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
    info.append(el("h3", { id: "dev-h-win", class: "group-title", "data-icon": "computer" },
      pv?.awaiting_decision ? "Pairing in progress" : "Incoming pairing"));
    const kids = [info];
    if (pv?.awaiting_decision) {
      const { message, canStop, canRetry } = pairingWindow(ctx, pv);
      info.append(el("p", { id: "dev-review-status", ...liveStatus }, message));
      retry.hidden = !canRetry;
      if (canRetry) {
        retry.setAttribute("aria-describedby", "dev-review-status");
        kids.push(retry);
      }
      if (canStop) kids.push(btn("pairing-close", "Close pairing", change(false)));
    } else if (winOpen()) {
      info.append(el("p", { "data-field": "countdown" }, countdownText()));
      info.append(el("p", {}, `On the other computer, select Pair next to ${state?.me?.name || "this computer’s name"}.`));
      info.append(el("p", { "data-field": "attempts" }, `Attempts remaining: ${pv.attempts_left}`));
      kids.push(btn("pairing-close", "Close pairing", change(false)));
    } else {
      const listening = state?.me?.listening !== false;
      info.append(listening
        ? el("p", {}, "Allow another computer to pair with this one for 60 seconds.")
        : el("p", { id: "dev-listen-off", "data-field": "listening-off" }, "Incoming connections are off. Turn on “Accept incoming connections” in Settings to pair from another computer."));
      const reason = pv?.closed_reason === "paired" ? "Paired successfully" : listening && pairingRetryHint(pv);
      if (reason) info.append(el("p", { "data-field": "closed_reason" }, reason));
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
    pairing.syncWindow(pairingWindow(ctx, pv).receiving);
    if (winOpen() && !pv?.awaiting_decision) timer ??= setInterval(tick, 1000);
    else stopTimer();
  }
  function stopTimer() { if (timer) { clearInterval(timer); timer = null; } }
  function tick() {
    if (dead) return stopTimer();
    const c = winEl.querySelector('[data-field="countdown"]');
    // Memperbarui teks di tempat menjaga fokus pada tombol penutup.
    if (c && winOpen()) c.textContent = countdownText();
    else { renderWindow(); renderAdd(); }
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
      adding = false;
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

  // PairingResult can precede the matching AppState. Never select another
  // peer by name and never send test input or files on the user's behalf.
  function renderNext() {
    if (!followup) {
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
    let message, diagram;
    if (!peer || peer.pending_pair) message = "Waiting for this device to finish pairing.";
    else if (followup.previousPerms || rows.permissionsPending(id) || !peer.my_perms) message = `Checking permissions for ${name}…`;
    else if (!peer.online) {
      message = peer.connecting ? `Connecting to ${name}…` : `${name} is paired but not connected.`;
      controls.append(btn("next-connect", "Review connection", () => showDevice(id)?.focus?.()));
    } else if (state.controlled_by?.peer === id && (!perms.control || (state.controlled_by.broadcast && !perms.broadcast))) {
      message = `Waiting for the previous control session with ${name} to end.`;
    } else if (shared && (peer.os === "linux" || !perms.control)) {
      message = peer.os === "linux"
        ? `Shared pointer isn’t supported on Linux. Review the access you granted to ${name}.`
        : `Shared pointer needs control in both directions. This computer hasn’t allowed ${name} to control it.`;
      controls.append(btn("next-permissions", "Review permissions", () => showDevice(id, "control")?.focus?.()));
    } else if (!outgoing && perms.broadcast && !perms.control) {
      message = `${BROADCAST_NEEDS_CONTROL} Review the access you granted to ${name}.`;
      controls.append(btn("next-permissions", "Review permissions", () => showDevice(id, "control")?.focus?.()));
    } else if (!outgoing && !perms.control) {
      message = `Connected to ${name}.`;
      if (perms.files_send || perms.files_receive || perms.clip_read || perms.clip_write) {
        message += " Review the destination and permissions in Sharing.";
        jump("Open Sharing", "transfer");
      } else {
        message += ` No access granted to ${name}.`;
        controls.append(btn("next-permissions", "Review permissions", () => showDevice(id)?.focus?.()));
      }
    } else if ((shared || outgoing) && !peer.their_perms?.control) {
      message = `${name} hasn’t allowed mouse and keyboard control. Review permissions on ${name} in Devices.`;
    } else if (missingInput) {
      message = `Allow ${missingInput} on this Mac to use the mouse and keyboard.`;
      jump("Review permissions", "onboarding", { inputRoles });
    } else if (state.session_blocked) {
      message = sessionView(state, ctx.os).message;
    } else if (shared && !state.settings?.shared_pointer) {
      message = `Turn on “Share one pointer across devices” in Settings on ${remotePointerReady ? "this computer" : "both computers"}.`;
      jump("Open Settings", "settings", { sharedPointer: true });
    } else if ((shared || outgoing) && captureIssue(state)) {
      message = captureIssue(state);
      if (captureFailed(state)) jump("Open Settings", "settings", { capture: true });
    } else if (shared && sharedInputReason(state, ctx.os)) {
      message = sharedInputReason(state, ctx.os);
      jump("Review permissions", "onboarding", { inputRoles });
    } else if (shared && !remotePointerReady) {
      message = `On ${name}, check that “Share one pointer across devices” is on in Settings and Tetituts has input permissions.`;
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
        controls.append(btn("next-position", "Change position", () => ctx.show("layout", { device: id })));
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
    }
    finish("Finish later");
    next.hidden = false;
    next.replaceChildren(...(diagram ? [diagram] : []), el("p", {}, message), controls);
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
    const recheck = row.querySelector('[data-action="check-settings"]');
    if (recheck) return recheck;
    return permission ? row.querySelector(`[data-perm="${permission}"]`) : row.querySelector("summary");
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
    const addingFocused = doc.activeElement === addDevice;
    const peers = state?.peers ?? [];
    const paired = new Set(peers.map(p => p.id));
    if (followup && paired.has(followup.id)) followup.seen = true;
    else if (followup?.seen) followup = null;
    const enabled = sharedPointerEnabled(state, ctx.os);
    const needMacPerm = !followup && sessionOs(state?.backends, ctx.os) === "macos" &&
      macInputNeeds(state?.os_permissions, macInputRoles(state)).label;
    permBanner.hidden = !needMacPerm;
    if (needMacPerm) {
      permBanner.replaceChildren(
        el("span", {}, "Open the permissions guide to enable mouse and keyboard control. You can still pair devices and review incoming files."),
        btn("open-onboarding", "Open permissions guide", () => ctx.show("onboarding")),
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
      : "Shared pointer enabled. Connect a compatible device and allow control in both directions.";
    const current = link => peers.some(p => p.id === link.id && connectionState(p) === link.phase);
    for (const link of pendingLinks.values()) if (!current(link)) finishLink(link);
    for (const link of linkNotices.values()) if (!current(link)) clearLinkNotice(link.id);
    if (linkError && !current(linkError)) say("");
    const previous = new Map(Array.from(peersEl.querySelectorAll("[data-peer]"), row => [row.getAttribute("data-peer"), row]));
    const pl = el("ul", { class: "dev-list" });
    const chord = formatChord(state?.settings?.chord, sessionOs(state?.backends, ctx.os));
    pl.append(...peers.map((p) => rows.peerRow(p, previous.get(p.id), chord, session, state, followup)));
    const shortcut = el("p", { id: "dev-return-shortcut", class: "dev-hint" }, `Return to this computer: ${chord}.`);
    const showHint = !followup && session.kind === "local" && chord && peers.some(p => !controlReason(state, p, ctx.os));
    peersEl.replaceChildren(...(showHint ? [shortcut] : []), peers.length ? pl : el("p", { class: "dev-empty" }, "Loading devices…"));
    updateControl();
    firstUse = !!state && !peers.length;
    if (winOpen()) adding = true;
    renderAdd();
    renderCandidates(state);
    winEl.hidden = !state;
    renderWindow();
    renderNext();
    // Elemen terfokus yang masih terpasang tidak perlu (dan tidak boleh) difokus ulang.
    if (addingFocused && addDevice.hidden) heading.focus?.();
    else if (!(focusedBefore && attached(focusedBefore))) restoreFocus(fk);
  }

  subscriptions.on(discovery, "change", render);
  let lastView, lastLatency;
  function update(s) {
    if (dead) return;
    state = s ?? null;
    const recovered = rows.reconcile(s);
    if (s) checkRoute(s.peers);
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
    const view = JSON.stringify([ctx.os, s?.me, devices, s?.roster, s?.candidates, s?.pairing, winOpen(),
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
    showAddDevice,
    showDevice,
    showFilePermission: id => showDevice(id, "files_send"),
    showClipboardPermission: (id, direction) => showDevice(id, direction === "write" ? "clip_write" : "clip_read"),
    update,
    unmount() {
      if (dead) return;
      dead = true;
      subscriptions.clear();
      pairing.stop();
      stopTimer();
      stopDialog();
      rows.clear();
      dropNotice();
      for (const link of pendingLinks.values()) finishLink(link);
      for (const id of linkNotices.keys()) clearLinkNotice(id);
      root.replaceChildren();
    },
  };
}

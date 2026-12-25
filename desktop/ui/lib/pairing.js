import { waitForRead } from "./ipc.js";
import { element, liveStatus } from "./dom.js";

export const PAIR_EXPIRED = "The pairing code expired. Select Connect a computer on both computers and compare the new code.";
export const PAIR_ACCESS_CHANGED = "Pairing stopped because you changed access or forgot this computer.";
export const PAIR_SAVE_FAILED = "Could not save the pairing. Check storage and try again.";
export const PAIR_REVIEW = "Check the pairing code on both computers and finish the current request.";

// An incoming comparison can outlive the 60-second admission window.
// Keep an explicit way out if the workspace lost the dialog or its listener.
// Closing admission never cancels a decision already sent to the other side.
export function pairingWindow(ctx, view) {
  const open = (view?.open_until ?? 0) > Date.now();
  const reviewing = !!view?.awaiting_decision;
  const incoming = reviewing && (validAttempt(view.incoming_attempt) || !!view.incoming_review || !view.outgoing_review);
  const group = ctx.pairRequests;
  const missing = reviewing && !!group?.missing;
  const canRetry = missing && !!group.listener?.active && ctx.canComparePairing?.() !== false;
  const canStop = reviewing ? missing && incoming : open;
  const message = !missing ? PAIR_REVIEW
    : incoming ? "The pairing code is unavailable. Select Stop to start over."
    : "The pairing code is unavailable. Reopen Tetituts if you still can’t see it.";
  // A comparison can hide Stop while admission is still open. An incoming
  // decision can also outlive admission. Neither means Close has completed.
  return { open, receiving: open || incoming, reviewing, canStop, missing, canRetry, message };
}

export const BROADCAST_NEEDS_CONTROL = "Broadcast also needs mouse and keyboard access to this computer.";

// The receiving window can close without any pairing_result, including
// when its local timer expires before the next engine snapshot arrives.
export function pairingRetryHint(view) {
  const reason = view?.closed_reason ?? (view?.open_until && view.open_until <= Date.now() ? "expired" : null);
  switch (reason) {
    case "closed": return "Stopped accepting requests.";
    case "attempts_exhausted": return "No attempts left. Accept requests again to start over.";
    case "expired": return "The 60 seconds are over. Accept requests again if you still need to connect.";
    default: return "";
  }
}

// Only a connection problem should start an address check. A late check must
// not compete with a newer decision, an access change or a local save error.
export function pairingProblem(why, address = null) {
  switch (why) {
    case "unconfirmed": return { message: "The pairing request was not confirmed. Check Devices before trying again." };
    case "rejected": return { message: "Pairing was declined." };
    case "expired": return { message: PAIR_EXPIRED };
    case "access_changed": return { message: PAIR_ACCESS_CHANGED };
    case "gagal_simpan": return { message: PAIR_SAVE_FAILED };
    case "target_window_closed":
      return { message: "The other computer isn’t accepting requests. Select Connect a computer there, then try again." };
    case "closed":
      return { message: "The request arrived too late. Select Connect a computer on both computers and try again." };
    case "attempts_exhausted":
      return { message: "No attempts left. Select Connect a computer on both computers to start again." };
    case "connection_timeout": {
      const subject = address ? `Connection to ${address}` : "The connection";
      return { message: `${subject} timed out before a code appeared. Select Connect a computer on the other computer and try again.`, diagnose: true };
    }
    case "failed":
      if (address) return { message: `Could not pair with ${address}.`, diagnose: true };
  }
  const summary = address ? `Could not pair with ${address}.` : "Pairing did not finish.";
  return { message: `${summary} Check the connection between the computers and try again.` };
}

// Each checkbox names the local decision. The other computer makes its own
// choice. In particular, files_send here needs files_receive there.
export const PERMS = [
  ["control", (n) => `Allow ${n} to control this computer`, "Mouse and keyboard"],
  ["broadcast", (n) => `Allow ${n} to broadcast mouse and keyboard input to this computer`],
  ["clip_read", (n) => `Allow ${n} to read this computer’s clipboard`, "Clipboard"],
  ["clip_write", (n) => `Allow ${n} to write to this computer’s clipboard`],
  ["files_send", (n) => `Allow this computer to send files to ${n}`, "Files"],
  ["files_receive", (n) => `Allow ${n} to send files to this computer`],
];

export const allPerms = (v) => Object.fromEntries(PERMS.map(([k]) => [k, !!v?.[k]]));

// Keep only completed attempt numbers, never the code or device details.
// The workspace can remount either panel without restarting the engine.
function validAttempt(attempt) {
  return Number.isSafeInteger(attempt) && attempt > 0;
}

const FINAL_STATUSES = new Set(["paired", "rejected", "expired", "access_changed", "gagal_simpan",
  "target_window_closed", "connection_timeout", "failed"]);

const retired = (ctx, attempt) => attempt <= (ctx.completedThrough ?? 0) || ctx.completedPairings?.has(attempt);

// Only the native session can supply a code. An incomplete event must not
// open a consent dialog, displace one or mark startup recovery complete.
function validPrompt(event) {
  return typeof event.code === "string" && /^[0-9]{6}$/.test(event.code) &&
    typeof event.fingerprint === "string" && /^[0-9a-f]{64}$/.test(event.fingerprint) &&
    typeof event.name === "string" && typeof event.initiator === "boolean" &&
    (!Object.hasOwn(event, "supports_requests") || typeof event.supports_requests === "boolean");
}

function validReview(request) {
  // Only an explicit null requests manual setup. Omitted options are off.
  // Ignore the entire suggestion on malformed values or unknown options.
  if (request === null) return true;
  if (!request || typeof request !== "object" || Array.isArray(request)) return false;
  return !(request.control && request.shared_pointer) &&
    !(request.clipboard_return && !request.clipboard) && !(request.files_return && !request.files) &&
    Object.entries(request).every(([key, value]) =>
      ["control", "clipboard", "files", "shared_pointer", "clipboard_return", "files_return"].includes(key) && typeof value === "boolean");
}

export function pairingEventActive(ctx, event) {
  if (!validAttempt(event?.attempt) || retired(ctx, event.attempt)) return false;
  if (event.type === "pairing_result") return typeof event.ok === "boolean";
  if (ctx.pairRequests?.request?.early.has(event.attempt) || ctx.pairRequests?.submitted.has(event.attempt)) return false;
  // A queued prompt or review can arrive after its terminal snapshot even
  // when this WebView never saw the original request.
  if (ctx.pairRequests?.workspace) {
    const view = ctx.state.get()?.pairing;
    if ([view?.outgoing_status, view?.incoming_result].some(
      result => result?.attempt === event.attempt && FINAL_STATUSES.has(result.status))) return false;
  }
  if (event.type === "pairing_prompt") return validPrompt(event);
  return event.type === "pairing_review" && validReview(event.request);
}

export function retirePairing(ctx, attempt) {
  if (!validAttempt(attempt) || retired(ctx, attempt)) return;
  ctx.pairRequests?.unseen.delete(attempt);
  clearTimeout(ctx.pairRequests?.submitted.get(attempt)?.timer);
  ctx.pairRequests?.submitted.delete(attempt);
  const completed = ctx.completedPairings ??= new Set();
  completed.add(attempt);
  // Engine attempt numbers increase throughout the lifetime of a workspace.
  // Keep recent out-of-order completions without making older codes valid again.
  if (completed.size > 32) {
    ctx.completedThrough = Math.min(...completed);
    completed.delete(ctx.completedThrough);
  }
}

const NO_COMPARISON = "Could not display the pairing code. Reopen Tetituts and try again.";

export const rejectArgs = attempt => ({ attempt, accept: false, perms: allPerms({}), make_controller: false });

// Hiding a dialog is not proof the engine received the decline. Keep the
// code hidden unless the user explicitly asks to reload a live comparison.
function hideDeclined(ctx, attempt) {
  const group = ctx.pairRequests;
  if (!group?.workspace || !validAttempt(attempt) || retired(ctx, attempt) || group.submitted.has(attempt)) return false;
  const sub = group.listener;
  if (sub?.delivered === attempt) sub.delivered = null;
  if (sub?.read?.attempt === attempt) {
    sub.read = null;
    group.syncRetry();
  }
  if (!sub?.delivered) group.missingComparison(true);
  if (group.unseen.has(attempt)) return false;
  group.unseen.add(attempt);
  if (group.unseen.size > 32) retirePairing(ctx, Math.min(...group.unseen));
  return true;
}

// Only a lost comparison panel sends an automatic decline, at most once.
export function declineUnseen(ctx, attempt) {
  if (!hideDeclined(ctx, attempt)) return;
  ctx.notify?.(NO_COMPARISON);
  try { Promise.resolve(ctx.ipc.invoke("pairing_confirm", rejectArgs(attempt))).catch(() => {}); }
  catch { /* The engine also expires unanswered comparisons. */ }
}

function requireComparison(ctx) {
  if (ctx.canComparePairing?.() === false) throw new Error(NO_COMPARISON);
}

// The engine owns dial and handshake timeouts. A lost terminal event and
// snapshot must not leave Pair disabled forever. Re-read once, then offer
// the same read on each panel without resending the request or a decision.
function dialRecovery(ctx, group) {
  let check = null;
  function render() {
    for (const owner of group.roots.values()) owner.showCheck?.(check);
  }
  async function read(current) {
    if (!current || check !== current || current.reading) return;
    current.reading = true;
    render();
    let available = true;
    try { await ctx.state.refresh(); }
    catch { available = false; }
    if (check !== current) return;
    current.reading = false;
    current.message = available ? "Still waiting for a pairing code." : "Could not check the connection. Try again.";
    render();
  }
  function stop() {
    clearTimeout(check?.timer);
    check = null;
  }
  function sync() {
    if (!group.workspace) return;
    const req = group.request;
    const id = req?.attempt ?? req?.observed ?? group.dial;
    const attempt = validAttempt(id) && !req?.prompt && group.listener?.delivered !== id &&
      !group.submitted.has(id) && !retired(ctx, id) ? id : null;
    if (attempt === (check?.attempt ?? null)) return;
    stop();
    if (attempt) {
      const current = check = { attempt };
      current.timer = setTimeout(() => read(current), 25000);
      current.timer.unref?.();
    }
    render();
  }
  function control(root, owner) {
    const doc = root.ownerDocument;
    const box = element(doc, "div", { "data-pairing-check": "" });
    const text = element(doc, "p", liveStatus);
    const button = element(doc, "button", { type: "button", "data-action": "check-pairing-status" }, "Check pairing status");
    box.append(text, button);
    owner.showCheck = current => {
      const hidden = !current?.message;
      const focused = doc.activeElement === button;
      box.hidden = hidden;
      text.textContent = hidden ? "" : current.reading ? "Checking pairing status…" : current.message;
      button.setAttribute("aria-disabled", String(!!current?.reading));
      button.setAttribute("aria-busy", String(!!current?.reading));
      if (hidden && focused) queueMicrotask(() => {
        if (ctx.pairRequests !== group || root.hidden || !root.contains(box) || !box.hidden ||
            (doc.activeElement !== button && doc.activeElement !== doc.body)) return;
        const heading = Array.from(root.querySelectorAll("h2")).find(h => !h.closest("[hidden]"));
        if (!heading) return;
        heading.setAttribute("tabindex", "-1");
        heading.focus?.();
      });
    };
    owner.showCheck(check);
    button.addEventListener("click", () => {
      if (group.roots.get(root) === owner && !root.hidden && root.contains(button) && !button.closest("[hidden]")) {
        void read(check);
      }
    });
    return box;
  }
  return { control, stop, sync };
}

// All panels and the workspace share one subscription. A dialog decides
// whether to reveal itself only after it accepts a fresh prompt.
function pairingSession(ctx) {
  if (ctx.pairRequests) return ctx.pairRequests;
  const group = ctx.pairRequests = { roots: new Map(), request: null, unseen: new Set(), submitted: new Map() };
  const recovery = dialRecovery(ctx, group);
  function forgetWithdrawal() {
    clearTimeout(group.withdrawn?.timer);
    group.withdrawn = null;
  }
  // A snapshot can withdraw the code just before its result event arrives.
  // Release Pair immediately. Keep only the original panel callback briefly
  // so a delayed result can replace the message for that exact request.
  function withdraw(req, attempt) {
    group.request = null;
    clearTimeout(req.timer);
    forgetWithdrawal();
    refresh();
    if (group.roots.get(req.root) !== req.owner) return;
    const timer = setTimeout(forgetWithdrawal, 5000);
    timer.unref?.();
    group.withdrawn = { attempt, root: req.root, owner: req.owner, onResult: req.onResult, timer };
    req.onResult?.({ ok: false, why: "unconfirmed" });
  }
  function clearPrevious(req) {
    forgetWithdrawal();
    for (const panel of group.roots.values()) {
      if (panel !== req.owner) panel.reset?.(req.endpoint);
    }
  }
  // Opening again resets the pairing window and can interrupt a connection.
  // Both panels must wait for the same transition, even after a redraw.
  function syncWindow(open) {
    if (group.change && group.change.open === open) {
      clearTimeout(group.change.timer);
      group.change = null;
    }
    for (const panel of group.roots.keys()) {
      for (const action of ["pairing-open", "pairing-close"]) {
        const button = panel.querySelector(`[data-action="${action}"]`);
        if (group.change) button?.setAttribute("aria-disabled", "true");
        else button?.removeAttribute("aria-disabled");
      }
    }
  }
  const pending = () => !!(group.request || group.reviewing || group.dial);
  function refresh() {
    recovery.sync();
    for (const panel of group.roots.keys()) {
      for (const b of panel.querySelectorAll('[data-action="pair"]')) {
        if (pending()) {
          b.setAttribute("aria-disabled", "true");
          b.setAttribute("data-tooltip", "Finish the current pairing request first.");
        } else {
          b.removeAttribute("aria-disabled");
          b.removeAttribute("data-tooltip");
        }
      }
    }
  }
  function finish(ev) {
    const req = group.request;
    if (!req || ev?.type !== "pairing_result" || !validAttempt(ev.attempt) || typeof ev.ok !== "boolean") return;
    if (req.attempt == null) {
      // A single outgoing comparison can be active. Its prompt and final
      // result identify it even if the original command never replies.
      if ((req.prompt ?? req.observed) !== ev.attempt) {
        if (!req.early.has(ev.attempt)) req.early.set(ev.attempt, ev);
        return;
      }
      req.attempt = ev.attempt;
    }
    if (ev.attempt !== req.attempt) return;
    group.request = null;
    refresh();
    // Invalidate any check started during this attempt. If Devices already
    // displayed the outcome before pair_with replied, keep that message.
    if (!retired(ctx, ev.attempt)) clearPrevious(req);
    if (group.roots.get(req.root) === req.owner) req.onResult?.(ev);
    return { endpoint: req.endpoint, earlier: req.earlier && !req.prompt, name: req.name };
  }
  function missingComparison(missing) {
    if (!group.workspace || ctx.pairRequests !== group || !!group.missing === missing) return;
    if (group.retryNotice) ctx.dismiss_notice?.(group.retryNotice);
    group.retryNotice = null;
    group.missing = missing;
    for (const panel of group.roots.values()) panel.onWindowChange?.();
  }
  function receive(event) {
    if (ctx.pairRequests !== group || !validAttempt(event?.attempt)) return;
    // The WebView can reload while a receiving window is still open.
    // Keep only the current comparison until the panel modules are ready.
    if (group.loading) {
      if (!pairingEventActive(ctx, event)) return;
      if (event.type === "pairing_prompt") {
        if (event.attempt !== group.prompt?.attempt) {
          // Another prompt can be live at the same time. Discard its
          // buffered data, but leave the engine free to restore it later.
          group.prompt = event;
          group.review = null;
        }
      } else if (event.type === "pairing_review" && group.prompt?.attempt === event.attempt) {
        group.review ??= event;
      } else if (event.type === "pairing_result") {
        retirePairing(ctx, event.attempt);
        if (group.prompt?.attempt === event.attempt) group.prompt = group.review = null;
      }
      return;
    }
    if (event.type === "pairing_result" && typeof event.ok === "boolean" && group.dial === event.attempt) {
      group.dial = null;
      refresh();
    }
    if (event.type === "pairing_result" && typeof event.ok === "boolean" && group.withdrawn?.attempt === event.attempt) {
      const last = group.withdrawn;
      forgetWithdrawal();
      if (group.roots.get(last.root) === last.owner) last.onResult?.(event);
      return;
    }
    const dial = finish(event);
    if (!pairingEventActive(ctx, event)) return;
    if (event.type === "pairing_prompt") {
      if (ctx.canComparePairing?.() === false) {
        missingComparison(true);
        return declineUnseen(ctx, event.attempt);
      }
      // A receiving window can open while we are still dialing out. Its
      // decision owns the main status even if the dial finishes much later.
      if (event.initiator) recovery.sync();
      if (group.workspace && !event.initiator && group.request?.sent && !group.request.prompt) {
        group.request.earlier = true;
      }
      if (!group.listener?.waiting || ctx.state.get()?.pairing?.incoming_review?.attempt !== event.attempt) {
        missingComparison(false);
      }
    }
    if (event.type === "pairing_review" && group.listener?.delivered === event.attempt) missingComparison(false);
    for (const panel of group.roots.values()) panel.onPairing?.(event, dial);
    // Results can arrive while Devices is absent. Keep an early result
    // available until pair_with identifies which request owns it.
    if (event.type === "pairing_result" && !group.request?.early.has(event.attempt)) {
      retirePairing(ctx, event.attempt);
      if (group.missing && !comparison(ctx.state.get()?.pairing)) missingComparison(false);
    }
  }
  // Check once for each live attempt, and once more if the receiver's
  // review arrives without its event. The engine owns the code and deadline.
  // Keep only attempt IDs here. If two requests cross, the older one can be
  // the next active comparison after the first decision.
  function activeAttempts(view) {
    if (!view?.awaiting_decision) return [];
    const incoming = view.incoming_attempt ?? view.incoming_review?.attempt;
    return [incoming, view.outgoing_review?.attempt].filter(validAttempt);
  }
  function comparison(view) {
    if (!view?.awaiting_decision) return null;
    const ids = activeAttempts(view);
    const live = ids.filter(id => !retired(ctx, id) && !group.submitted.has(id));
    const attempt = live.length === 2 && live.includes(view.preferred_attempt)
      ? view.preferred_attempt : Math.max(0, ...live);
    if (!attempt && ids.length) return null;
    const review = attempt > 0 && view.incoming_review?.attempt === attempt;
    return { attempt, review };
  }
  // Results and snapshots use independent listeners. Recover only a
  // comparison or request we actually own. An old result after a reload
  // must never create a notification, start a check or authorize anything.
  function recoverResult(progress, outgoing) {
    const { attempt, status } = progress ?? {};
    if (!validAttempt(attempt) || !FINAL_STATUSES.has(status)) return;
    const withdrawn = outgoing && group.withdrawn?.attempt === attempt;
    if (!withdrawn && retired(ctx, attempt)) return;
    const req = group.request;
    const owns = outgoing && req && (req.attempt ?? req.prompt ?? req.observed) === attempt;
    const shown = group.listener?.delivered === attempt && group.listener.initiator === outgoing;
    if (!withdrawn && !owns && !shown && group.submitted.get(attempt)?.outgoing !== outgoing) return;
    if (shown) group.listener.delivered = null;
    receive({ type: "pairing_result", attempt, ok: status === "paired", why: status, recovered: true });
  }
  function syncStatus(view) {
    if (!view) return;
    const current = view.outgoing_status;
    const active = current?.status === "active" && validAttempt(current.attempt) && !retired(ctx, current.attempt)
      ? current.attempt : null;
    if (active !== group.dial) {
      group.dial = active;
      refresh();
    }
    const req = group.request;
    const observed = active ?? (view.awaiting_decision && view.outgoing_review?.attempt);
    if (validAttempt(observed) && !retired(ctx, observed) && req?.sent && req.attempt == null && !req.prompt) {
      req.observed ??= observed;
      const early = req.early.get(req.observed);
      if (early) receive(early);
    }
    recoverResult(current, true);
    recoverResult(view.incoming_result, false);
    for (const [attempt, decision] of group.submitted) {
      if (decision.overdue) checkDeadline(attempt, decision, view);
    }
  }
  // If the engine still reports a live decision at the deadline, keep it
  // reserved and check again on the next snapshot. A real result wins.
  function checkDeadline(attempt, decision, view) {
    if (!view || view.awaiting_decision || (decision.outgoing && view.outgoing_status?.attempt === attempt &&
        view.outgoing_status.status === "active")) return;
    receive({ type: "pairing_result", attempt, ok: false, why: "unconfirmed" });
  }
  function dismiss(sub, attempt) {
    if (sub.delivered !== attempt) return;
    sub.delivered = null;
    for (const panel of group.roots.values()) panel.onDismiss?.(attempt);
  }
  // Events can beat snapshots. Only withdraw a code after the engine has
  // shown that exact ID and then removed it. A submitted approval is still
  // waiting for a result even after the local decision disappears.
  function reconcile(sub, view) {
    if (!sub || !view) return;
    const ids = activeAttempts(view);
    if (view.awaiting_decision && !ids.length) return; // Older snapshots without IDs.
    for (const id of sub.observed ?? []) {
      if (ids.includes(id) || retired(ctx, id) || group.submitted.has(id)) continue;
      retirePairing(ctx, id);
      dismiss(sub, id);
      const req = group.request;
      if ((req?.attempt ?? req?.prompt ?? req?.observed) === id) withdraw(req, id);
    }
    sub.observed = ids;
  }
  function received(sub, target) {
    return sub.delivered && (!target.attempt || sub.delivered === target.attempt) &&
      !(target.review && sub.waiting);
  }
  function syncButton(retry) {
    const busy = group.listener?.read?.pending;
    const review = retry.hasAttribute("data-review-retry");
    const label = busy ? (review ? "Loading request…" : "Loading pairing code…")
      : (review ? "Reload request" : "Reload pairing code");
    if (retry.textContent !== label) retry.textContent = label;
    for (const key of ["aria-busy", "aria-disabled"]) {
      if (busy) retry.setAttribute(key, "true");
      else retry.removeAttribute(key);
    }
  }
  function syncRetry() {
    for (const [root, owner] of group.roots) {
      // Devices retains its button when a comparison temporarily replaces
      // the window controls. Keep its accessible state current while detached.
      if (owner.retry) syncButton(owner.retry);
      for (const retry of root.querySelectorAll('[data-review-retry]')) syncButton(retry);
    }
  }
  async function restore(state, manual = false) {
    const sub = group.listener;
    if (!group.workspace || group.loading || ctx.pairRequests !== group) return;
    syncStatus(state?.pairing);
    reconcile(sub, state?.pairing);
    const target = comparison(state?.pairing);
    // Reserve Pair across all panels while a code is awaiting a decision,
    // including when a missed prompt leaves the regular controls visible.
    if (group.reviewing !== !!target) {
      group.reviewing = !!target;
      refresh();
    }
    if (!target) {
      if (sub) {
        sub.read = null;
        if (retired(ctx, sub.delivered)) sub.delivered = null;
      }
      syncRetry();
      missingComparison(false);
      return;
    }
    if (ctx.canComparePairing?.() === false || group.notice) return missingComparison(true);
    if (!sub?.active) return;
    if (sub.read && (sub.read.attempt !== target.attempt || sub.read.review !== target.review)) {
      sub.read = null;
      syncRetry();
    }
    if (received(sub, target)) return;
    if (!manual && group.unseen.has(target.attempt)) return missingComparison(true);
    // A newer event may arrive before the snapshot containing it.
    if (target.attempt && sub.delivered > target.attempt && !sub.observed?.includes(sub.delivered) &&
        !retired(ctx, sub.delivered)) return;
    const old = sub.read;
    if (old?.attempt === target.attempt && old.review === target.review && (!manual || old.pending)) return;
    const read = sub.read = { ...target, manual, pending: true };
    syncRetry();
    try {
      await waitForRead(ctx.ipc.invoke("pairing_refresh"), 5000);
    } catch { /* Keep cancellation available if the comparison is unavailable. */ }
    if (group.listener !== sub || sub.read !== read) return;
    read.pending = false;
    syncRetry();
    const current = comparison(ctx.state.get()?.pairing);
    if (!current || received(sub, current)) return;
    // A different dialog would trap focus above the reload and close buttons.
    // Keep its undisposed request in the engine for a subsequent refresh.
    if (sub.delivered && current.attempt && sub.delivered !== current.attempt &&
        (sub.observed?.includes(sub.delivered) || current.attempt > sub.delivered)) {
      dismiss(sub, sub.delivered);
    }
    missingComparison(true);
    if (manual && !(current.review && sub.delivered === current.attempt)) {
      if (group.retryNotice) ctx.dismiss_notice?.(group.retryNotice);
      group.retryNotice = ctx.notify?.("The pairing code is still unavailable. Check the other computer and try again.");
    }
  }
  function subscribe() {
    if (group.listener) return group.listener;
    const sub = group.listener = { active: false };
    try {
      sub.stop = ctx.ipc.listen(ctx.ipc.EVENTS.pairing, event => {
        if (group.listener !== sub) return;
        if (pairingEventActive(ctx, event)) {
          if (event.type === "pairing_prompt") {
            if (group.unseen.has(event.attempt)) {
              if (!sub.read?.manual || (sub.read.attempt && sub.read.attempt !== event.attempt) ||
                  ctx.canComparePairing?.() === false) return;
              group.unseen.delete(event.attempt);
            }
            if (group.request?.sent && event.initiator) group.request.prompt = event.attempt;
            // Either role can arrive last. Never replace the selected prompt
            // with a delayed one, even before the first snapshot has arrived.
            const target = group.workspace && comparison(ctx.state.get()?.pairing);
            if (group.workspace && sub.delivered !== event.attempt) {
              const selected = target?.attempt;
              if (selected && selected !== event.attempt && sub.observed?.includes(event.attempt)) return;
              if (sub.delivered > event.attempt && !retired(ctx, sub.delivered) &&
                  !(selected === event.attempt && sub.observed?.includes(sub.delivered))) return;
            }
          }
          if (event.type === "pairing_prompt" && sub.delivered !== event.attempt) {
            sub.delivered = event.attempt;
            sub.initiator = event.initiator;
            sub.waiting = !event.initiator && event.supports_requests === true;
          } else if (event.type === "pairing_review" && sub.delivered === event.attempt) {
            sub.waiting = false;
          } else if (event.type === "pairing_result" && sub.delivered === event.attempt) {
            sub.delivered = null;
          }
        }
        receive(event);
      }, true);
      sub.ready = Promise.resolve(sub.stop.ready).then(() => {
        if (group.listener !== sub) return false;
        sub.active = true;
        if (group.notice) ctx.dismiss_notice?.(group.notice);
        group.notice = null;
        if (group.workspace) restore(ctx.state.get());
        return true;
      }, () => false);
    } catch {
      sub.ready = Promise.resolve(false);
    }
    return sub;
  }
  async function requireListener() {
    const sub = subscribe();
    if (sub.active) return;
    if (await waitForRead(sub.ready, 5000).catch(() => false)) return;
    if (ctx.pairRequests !== group) return;
    if (group.listener === sub) {
      group.listener = null;
      sub.stop?.();
    }
    throw new Error("Pairing status is unavailable. Try again or reopen Tetituts.");
  }
  function dispose() {
    recovery.stop();
    clearTimeout(group.change?.timer);
    clearTimeout(group.request?.timer);
    forgetWithdrawal();
    for (const { timer } of group.submitted.values()) clearTimeout(timer);
    group.submitted.clear();
    group.change = group.request = group.prompt = group.review = null;
    group.listener?.stop?.();
    group.listener = null;
    group.roots.clear();
    if (ctx.pairRequests === group) delete ctx.pairRequests;
  }
  return Object.assign(group, { recovery, receive, restore, recoverResult, checkDeadline, syncButton, syncRetry, pending, missingComparison, subscribe, requireListener, dispose, refresh, clearPrevious, syncWindow });
}

// Listen before loading the panels. On a transient registration failure
// restore just the listener. Reopening a receiving window would reset it.
export function watchPairing(ctx) {
  const session = pairingSession(ctx);
  session.workspace = session.loading = true;
  const current = () => ctx.pairRequests === session;
  session.requireListener().catch(() => {
    if (current()) return session.requireListener();
  }).catch(() => {
    if (current() && !session.listener?.active) {
      session.notice = ctx.notify?.("Pairing status is unavailable. Reopen Tetituts before comparing codes.", { panel: "devices" });
      if (ctx.state.get()?.pairing?.awaiting_decision) session.missingComparison(true);
    }
  });
  return {
    ready() {
      session.loading = false;
      const { prompt, review } = session;
      session.prompt = session.review = null;
      if (prompt) session.receive(prompt);
      if (review) session.receive(review);
    },
    update: session.restore,
    stop: session.dispose,
  };
}

// Every panel uses the same outgoing pairing slot. The IPC reply only
// assigns an attempt number. Keep the slot until that attempt actually ends.
export function pairingRequests(ctx, root, { onOtherPair, onPairing, onWindowChange, onDismiss, onEarlier } = {}) {
  const group = pairingSession(ctx);
  const { receive, requireListener, refresh, syncWindow, clearPrevious } = group;
  // The shell can reuse a root after unmount. Only this registration
  // may receive callbacks for a request it started or remove its listener.
  const owner = { reset: onOtherPair, onPairing, onWindowChange, onDismiss, onEarlier };
  const mounted = () => group.roots.get(root) === owner;
  group.roots.set(root, owner);
  async function setWindow(open) {
    if (group.change || !mounted()) return;
    const change = group.change = { open };
    syncWindow();
    try {
      // Closing must remain available even if the result listener failed.
      if (open && !group.listener?.active) {
        await requireListener();
        if (group.change !== change) return;
        if (!mounted()) {
          group.change = null;
          syncWindow();
          return;
        }
      }
      if (open) requireComparison(ctx);
      // A lost command reply and a lost state update need the same recovery.
      // The timer only releases the controls. Never open or close on a timer.
      change.timer = setTimeout(() => {
        if (group.change !== change) return;
        group.change = null;
        syncWindow();
        ctx.notify?.("Could not confirm whether this computer accepts requests. Check Connect a computer before trying again.",
          { panel: "connect", label: "Connect a computer" });
      }, 5000);
      change.timer.unref?.();
      await ctx.ipc.invoke(open ? "pairing_open" : "pairing_close");
    } catch (e) {
      if (group.change !== change) return;
      clearTimeout(change.timer);
      group.change = null;
      syncWindow();
      throw e;
    }
  }
  group.subscribe();
  return {
    syncWindow, setWindow,
    recoverDecline: attempt => hideDeclined(ctx, attempt),
    submitted(attempt, outgoing) {
      clearTimeout(group.submitted.get(attempt)?.timer);
      const decision = { outgoing };
      group.submitted.set(attempt, decision);
      if (group.workspace) {
        // Older snapshots may have no final status. Leave time for review
        // and confirmation. A local timeout must never send a decline.
        decision.timer = setTimeout(() => {
          if (group.submitted.get(attempt) !== decision || ctx.pairRequests !== group) return;
          decision.overdue = true;
          group.checkDeadline(attempt, decision, ctx.state.get()?.pairing);
        }, 180000);
        decision.timer.unref?.();
      }
      // A displaced dialog no longer owns focus. If its send fails, allow
      // a manual reload of the live code without interrupting a newer one.
      return displaced => {
        if (ctx.pairRequests !== group || group.submitted.get(attempt) !== decision) return;
        clearTimeout(decision.timer);
        group.submitted.delete(attempt);
        if (displaced) hideDeclined(ctx, attempt);
      };
    },
    retryButton(review = false) {
      const button = element(root.ownerDocument, "button", {
        type: "button", "data-action": "pairing-retry",
      }, review ? "Reload request" : "Reload pairing code");
      if (review) button.setAttribute("data-review-retry", "");
      else owner.retry = button;
      group.syncButton(button);
      button.hidden = true;
      button.addEventListener("click", () => {
        if (!mounted() || root.hidden || button.closest("[hidden]") || !root.contains(button) ||
            group.change || group.listener?.read?.pending) return;
        const state = ctx.state.get();
        if (pairingWindow(ctx, state?.pairing).canRetry) group.restore(state, true);
      });
      return button;
    },
    statusCheck: () => group.recovery.control(root, owner),
    pending: group.pending,
    // A code from another computer moves the user on to that decision. Say
    // there how the earlier request ended, even without an engine event.
    reportEarlier(name, message) {
      for (const panel of group.roots.values()) panel.onEarlier?.(name, message);
    },
    ignores: attempt => !!group.request && group.request.attempt !== attempt,
    refresh,
    async start(endpoint, onSent, onResult, name) {
      if (group.pending() || !mounted()) return;
      const req = group.request = { root, owner, endpoint, name, onResult, early: new Map() };
      refresh();
      try {
        clearPrevious(req);
        await requireListener();
        if (group.request !== req || !mounted()) return;
        if (group.reviewing) throw new Error(PAIR_REVIEW);
        requireComparison(ctx);
        req.sent = true;
        // Release only an unacknowledged dial. A live engine attempt remains
        // reserved until its own terminal status, even if the IPC reply is lost.
        req.timer = setTimeout(() => {
          if (group.request !== req || req.attempt || req.prompt || req.observed) return;
          group.request = null;
          refresh();
          if (mounted()) onResult?.({ ok: false, why: "unconfirmed" }, req.earlier);
        }, 5000);
        req.timer.unref?.();
        let reply;
        try { reply = await ctx.ipc.invoke("pair_with", { endpoint }); }
        catch (error) {
          // The dialog may already have finished or the user may be trying
          // another address. Preserve the authoritative result in both panels.
          if (group.request === req && mounted()) throw error;
          return;
        }
        if (group.request !== req) return;
        if (reply != null && Object.hasOwn(reply, "attempt") && !validAttempt(reply.attempt)) {
          throw new Error("The pairing request was not confirmed. Check Devices and try again.");
        }
        req.attempt = reply?.attempt;
        const result = req.early.get(req.attempt);
        req.early.clear();
        if (result) {
          // Devices withheld unprompted results while the ID was unknown.
          // Deliver just the one that belongs to the command we started.
          receive(result);
        } else {
          if (group.workspace) group.recoverResult(ctx.state.get()?.pairing?.outgoing_status, true);
          if (group.request === req && mounted() && (!req.prompt || req.prompt !== req.attempt)) {
            group.recovery.sync();
            onSent?.(req.earlier);
          }
        }
      } catch (error) {
        if (!req.earlier || req.prompt || group.request !== req || !mounted()) throw error;
        onResult?.({ ok: false, why: "unconfirmed" }, true);
      } finally {
        clearTimeout(req.timer);
        // Command errors and older backends without attempt IDs have no
        // matching result to wait for.
        if (req.attempt == null && group.request === req) {
          group.request = null;
          refresh();
        }
      }
    },
    stop() {
      if (!mounted()) return;
      group.roots.delete(root);
      if (onPairing && group.workspace && ctx.state.get()?.pairing?.awaiting_decision) {
        group.missingComparison(true);
      }
      if (!group.roots.size && !group.workspace) group.dispose();
    },
  };
}

export const pairingChoices = [
  ["control", "Mouse & keyboard"], ["text", "Clipboard"], ["files", "Files"],
  ["shared", "Shared pointer"],
];

/** What the other computer asked for. This never selects anything here. */
export function pairingRequested(d, key) {
  const field = { control: "control", text: "clipboard", files: "files", shared: "shared_pointer" }[key];
  return d.review?.[field] === true && !(key === "shared" && d.unsupportedShared);
}

/** Whether the other computer also asked for the opposite direction. */
export const pairingReturnRequested = (d, key) => d.review?.[{ text: "clipboard_return", files: "files_return" }[key]] === true;

// Classic and shared control are alternatives. Clipboard and files can go
// both ways. A choice always changes exactly the directions it shows.
const directional = (d, key) => key === "text"
  ? (d.initiator ? "clip_read" : "clip_write")
  : (d.initiator ? "files_send" : "files_receive");
const returning = (d, key) => key === "text"
  ? (d.initiator ? "clip_write" : "clip_read")
  : (d.initiator ? "files_receive" : "files_send");

export const pairingBothWays = (d, key) => d.perms[directional(d, key)] && d.perms[returning(d, key)];

export function pairingSelected(d, key) {
  if (key === "none") return !d.mode && !d.make && !Object.values(d.perms).some(Boolean);
  if (key === "control" || key === "shared") return d.mode === key;
  return d.perms[directional(d, key)];
}

export function togglePairingChoice(d, key, controller) {
  if (key === "none") {
    d.perms = allPerms({});
    d.mode = null;
    d.make = false;
  } else if (key === "text" || key === "files") {
    const on = !d.perms[directional(d, key)];
    if (pairingBothWays(d, key)) d.perms[returning(d, key)] = false;
    d.perms[directional(d, key)] = on;
  } else {
    if (d.initiator && d.mode === "shared") d.perms.control = d.reverseControl;
    d.mode = d.mode === key ? null : key;
    d.make = d.initiator && d.mode === "control" && !controller;
    if (!d.initiator) d.perms.control = !!d.mode;
    else if (d.mode === "shared") {
      d.reverseControl = d.perms.control;
      d.perms.control = true;
    }
  }
}

export function togglePairingBothWays(d, key) {
  const on = !pairingBothWays(d, key);
  d.perms[returning(d, key)] = on;
  if (on) d.perms[directional(d, key)] = true;
}

export function editPairingPermission(d, key, value) {
  if (key === "make_controller") {
    if (d.mode === "shared" && value) d.perms.control = d.reverseControl;
    d.make = value;
    if (value || d.mode === "control") d.mode = value ? "control" : null;
  } else {
    d.perms[key] = value;
    if (key === "control") {
      if (!d.initiator) d.mode = value ? (d.review?.shared_pointer && !d.unsupportedShared ? "shared" : "control") : null;
      else if (!value && d.mode === "shared") d.mode = null;
    }
  }
}

// Never send raw local grants, e.g. Broadcast or a reverse grant on its own.
export function pairingRequest(d) {
  return {
    control: d.mode === "control", clipboard: d.perms.clip_read,
    files: d.perms.files_send, shared_pointer: d.mode === "shared",
    clipboard_return: pairingBothWays(d, "text"), files_return: pairingBothWays(d, "files"),
  };
}

export function reviewPairingRequest(d, request, sharedSupported) {
  d.waiting = false;
  if (!request) return; // A bare Confirm asks for manual setup.
  const shared = request.shared_pointer === true;
  d.review = request;
  d.unsupportedShared = shared && !sharedSupported;
  // A repeat pairing starts from this device's saved grants, even when the
  // other computer forgot us. A new request is only a point of comparison.
  if (d.existing || d.accessChanged) {
    if (shared && sharedSupported && d.perms.control) d.mode = "shared";
    return;
  }
  d.mode = null;
  d.perms = allPerms({});
}

// These labels describe the receiver's perspective. Include every grant
// and Broadcast even though it cannot be requested by the initiator.
export function pairingComparison(d) {
  const r = d.review;
  const s = d.saved;
  const list = items => items.filter(Boolean).join(" · ");
  return {
    requested: list([r.control && "Mouse & keyboard", r.shared_pointer && "Shared pointer",
      r.clipboard && "Receive clipboard text", r.clipboard_return && "Share clipboard",
      r.files && "Receive files", r.files_return && "Send files"]) || "No access",
    saved: list([s.control && "Mouse & keyboard", s.broadcast && "Receive broadcasts",
      s.clip_write && "Receive clipboard text", s.clip_read && "Share clipboard",
      s.files_receive && "Receive files", s.files_send && "Send files"]) || "No access",
  };
}

// Keep the full disclosure outside the expandable checkboxes. A preset must
// never obscure a grant, even if the user edits and collapses the details.
export function pairingSummary(d) {
  const who = d.name || "the other computer";
  if (d.loading) return "Checking saved access before pairing…";
  if (d.waiting) return `Waiting for ${who} to choose what to share. You’ll have up to 2 minutes to review the request when it arrives.`;
  const lines = PERMS.filter(([key]) => d.perms[key]).map(([, label]) => label(who) + ".");
  if (d.perms.broadcast && !d.perms.control) lines.push(BROADCAST_NEEDS_CONTROL);
  if (d.mode === "control" && d.initiator) {
    lines.push(`Use this keyboard and mouse to control ${who} if it allows control.`);
  }
  if (d.make) lines.push("Enable “Control other computers” for this computer. This also applies to other paired computers that allow control.");
  if (d.mode === "shared") lines.push("Allow control on both computers and turn on shared pointer in Settings on each one.");
  if (!lines.length) lines.push(d.sent ? "Pairing without access. You can change access in Devices later." : "Nothing is selected.");
  if (d.existing) lines.push("Pairing again replaces the access saved for that computer with these choices.");
  return lines.join("\n");
}

export function pairingDecision(event, state, saving = false) {
  const fingerprint = String(event.fingerprint ?? "");
  const loading = saving || !Array.isArray(state?.peers);
  // The engine supplies the full peer fingerprint in lowercase hex. A name or
  // abbreviated ID is never enough to inherit permissions.
  const known = /^[0-9a-f]{64}$/.test(fingerprint) && state?.peers?.find(p => p.id === fingerprint);
  const saved = known ? allPerms(known.my_perms) : null;
  const coordinated = event.supports_requests === true;
  return {
    attempt: event.attempt, name: String(event.name ?? ""), code: String(event.code ?? ""),
    initiator: !!event.initiator, fingerprint, existing: !!known,
    perms: allPerms(saved), saved, make: false,
    mode: !event.initiator && known?.my_perms?.control ? "control" : null,
    coordinated,
    loading: loading ? event : null,
    waiting: loading || (coordinated && !event.initiator),
  };
}

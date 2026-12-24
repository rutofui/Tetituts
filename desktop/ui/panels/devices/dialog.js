import { liveError, liveStatus } from "../../lib/dom.js";
import { isComposingKey, isSinglePress } from "../../lib/keyboard.js";
import {
  PAIR_ACCESS_CHANGED, PERMS, allPerms, editPairingPermission,
  pairingChoices, pairingComparison, pairingDecision, pairingEventActive, pairingProblem, pairingRequest, pairingSelected,
  pairingSummary, pairingWindow, retirePairing, reviewPairingRequest, togglePairingChoice, declineUnseen, rejectArgs,
} from "../../lib/pairing.js";
import { sessionOs } from "../../lib/support.js";

const HOLD_MS = 1000; // Cegah klik untuk kode lama menyetujui kode baru.

export function createPairingDialog(root, ctx, view, {
  heading, pairing, getState, isDead, permissionsPending, onResult, say, sayError, commandError,
}) {
  const doc = root.ownerDocument;
  const { el, btn, check, attached, usable, focusKey, restoreFocus } = view;
  const dlgSlot = el("div", { "data-slot": "dialog" });
  let dlg = null;
  let pendingAnswer = null;
  let pendingGoal = null;
  let reviewTimer = null;
  // The engine can still be completing an approval when a different peer
  // opens a comparison. Keep its outcome separate from the new decision.
  const earlier = el("p", { class: "dev-status", "data-earlier-pairing": "", ...liveStatus });
  earlier.hidden = true;
  const displaced = new Map();
  function showEarlier(text) {
    if (text != null) earlier.textContent = text;
    earlier.hidden = !!dlg || !earlier.textContent;
    if (dlg?.earlier) {
      dlg.earlier.hidden = !earlier.textContent;
      dlg.earlier.textContent = earlier.textContent;
    }
  }
  function reportEarlier(name, message) {
    const text = `Earlier pairing${name ? " with " + name : " request"} · ${message}`;
    showEarlier(text);
    if (root.hidden) ctx.notify?.(text, { panel: "devices" });
  }
  function finishEarlier(attempt, message) {
    const decision = displaced.get(attempt);
    if (!decision) return;
    displaced.delete(attempt);
    reportEarlier(decision.goal.name, message);
  }

  function stopReviewTimer() {
    clearInterval(reviewTimer);
    reviewTimer = null;
  }

  // The engine owns expiry. An older snapshot, the 60-second admission
  // window, and the time spent waiting for a request are all independent.
  function updateReviewTimer() {
    const d = dlg;
    if (!d?.timer) return stopReviewTimer();
    const pv = getState()?.pairing;
    const review = d.initiator ? pv?.outgoing_review : pv?.incoming_review;
    // If the prompt arrived without its permission event, the modal
    // must offer its own recovery action inside the keyboard focus trap.
    if (d.retry && d.waiting && !d.loading) {
      const retry = review?.attempt === d.attempt && pairingWindow(ctx, pv).canRetry;
      if (d.retry.hidden === retry) {
        d.retry.hidden = !retry;
        d.summary.textContent = retry ? "The access request couldn’t be loaded. Reload it or decline pairing." : pairingSummary(d);
      }
    }
    if ((d.waiting && (!d.retry || d.retry.hidden)) || d.sent ||
        review?.attempt !== d.attempt || !Number.isFinite(review?.until)) {
      d.timer.hidden = true;
      return stopReviewTimer();
    }
    const seconds = Math.ceil((review.until - Date.now()) / 1000);
    const text = seconds > 0
      ? `Time to decide · ${Math.floor(seconds / 60)}:${String(seconds % 60).padStart(2, "0")}`
      : "Waiting for pairing status…";
    if (d.timer.textContent !== text) d.timer.textContent = text;
    d.timer.hidden = false;
    if (seconds <= 0) return stopReviewTimer();
    if (reviewTimer == null) {
      reviewTimer = setInterval(updateReviewTimer, 1000);
      reviewTimer.unref?.();
    }
  }

  function closeDialog() {
    stopReviewTimer();
    if (dlg?.holdTimer) { clearTimeout(dlg.holdTimer); dlg.holdTimer = null; }
    const restore = dlg;
    dlg = null;
    showEarlier();
    dlgSlot.replaceChildren();
    if (restore && !isDead() && !root.hidden) {
      const trigger = usable(restore.trigger);
      if (trigger && (attached(trigger) || trigger.isConnected)) trigger.focus?.();
      else if (!restoreFocus(restore.focus)) heading.focus?.();
    }
  }
  function updateChoices(d) {
    if (d.sharedLabel) {
      const selected = d.mode === "shared";
      d.sharedLabel.textContent = selected
        ? "Shared pointer selected" : "Shared pointer";
      // While waiting, only keep the shared option in the tab order if it
      // explains the submitted choice. Restore it on a failed confirmation.
      d.alternate.hidden = !!d.sent && !selected;
      if (selected) d.alternate.setAttribute("open", "");
    }
    for (const option of d.box.querySelectorAll("[data-preset]")) {
      option.setAttribute("aria-pressed", String(pairingSelected(d, option.getAttribute("data-preset"))));
      option.disabled = !!d.sent || d.waiting;
    }
    for (const input of d.box.querySelectorAll("[data-dperm]")) {
      input.disabled = !!d.sent || d.waiting;
      if (input.disabled) input.setAttribute("disabled", "");
      else input.removeAttribute("disabled");
      const key = input.getAttribute("data-dperm");
      input.checked = key === "make_controller" ? d.make : d.perms[key];
      if (input.checked) input.setAttribute("checked", "");
      else input.removeAttribute("checked");
    }
    d.summary.textContent = pairingSummary(d);
    const accept = d.acts.querySelector('[data-action="pair-accept"]');
    if (accept) accept.textContent = acceptLabel(d);
  }
  function acceptLabel(d) {
    if (d.loading) return "Checking devices…";
    if (d.waiting) return "Waiting for request…";
    if (pairingSelected(d, "none")) return "Codes match · Pair only";
    return d.review ? "Codes match · Allow and pair" : "Codes match · Pair";
  }
  function renderActs(d) {
    updateChoices(d);
    const kids = [];
    const a = btn("pair-accept", acceptLabel(d), () => d === dlg && attached(a) && answer(true), { "aria-describedby": "dev-pair-summary" });
    const r = btn("pair-reject", "Decline", () => d === dlg && attached(r) && answer(false));
    if (d.waiting) a.disabled = true;
    for (const b of [a, r]) if (d.sent) { b.disabled = true; b.setAttribute("disabled", ""); }
    if (d.hold) a.setAttribute("aria-disabled", "true"); // bukan disabled: fokus tidak boleh jatuh ke body
    kids.push(a);
    if (d.waiting && !d.loading) {
      d.retry = pairing.retryButton(true);
      d.retry.setAttribute("aria-describedby", "dev-pair-summary");
      kids.push(d.retry);
    }
    // Shift+Tab from the dialog always reaches Decline before any other action.
    kids.push(r);
    if (d.sent) {
      const close = btn("pair-close", "Close", () => {
        if (d === dlg && d.sent && attached(close)) closeDialog();
      }, { "aria-describedby": "dev-pair-wait" });
      kids.push(close, el("p", { id: "dev-pair-wait", ...liveStatus },
        `Waiting for ${d.name || "the other device"} to confirm. Closing this dialog keeps pairing in progress. You can change permissions in Devices after pairing.`));
    }
    d.acts.replaceChildren(...kids);
    updateReviewTimer();
    if (d.sent) kids[2].focus?.();
  }
  function renderDialog() {
    if (!dlg) return dlgSlot.replaceChildren();
    const d = dlg;
    const box = el("div", { class: "dev-dialog", role: "dialog", "aria-modal": "true", "aria-labelledby": "dev-dlg-title", "aria-describedby": "dev-pair-code dev-pair-name", tabindex: "-1", "data-attempt": String(d.attempt) });
    const title = el("div", { class: "dev-review-title" });
    d.timer = el("span", { "data-field": "review-time", class: "dev-hint", role: "timer", "aria-live": "off" });
    title.append(el("h3", { id: "dev-dlg-title" }, "Compare pairing codes"), d.timer);
    box.append(title);
    const sas = el("p", { class: "dev-code", id: "dev-pair-code" });
    sas.append(el("span", { class: "sr-only" }, `Pairing code ${Array.from(d.code).join(" ")}`),
      el("span", { "aria-hidden": "true", "data-field": "code" }, d.code));
    box.append(sas);
    box.append(el("p", { id: "dev-pair-name", "data-field": "peer_name" }, `Device name: ${d.name}`));
    box.append(el("p", { class: "dev-hint", "data-field": "name_note" },
      "This device name is unverified. Choose “Codes match” only if both screens show the same code."));
    if (d.changed) {
      box.append(el("p", { class: "dev-hint", ...liveError, "data-field": "changed_note" },
        d.crossed ? "Two requests are open. Check this code and device name on both computers."
          : "A new request replaced the previous one. Check the code and device name again."));
    }
    if (d.accessChanged) {
      box.append(el("p", { class: "dev-hint", ...liveError, "data-field": "access-note" },
        "Saved permissions changed. Check the code and review access again before pairing."));
    }
    const who = d.name || "the other computer";
    const goals = el("div", { class: "dev-goals", role: "group", "aria-labelledby": "dev-goals-title" });
    d.sharedLabel = null;
    d.alternate = null;
    for (const [key, label] of pairingChoices) {
      if (key === "shared" && sessionOs(getState()?.backends, ctx.os) === "linux") continue;
      // For a new receiver show only requested features. On a repeat pairing
      // leave all shortcuts available so existing access can also be removed.
      if (d.review && !d.existing && key !== "none" && !pairingSelected(d, key)) continue;
      const choice = btn("pair-goal", label, () => {
        if (d.sent || d.waiting || d !== dlg) return;
        togglePairingChoice(d, key, getState()?.me?.controller);
        updateChoices(d);
      }, { "data-preset": key });
      if (key !== "shared") {
        goals.append(choice);
        continue;
      }
      // Leave requested access visible for the reviewer. Only collapse the
      // alternative when it is neither requested nor selected.
      d.alternate = el("details", { class: "dev-shared" });
      if (d.review?.shared_pointer || d.mode === "shared") d.alternate.setAttribute("open", "");
      d.sharedLabel = el("summary");
      const description = el("p", { class: "dev-hint", id: "dev-shared-description" },
        "Either computer can move one pointer. This replaces Mouse & keyboard. Allow control in both directions, then turn on Shared pointer in Settings on both computers.");
      choice.setAttribute("aria-describedby", "dev-shared-description");
      d.alternate.append(d.sharedLabel, description, choice);
    }
    if (!d.waiting) {
      const heading = d.review ? `Review access for ${who}` : "What should these computers share?";
      box.append(el("h4", { id: "dev-goals-title" }, heading));
      let hint = "Choose matching features on both computers. You can select more than one.";
      if (d.review && d.existing) {
        const { requested, saved } = pairingComparison(d);
        const comparison = el("div", { class: "dev-pair-compare" });
        for (const [key, title, value] of [["requested", "Requested now", requested], ["saved", "Saved on this computer", saved]]) {
          const column = el("div");
          column.append(el("strong", {}, title), el("p", { "data-field": key }, value));
          comparison.append(column);
        }
        box.append(comparison);
        hint = "Choose which permissions to keep or change. Pair only clears all selections.";
      } else if (d.review) {
        hint = pairingSelected(d, "none")
          ? (d.unsupportedShared ? "You can still pair without granting access." : `${who} requested pairing without access.`)
          : "Turn off any requested features you don’t want to allow.";
      } else if (d.coordinated && d.initiator) {
        hint = `Choose Mouse & keyboard to control ${who}. Clipboard and Files share from this computer to ${who}.`;
      }
      box.append(el("p", { class: "dev-hint", "data-role": "pair-hint" }, hint), goals);
      if (d.alternate) box.append(d.alternate);
      if (d.unsupportedShared) box.append(el("p", { ...liveError },
        "Shared pointer isn’t supported on this computer."));
    }
    d.summary = el("p", { id: "dev-pair-summary", ...liveStatus });
    const customize = el("details", { "data-field": "customize" });
    customize.append(el("summary", {}, "Customize permissions"));
    const fs = el("fieldset", {});
    fs.append(el("legend", {}, `Permissions for ${who}`));
    if (d.coordinated && d.initiator) fs.append(el("p", { class: "dev-hint" },
      "Extra permissions apply here only. For the reverse direction, review access on the other computer too."));
    const edit = (key, value) => {
      if (d.sent || d.waiting || d !== dlg) return;
      editPairingPermission(d, key, value);
      updateChoices(d);
    };
    if (d.initiator) {
      fs.append(check("Enable “Control other devices” on this computer", d.make, v => edit("make_controller", v), { "data-dperm": "make_controller" }));
      fs.append(el("p", { class: "dev-hint", "data-field": "controller_note" },
        "The controller can read the data it forwards, including keystrokes, clipboard contents, and files." +
        (getState()?.me?.controller ? " This setting is already on. Leaving this unchecked won’t turn it off." : "")));
    }
    for (const [k, label, group] of PERMS) {
      if (group) fs.append(el("h4", {}, group));
      fs.append(check(label(who), d.perms[k], v => edit(k, v), { "data-dperm": k }));
    }
    customize.append(fs);
    if (!d.waiting) box.append(customize);
    // Rincian teknis di balik satu ringkasan: keputusan utama tetap kode + izin.
    const det = el("details", { "data-field": "fingerprint_box" });
    det.append(el("summary", {}, "Security details"));
    det.append(el("p", {}, "Device fingerprint:"), el("code", { "data-field": "fingerprint" }, d.fingerprint));
    det.append(el("p", { class: "dev-hint", "data-field": "stale_note" },
      d.coordinated
        ? "Each computer has up to 120 seconds to decide. The review period starts when the request arrives. Declining ends this attempt on both computers."
        : "This dialog may stay open for up to 120 seconds after the other device declines. Choosing “Codes match” after a decline has no effect."));
    box.append(det, d.summary);
    d.box = box;
    d.acts = el("div", { class: "dev-actions" });
    d.error = el("p", { ...liveError, class: "dev-error", "data-pair-error": "" });
    d.earlier = el("p", { class: "dev-hint", "data-earlier-pairing": "", ...liveStatus });
    showEarlier();
    box.append(d.error, d.acts, d.earlier);
    renderActs(d);
    const backdrop = d.backdrop = el("div", { class: "dev-backdrop" });
    backdrop.addEventListener("pointerdown", (e) => { e.preventDefault?.(); d.box?.focus?.(); });
    backdrop.addEventListener("click", () => { d.box?.focus?.(); });
    dlgSlot.replaceChildren(backdrop, box);
    // Fokus awal pada dialog mencegah Enter menyetujui kode sebelum diperiksa.
    box.focus?.();
  }
  async function answer(accept) {
    const d = dlg;
    if (!d || d.sent || (accept && (d.hold || d.waiting))) return;
    const args = accept
      ? { attempt: d.attempt, accept: true, perms: allPerms(d.perms), make_controller: d.initiator ? !!d.make : false }
      : rejectArgs(d.attempt);
    if (accept && d.saved) args.before = allPerms(d.saved);
    if (accept && d.initiator && d.coordinated) args.request = pairingRequest(d);
    // Menolak adalah keputusan lokal: dialog selalu menutup, pengiriman best-effort.
    const sendFailed = accept ? pairing.submitted(d.attempt, d.initiator) : null;
    pendingAnswer = args;
    pendingGoal = accept ? {
      name: d.name || "the other computer", comparedPeer: d.fingerprint, outgoing: d.initiator && (d.mode === "control" || d.make),
      shared: d.mode === "shared", request: args.request,
    } : null;
    if (accept) { d.error.textContent = ""; d.sent = args; renderActs(d); } else closeDialog();
    // A lost reply must not strand an invisible code. Offer an explicit
    // reload or close, without resending a decision or reopening the dialog.
    const timer = !accept && ctx.pairRequests?.workspace && setTimeout(() => {
      if (isDead() || pendingAnswer !== args) return;
      pendingAnswer = null;
      if (pairing.recoverDecline(d.attempt)) sayError("Couldn’t confirm the decline. Check whether pairing is still open.");
    }, 5000);
    timer?.unref?.();
    try {
      await ctx.ipc.invoke("pairing_confirm", args);
      if (!isDead() && pendingAnswer === args) say(accept ? "Waiting for the other device to confirm…" : "Pairing declined.");
    } catch (e) {
      const superseded = isDead() || pendingAnswer !== args;
      sendFailed?.(superseded);
      if (superseded) {
        if (!isDead() && accept) finishEarlier(d.attempt, "Could not confirm the decision. Check Devices before trying again.");
        return;
      }
      pendingAnswer = null;
      pendingGoal = null;
      if (accept && e?.code === "settings_conflict") {
        // The engine retired this exact attempt. Never restore its choices
        // if the result event was lost or arrives after the command reply.
        retirePairing(ctx, d.attempt);
        if (dlg === d) closeDialog();
        sayError("Saved permissions changed. Pair again to review the current access.");
        return;
      }
      const message = commandError(e);
      if (!accept) {
        if (pairing.recoverDecline(d.attempt)) return sayError("Couldn’t confirm the decline. Check whether pairing is still open.");
        return sayError(message);
      }
      // Close can precede a failed IPC reply. Restore the original dialog,
      // including deselected suggestions, without submitting a second time.
      if (!dlg) {
        dlg = d;
        if (root.hidden) ctx.show("devices");
        dlgSlot.replaceChildren(d.backdrop, d.box);
      }
      d.sent = null;
      renderActs(d);
      say(message);
      d.error.textContent = message;
      d.box.focus?.();
    } finally {
      clearTimeout(timer);
    }
  }
  function focusables(n, out = []) {
    for (const c of Array.from(n.children)) {
      if (c.hidden || (n.tagName === "DETAILS" && !n.hasAttribute("open") && c.tagName !== "SUMMARY")) continue;
      if (["BUTTON", "INPUT", "SUMMARY"].includes(c.tagName) && !c.disabled && !c.hasAttribute("disabled")) out.push(c);
      focusables(c, out);
    }
    return out;
  }
  const within = (n, box) => {
    for (; n; n = n.parentNode ?? n.parent) if (n === box) return true;
    return false;
  };
  function onKey(e) {
    const d = dlg;
    if (isDead() || !d || root.hidden || !within(doc.activeElement, d.box)) return;
    if (isSinglePress(e, "Escape")) {
      e.preventDefault?.();
      if (d.sent) closeDialog(); else answer(false);
    } else if (e.key === "Tab" && !e.defaultPrevented && !isComposingKey(e)) {
      const list = focusables(d.box);
      const first = list[0] ?? d.box, last = list[list.length - 1] ?? d.box;
      const a = doc.activeElement;
      if (e.shiftKey ? a === first || a === d.box : a === last) {
        e.preventDefault?.();
        (e.shiftKey ? last : first).focus?.();
      }
    }
  }

  function holdApproval(d) {
    clearTimeout(d.holdTimer);
    d.hold = true;
    d.holdTimer = setTimeout(() => {
      d.holdTimer = null;
      if (isDead() || dlg !== d || !d.hold) return;
      d.hold = false;
      d.acts?.querySelector('[data-action="pair-accept"]')?.removeAttribute("aria-disabled");
    }, HOLD_MS);
    d.holdTimer?.unref?.();
  }

  // A prompt can arrive before a save is acknowledged or before the next
  // snapshot. Keep deliberate choices through heartbeats, but never inherit
  // a superseded grant, even if the code and fingerprint are still the same.
  function resolvePairing() {
    const d = dlg;
    if (!d) return;
    updateReviewTimer();
    if (d.sent) return;
    const state = getState();
    const waiting = !Array.isArray(state?.peers) || permissionsPending(d.fingerprint);
    if (d.loading) {
      if (waiting) return;
      Object.assign(d, pairingDecision(d.prompt, state));
    } else {
      const peer = state?.peers?.find(p => p.id === d.fingerprint);
      if (!waiting && !!peer === d.existing &&
          (!peer || PERMS.every(([key]) => !!peer.my_perms?.[key] === d.saved[key]))) return;
      // Replace the decision object too, so detached controls cannot respond.
      clearTimeout(d.holdTimer);
      dlg = {
        trigger: d.trigger, focus: d.focus, prompt: d.prompt, proposal: d.proposal,
        crossed: d.crossed, changed: d.changed, accessChanged: true,
        ...pairingDecision(d.prompt, state, waiting),
      };
    }
    if (!dlg.loading && dlg.waiting && dlg.proposal) {
      reviewPairingRequest(dlg, dlg.proposal.request, sessionOs(state?.backends, ctx.os) !== "linux");
    }
    if (dlg.accessChanged && !dlg.loading) holdApproval(dlg);
    renderDialog();
  }
  function onPairing(ev, dial) {
    if (isDead() || !pairingEventActive(ctx, ev)) return;
    if (ev.type === "pairing_prompt") {
      if (pendingAnswer?.attempt === ev.attempt || dlg?.attempt === ev.attempt) return;
      // Opposite directions can both be live. Discard the previous code,
      // never its unanswered request. A later refresh reads it from the engine.
      const old = dlg;
      if (!old && !pendingAnswer && !displaced.size) showEarlier("");
      const crossed = ctx.pairRequests?.workspace && old && !old.sent && old.initiator !== ev.initiator;
      if (pendingAnswer?.accept && ctx.pairRequests?.workspace) {
        displaced.set(pendingAnswer.attempt, { goal: pendingGoal, perms: pendingAnswer.perms });
        say("");
        showEarlier(`Earlier pairing with ${pendingGoal.name} · Waiting for confirmation…`);
      } else if (!old && pendingAnswer && !pendingAnswer.accept && ctx.pairRequests?.workspace) {
        // The other direction can prompt before this decline is delivered.
        // Leave recovery available, but never send the decline a second time.
        pairing.recoverDecline(pendingAnswer.attempt);
      } else if (!crossed) {
        retirePairing(ctx, old?.attempt ?? pendingAnswer?.attempt);
      }
      pendingAnswer = null;
      pendingGoal = null;
      if (old?.holdTimer) { clearTimeout(old.holdTimer); old.holdTimer = null; }
      if (old && !old.sent && !crossed) {
        try { Promise.resolve(ctx.ipc.invoke("pairing_confirm", rejectArgs(old.attempt))).catch(() => {}); } catch { /* best-effort */ }
      }
      const active = doc.activeElement;
      const trigger = root.contains(active) || active?.matches?.("button,input,select,a[href],summary") ? active : null;
      dlg = {
        prompt: ev, trigger: old ? old.trigger : trigger,
        focus: old ? old.focus : focusKey(),
        ...pairingDecision(ev, getState(), permissionsPending(ev.fingerprint)),
      };
      if (old) {
        dlg.crossed = crossed;
        dlg.changed = true;
        holdApproval(dlg);
      }
      ctx.showPairing?.();
      renderDialog();
    } else if (ev.type === "pairing_review") {
      // Only the first Confirm on this exact waiting link can suggest access.
      // A suggestion never triggers pairing_confirm or changes a saved grant.
      if (!dlg?.waiting || dlg.sent || dlg.proposal || dlg.attempt !== ev.attempt) return;
      dlg.proposal = ev;
      if (dlg.loading) return;
      reviewPairingRequest(dlg, ev.request, sessionOs(getState()?.backends, ctx.os) !== "linux");
      renderDialog();
    } else if (ev.type === "pairing_result") {
      const previous = displaced.get(ev.attempt);
      // The command reply may be the only way to identify this dial.
      // Allow its matching result to be delivered again once the ID is known.
      if (!previous && dlg?.attempt !== ev.attempt && pendingAnswer?.attempt !== ev.attempt &&
          pairing.ignores(ev.attempt)) return;
      const endpoint = dial?.endpoint;
      retirePairing(ctx, ev.attempt);
      if (previous) {
        const result = ev.recovered && ev.ok ? { ...ev, peer: previous.goal.comparedPeer } : ev;
        onResult(result, { attempt: ev.attempt, accept: true, perms: previous.perms }, previous.goal, true);
        finishEarlier(ev.attempt, ev.ok ? "Pairing succeeded." : pairingProblem(ev.why).message);
        return;
      }
      if (dial?.earlier && !ev.ok) {
        reportEarlier(dial.name, pairingProblem(ev.why).message);
        return;
      }
      if ((dlg && dlg.attempt !== ev.attempt) || (pendingAnswer && pendingAnswer.attempt !== ev.attempt)) return;
      // Recovery snapshots deliberately contain no identity. Only the
      // matching, locally approved comparison may supply the follow-up ID.
      const result = ev.recovered && ev.ok && pendingAnswer?.accept && pendingAnswer.attempt === ev.attempt
        ? { ...ev, peer: pendingGoal?.comparedPeer } : ev;
      onResult(result, pendingAnswer, pendingGoal);
      pendingAnswer = null;
      pendingGoal = null;
      if (dlg?.attempt === ev.attempt) closeDialog();
      if (ev.ok) say("Pairing succeeded", endpoint);
      else if (ev.why === "access_changed") say(PAIR_ACCESS_CHANGED, endpoint);
      else {
        const address = endpoint?.type === "ip" ? endpoint.value : null;
        sayError(pairingProblem(ev.why, address).message, { panel: "devices" }, endpoint);
      }
    }
  }

  function dismissComparison(attempt) {
    if (pendingAnswer?.attempt === attempt && !pendingAnswer.accept) pendingAnswer = null;
    if (dlg?.attempt === attempt && !dlg.sent) closeDialog();
  }

  function stopDialog() {
    if (ctx.pairRequests?.workspace) {
      if (dlg && !dlg.sent) declineUnseen(ctx, dlg.attempt);
      else if (pendingAnswer && !pendingAnswer.accept) pairing.recoverDecline(pendingAnswer.attempt);
    }
    displaced.clear();
    closeDialog();
  }

  return { dlgSlot, earlier, reportEarlier, onKey, resolvePairing, onPairing, dismissComparison, stopDialog };
}

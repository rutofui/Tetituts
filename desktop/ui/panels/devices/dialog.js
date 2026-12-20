import {
  PAIR_ACCESS_CHANGED, PAIR_EXPIRED, PAIR_SAVE_FAILED, PERMS, allPerms, editPairingPermission,
  pairingChoices, pairingComparison, pairingDecision, pairingRequest, pairingSelected,
  pairingSummary, reviewPairingRequest, togglePairingChoice,
} from "../../lib/pairing.js";
import { localOs } from "../../lib/support.js";
import { WHY } from "./labels.js";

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

  function closeDialog() {
    if (dlg?.holdTimer) { clearTimeout(dlg.holdTimer); dlg.holdTimer = null; }
    const restore = dlg;
    dlg = null;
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
        ? "Shared pointer selected · Experimental" : "Shared pointer · Experimental";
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
    const a = btn("pair-accept", acceptLabel(d), () => d === dlg && answer(true), { "aria-describedby": "dev-pair-summary" });
    const r = btn("pair-reject", "Decline", () => d === dlg && answer(false));
    if (d.waiting) a.disabled = true;
    for (const b of [a, r]) if (d.sent) { b.disabled = true; b.setAttribute("disabled", ""); }
    if (d.hold) a.setAttribute("aria-disabled", "true"); // bukan disabled: fokus tidak boleh jatuh ke body
    kids.push(a, r);
    if (d.sent) kids.push(btn("pair-close", "Close", closeDialog, { "aria-describedby": "dev-pair-wait" }),
      el("p", { id: "dev-pair-wait", role: "status" },
        `Waiting for ${d.name || "the other device"} to confirm. Closing this dialog keeps pairing in progress. You can change permissions in Devices after pairing.`));
    d.acts.replaceChildren(...kids);
    if (d.sent) kids[2].focus?.();
  }
  function renderDialog() {
    if (!dlg) return dlgSlot.replaceChildren();
    const d = dlg;
    const box = el("div", { class: "dev-dialog", role: "dialog", "aria-modal": "true", "aria-labelledby": "dev-dlg-title", "aria-describedby": "dev-pair-code dev-pair-name", tabindex: "-1", "data-attempt": String(d.attempt) });
    box.append(el("h3", { id: "dev-dlg-title" }, "Compare pairing codes"));
    const sas = el("p", { class: "dev-code", id: "dev-pair-code" });
    sas.append(el("span", { class: "sr-only" }, `Pairing code ${Array.from(d.code).join(" ")}`),
      el("span", { "aria-hidden": "true", "data-field": "code" }, d.code));
    box.append(sas);
    box.append(el("p", { id: "dev-pair-name", "data-field": "peer_name" }, `Device name: ${d.name}`));
    box.append(el("p", { class: "dev-hint", "data-field": "name_note" },
      "This device name is unverified. Choose “Codes match” only if both screens show the same code."));
    if (d.changed) {
      box.append(el("p", { class: "dev-hint", role: "alert", "data-field": "changed_note" },
        "A new request replaced the previous one. Check the code and device name again."));
    }
    const who = d.name || "the other computer";
    const goals = el("div", { class: "dev-goals", role: "group", "aria-labelledby": "dev-goals-title" });
    d.sharedLabel = null;
    d.alternate = null;
    for (const [key, label] of pairingChoices) {
      if (key === "shared" && (ctx.os ?? localOs()) === "linux") continue;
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
        "Either computer can move one pointer. This replaces Mouse & keyboard and requires control in both directions.");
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
      if (d.unsupportedShared) box.append(el("p", { role: "alert" },
        "Shared pointer isn’t supported on this computer."));
    }
    d.summary = el("p", { id: "dev-pair-summary", role: "status" });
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
    d.error = el("p", { role: "alert", class: "dev-error", "data-pair-error": "" });
    box.append(d.error, d.acts);
    renderActs(d);
    const backdrop = d.backdrop = el("div", { class: "dev-backdrop" });
    backdrop.addEventListener("pointerdown", (e) => { e.preventDefault?.(); d.box?.focus?.(); });
    backdrop.addEventListener("click", () => { d.box?.focus?.(); });
    dlgSlot.replaceChildren(backdrop, box);
    // Fokus awal pada dialog mencegah Enter menyetujui kode sebelum diperiksa.
    box.focus?.();
  }
  const rejectArgs = (attempt) => ({ attempt, accept: false, perms: allPerms({}), make_controller: false });
  async function answer(accept) {
    const d = dlg;
    if (!d || d.sent || (accept && (d.hold || d.waiting))) return;
    const args = accept
      ? { attempt: d.attempt, accept: true, perms: allPerms(d.perms), make_controller: d.initiator ? !!d.make : false }
      : rejectArgs(d.attempt);
    if (accept && d.initiator && d.coordinated) args.request = pairingRequest(d);
    // Menolak adalah keputusan lokal: dialog selalu menutup, pengiriman best-effort.
    pendingAnswer = args;
    pendingGoal = accept ? {
      outgoing: d.initiator && (d.mode === "control" || d.make),
      shared: d.mode === "shared", request: args.request,
    } : null;
    if (accept) { d.error.textContent = ""; d.sent = args; renderActs(d); } else closeDialog();
    try {
      await ctx.ipc.invoke("pairing_confirm", args);
      if (!isDead() && pendingAnswer === args) say(accept ? "Waiting for the other device to confirm…" : "Pairing declined.");
    } catch (e) {
      // A final result or a replacement prompt retires this exact submission.
      if (isDead() || pendingAnswer !== args) return;
      pendingAnswer = null;
      pendingGoal = null;
      const message = commandError(e);
      if (!accept) return sayError(message);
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
    if (e.key === "Escape") {
      e.preventDefault?.();
      if (d.sent) closeDialog(); else answer(false);
    } else if (e.key === "Tab") {
      const list = focusables(d.box);
      const first = list[0] ?? d.box, last = list[list.length - 1] ?? d.box;
      const a = doc.activeElement;
      if (e.shiftKey ? a === first || a === d.box : a === last) {
        e.preventDefault?.();
        (e.shiftKey ? last : first).focus?.();
      }
    }
  }

  // A prompt can beat the first snapshot or the last permission change.
  // Resolve the fingerprint before offering a grant, including on re-pair.
  function resolvePairing() {
    const state = getState();
    if (!dlg?.loading || !Array.isArray(state?.peers) || permissionsPending(dlg.fingerprint)) return;
    Object.assign(dlg, pairingDecision(dlg.loading, state));
    if (dlg.waiting && dlg.earlyReview) {
      reviewPairingRequest(dlg, dlg.earlyReview.request, (ctx.os ?? localOs()) !== "linux");
    }
    delete dlg.earlyReview;
    renderDialog();
  }
  function onPairing(ev) {
    if (isDead() || !ev) return;
    if (ev.type === "pairing_prompt") {
      if (pendingAnswer?.attempt === ev.attempt) return;
      pendingAnswer = null;
      pendingGoal = null;
      // Tolak permintaan lama sebelum menampilkan kode pengganti.
      const old = dlg;
      if (old && old.attempt === ev.attempt && old.initiator === !!ev.initiator &&
        old.fingerprint === ev.fingerprint && old.code === ev.code && old.name === ev.name) return;
      if (old?.holdTimer) { clearTimeout(old.holdTimer); old.holdTimer = null; }
      if (old && !old.sent && old.attempt !== ev.attempt) {
        try { Promise.resolve(ctx.ipc.invoke("pairing_confirm", rejectArgs(old.attempt))).catch(() => {}); } catch { /* best-effort */ }
      }
      const active = doc.activeElement;
      const trigger = root.contains(active) || active?.matches?.("button,input,select,a[href],summary") ? active : null;
      dlg = {
        trigger: old ? old.trigger : trigger,
        focus: old ? old.focus : focusKey(),
        ...pairingDecision(ev, getState(), permissionsPending(ev.fingerprint)),
      };
      if (old && old.attempt !== ev.attempt) {
        dlg.changed = dlg.hold = true;
        const d = dlg;
        d.holdTimer = setTimeout(() => {
          d.holdTimer = null;
          if (isDead() || dlg !== d || !d.hold) return;
          d.hold = false;
          d.acts?.querySelector('[data-action="pair-accept"]')?.removeAttribute("aria-disabled");
        }, HOLD_MS);
        d.holdTimer?.unref?.();
      }
      renderDialog();
    } else if (ev.type === "pairing_review") {
      // Only the first Confirm on this exact waiting link can suggest access.
      // A suggestion never triggers pairing_confirm or changes a saved grant.
      if (!dlg?.waiting || dlg.sent || dlg.attempt !== ev.attempt) return;
      if (dlg.loading) {
        dlg.earlyReview ??= ev;
        return;
      }
      reviewPairingRequest(dlg, ev.request, (ctx.os ?? localOs()) !== "linux");
      renderDialog();
    } else if (ev.type === "pairing_result") {
      if (!dlg && !pendingAnswer && pairing.ignores(ev.attempt)) return;
      if ((dlg && dlg.attempt !== ev.attempt) || (pendingAnswer && pendingAnswer.attempt !== ev.attempt)) return;
      onResult(ev, pendingAnswer, pendingGoal);
      pendingAnswer = null;
      pendingGoal = null;
      if (dlg?.attempt === ev.attempt) closeDialog();
      if (ev.ok) say("Pairing succeeded");
      else if (ev.why === "access_changed") say(PAIR_ACCESS_CHANGED);
      else if (ev.why === "gagal_simpan") sayError(PAIR_SAVE_FAILED, { panel: "devices" });
      else sayError(ev.why === "expired" ? PAIR_EXPIRED : `Pairing failed: ${WHY[ev.why] ?? ev.why ?? "unknown reason"}`, { panel: "devices" });
    }
  }

  return { dlgSlot, onKey, resolvePairing, onPairing, closeDialog };
}

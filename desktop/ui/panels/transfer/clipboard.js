import { connectionIssue } from "../../lib/device-label.js";
import { clipboardAccess, clipboardScope, routeName, sharingName } from "../../lib/sharing.js";
import { helpButton } from "../../lib/help.js";
import { errText, setAriaFlag, setText, shout, transferElements } from "./view.js";

export function createClipboardSection(root, ctx, render) {
  const { h, text, btn, title } = transferElements(root.ownerDocument);
  let state = null;
  let dead = false;
  let peerSignature = null;
  // `failure` is the message that reported one. The next message hides its help.
  let clipMsg = "", failure = "";
  const failed = message => failure = message;
  let blockedMsg = "";
  let pausing = null;
  let sendingClip = null;

  const clipScope = text("p", { "data-clip-scope": "" }, "");
  const clipStatus = text("p", { "aria-live": "polite", "data-clip-status": "" }, "");
  const clipRoute = text("p", { "data-clip-route": "" }, "");
  const clipBox = h("div", {});
  const pause = btn("Pause sharing", event => {
    if (event.detail > 1) return;
    if (pausing?.recovery) return checkClipboard();
    return toggleClipboard();
  }, { "data-fk": "c|pause" });
  const clipLive = text("p", { "aria-live": "polite", "data-clip-msg": "" }, "");
  const clipFailure = helpButton(root.ownerDocument, ctx, "clipboard", "clipboard sharing");
  clipFailure.setAttribute("data-fk", "c|help");
  clipFailure.hidden = true;
  const clipAuto = text("p", { class: "clip-auto" }, "New text may sync automatically to multiple computers, wherever your pointer is.");
  const clipHelp = h("details", { class: "clip-help" },
    text("summary", {}, "How sharing works"),
    text("p", {}, "“Send clipboard” requests a single transfer. It cannot recall earlier copies."),
    text("p", {}, "After connecting, granting access or resuming, copy again or choose “Send clipboard” to share existing content. Files need separate file access and may follow the controlled computer."));
  const section = h("section", { class: "panel-group", "aria-labelledby": "tr-clip-judul", "data-clipboard": "" },
    h("div", { class: "transfer-head" }, title("tr-clip-judul", "clipboard", "Clipboard", { tabindex: "-1", "data-clipboard-title": "" }), pause),
    h("div", { class: "clip-summary" }, clipStatus, clipRoute, clipScope, clipLive, clipFailure, clipAuto),
    clipHelp, clipBox);

  function ingest(snapshot) {
    if (state?.clipboard && snapshot?.clipboard && state.clipboard.paused !== snapshot.clipboard.paused) clipMsg = "";
    const wasBlocked = state?.session_blocked;
    state = snapshot;
    if (state?.session_blocked) {
      clearTimeout(sendingClip?.timer);
      sendingClip = null;
      clipMsg = "";
      // The session lock temporarily pauses sharing. It cannot confirm or
      // cancel a saved policy change. Retire any read that crossed the lock.
      if (pausing) {
        clearTimeout(pausing.timer);
        pausing.recovery = unknownStatus(false);
      }
      return;
    }
    const reported = state?.clipboard?.paused;
    // The name or another setting may have changed while this command was
    // pending. Only a revision after this specific write can supersede it.
    // Older desktops return no receipt, so wait for the requested value.
    const applied = pausing?.appliedRev;
    const confirmed = pausing && reported === pausing.on &&
      (applied == null || state.settings_rev >= applied);
    const checked = pausing?.recovery?.afterReply && typeof reported === "boolean" &&
      (pausing.error || (applied != null && state.settings_rev > applied));
    if (pausing && (confirmed || checked)) {
      const request = pausing;
      clearTimeout(request.timer);
      pausing = null;
      ctx.refreshClipboard?.();
      if (reported !== request.on) {
        clipMsg = request.error || (request.on
          ? "Clipboard sharing is still on. Pause sharing before copying sensitive text."
          : "Clipboard sharing is still paused. Try resuming when you’re ready.");
        if (root.hidden) ctx.notify?.(clipMsg, { help: "clipboard" });
      }
    } else if (wasBlocked && pausing?.finished) {
      const request = pausing;
      queueMicrotask(() => readStatus(request));
    }
  }

  function unknownStatus(afterReply) {
    return { afterReply, checking: false, message: "Clipboard status unknown. Check sharing before copying sensitive text." };
  }

  // A command reply does not describe the effective clipboard policy. A
  // missing event must never leave a stale "Paused" label after Resume.
  async function readStatus(request) {
    if (dead || state?.session_blocked || request !== pausing || request.recovery?.checking) return;
    clearTimeout(request.timer);
    const afterReply = !!request.finished;
    const check = request.recovery = { afterReply, checking: true, message: "Checking clipboard status… Avoid copying sensitive text." };
    ctx.refreshClipboard?.();
    render();
    let received = false;
    try {
      // Full snapshots, including an event that wins this read, go through ingest.
      await ctx.state.refresh();
      received = true;
    } catch { /* Keep the check available until a snapshot confirms the state. */ }
    if (dead || pausing !== request || request.recovery !== check) return;
    request.recovery = unknownStatus(afterReply);
    // A reply that crossed this read deserves one new read, never a second write.
    if (received && !afterReply && request.finished) return readStatus(request);
    ctx.refreshClipboard?.();
    render();
  }

  function checkClipboard() {
    if (pausing?.recovery) return readStatus(pausing);
  }

  async function toggleClipboard() {
    if (dead || pausing || !state?.clipboard || state.session_blocked) return;
    const on = !state.clipboard.paused;
    const request = pausing = { on };
    ctx.refreshClipboard?.();
    clipMsg = "";
    render();
    request.timer = setTimeout(() => readStatus(request), 5000);
    request.timer.unref?.();
    try {
      const receipt = await ctx.ipc.invoke("clipboard_pause", { on });
      if (Number.isSafeInteger(receipt?.settings_rev) && receipt.settings_rev >= 0) {
        request.appliedRev = receipt.settings_rev;
      }
    } catch (e) {
      if (dead || pausing !== request) return;
      request.error = failed(`Could not ${on ? "pause" : "resume"} sharing. ${errText(e)}`);
    }
    if (dead || pausing !== request) return;
    request.finished = true;
    if (request.error || request.recovery) await readStatus(request);
  }

  async function sendClipboard(peer, session, name, why, sig) {
    if (dead || sig !== peerSignature || sendingClip || pausing) return;
    if (why) {
      clipMsg = "";
      blockedMsg = `Could not send the clipboard to ${name}. ${why}.`;
      shout(clipLive, blockedMsg);
      return;
    }
    const request = sendingClip = {};
    clipMsg = "";
    render();
    const finish = message => {
      if (dead || sendingClip !== request) return;
      clearTimeout(request.timer);
      sendingClip = null;
      if (message) clipMsg = message;
      render();
    };
    request.timer = setTimeout(() => finish(failed(`Sending the clipboard to ${name} was not confirmed. Check the destination before trying again.`)), 8000);
    request.timer.unref?.();
    try {
      await ctx.ipc.invoke("clipboard_send", { peer, ...(session && { session }) });
      finish();
    } catch (e) {
      finish(failed(`Could not send the clipboard to ${name}. ${errText(e)}`));
    }
  }

  function clipboardRow(p, name, local, sig, pendingHint) {
    const access = clipboardAccess(p, state.backends?.caps);
    const unavailable = connectionIssue(p) || (!access.local ? "Clipboard sharing is unavailable on this computer"
      : !access.text && !access.files ? "No compatible clipboard format is available with that computer" : "");
    const info = h("div", { class: "clip-info" });
    const fixes = h("div", { class: "clip-fixes" });
    const fix = (direction, label) => fixes.appendChild(btn(label, () => {
      if (!dead && sig === peerSignature) ctx.show?.("devices", { clipboardFor: p.id, direction });
    }, { class: "sharing-link", "data-fk": `c|fix|${direction}|${p.id}`, "aria-label": `${label} for ${name}` }));
    let outgoing = unavailable;
    if (unavailable) {
      info.appendChild(text("span", {}, unavailable));
      if (!access.connected) fixes.appendChild(btn("Open Devices", () => ctx.show?.("devices", { device: p.id }),
        { class: "sharing-link", "data-fk": `c|open|${p.id}`, "aria-label": `Open Devices for ${name}` }));
    } else {
      if (!p.my_perms?.clip_read) {
        outgoing = `Allow ${name} to read this clipboard`;
        fix("read", "Review read access");
      } else if (!access.outgoing) outgoing = `On ${name}, allow ${local} to write to its clipboard`;
      else if (!access.mesh && state.me?.controller === false) outgoing = "Sending to that computer requires a controller or compatible versions on both computers";
      let incoming = "";
      if (!p.my_perms?.clip_write) {
        incoming = `Allow ${name} to write to this clipboard`;
        fix("write", "Review write access");
      } else if (!access.incoming) incoming = `On ${name}, allow ${local} to read its clipboard`;
      const sendFiles = !p.my_perms?.files_send ? "Allow sending files in Workspace → Devices"
        : !p.their_perms?.files_receive ? `Allow receiving files on ${name}` : "";
      const receiveFiles = !p.my_perms?.files_receive ? "Allow receiving files in Workspace → Devices"
        : !p.their_perms?.files_send ? `Allow sending files on ${name}` : "";
      // The clipboard format stays private until the engine reads it. Block a
      // send only when no permitted format remains in this direction.
      if (!access.text) {
        outgoing ||= sendFiles;
        incoming ||= receiveFiles;
      }
      const allowed = (issue, filesIssue) => issue || (access.files && filesIssue ? "Text only" : "Allowed");
      info.appendChild(h("div", { class: "clip-access" },
        text("span", { "data-allowed": !outgoing }, `Send · ${allowed(outgoing, sendFiles)}`),
        text("span", { "data-allowed": !incoming }, `Receive · ${allowed(incoming, receiveFiles)}`)));
      if (!access.text) info.appendChild(text("span", {}, "Text sharing unavailable. Files need separate access."));
      else if (!access.mesh) info.appendChild(text("span", {}, "Automatic text sharing may require an update on that computer."));
    }
    const busy = state.clipboard?.status === "sending" && state.clipboard.recipient?.device === p.id;
    const why = state.session_blocked ? "Waiting for an active, unlocked desktop" :
      pendingHint || (state.clipboard?.paused ? "Sharing paused" : !state.clipboard ? "Checking status" :
      busy ? "A clipboard send to that computer is already in progress" :
      sendingClip ? "Another clipboard send is in progress" : outgoing);
    if (fixes.children.length) info.appendChild(fixes);
    const label = `Send clipboard to ${name}`;
    const sendClip = btn(label, () => sendClipboard(p.id, p.session, name, why, sig), {
      "data-fk": `c|send|${p.id}`, "aria-disabled": why ? "true" : null,
      ...(why ? { "data-tooltip": why, "aria-label": `${label}, ${why}` } : {}),
    });
    return h("div", { class: "clipboard-peer", "data-clip-peer": p.id },
      h("div", { class: "transfer-head" }, text("strong", {}, name), sendClip), info);
  }

  function draw() {
    const cb = state.clipboard;
    const { automatic, summary } = clipboardScope(state);
    const operation = !cb || cb.paused || state.session_blocked ? "" : ({
      idle: "",
      sending: "Sending clipboard contents…",
      unconfirmed: "Receipt not confirmed. Check the destination clipboard before sending again.",
      timed_out: "Receiving text timed out. Your clipboard is unchanged. Check the connection and copy again on the other computer.",
      receiving: "Preparing clipboard contents. You can still use your local clipboard.",
      applied: "Ready to paste",
      too_large: "Clipboard contents are too large to send",
      failed: "The last copy wasn’t shared. Check access on both computers, then copy again or choose Send clipboard.",
    })[cb.status] ?? "Unknown sharing status";
    const pending = state.session_blocked ? null : pausing;
    const recovery = pending?.recovery;
    const showOperation = recovery ? "" : operation;
    const showScope = showOperation && !pending;
    setText(clipScope, showScope ? summary : "");
    clipScope.hidden = !showScope;
    setText(clipStatus, showOperation || (pending ? "" : summary));
    clipStatus.hidden = !!pending && !showOperation;
    const o = routeName(state, cb?.origin, cb?.recipient), r = routeName(state, cb?.recipient, cb?.origin);
    setText(clipRoute, `${o ? `From: ${o}` : ""}${o && r ? ". " : ""}${r ? `Recipient: ${r}` : ""}`);
    clipRoute.hidden = !showOperation || !(o || r);
    clipAuto.hidden = !!pending || !automatic;
    setText(pause, recovery ? "Check status" : state.session_blocked ? "Sharing paused" : cb?.paused ? "Resume sharing" : "Pause sharing");
    if (recovery) pause.setAttribute("aria-label", "Check status of clipboard sharing");
    else pause.removeAttribute("aria-label");
    const waiting = recovery ? recovery.checking : !!pending;
    setAriaFlag(pause, "aria-busy", waiting);
    setAriaFlag(pause, "aria-disabled", waiting || (!recovery && (!cb || state.session_blocked)));
    const local = sharingName(state, state.me?.id);
    const rows = (state.peers ?? []).map(peer => ({ peer, name: sharingName(state, peer.id) }));
    const pendingHint = !pausing ? "" : recovery?.checking === false
      ? "Clipboard status unknown. Check sharing before sending" : "Checking clipboard status";
    const sig = JSON.stringify([cb?.paused, state.session_blocked, cb?.status === "sending" && cb.recipient?.device,
      pendingHint, !!sendingClip, local, state.me?.controller, state.backends?.caps,
      rows.map(({ peer: p, name }) => [p.id, p.session, name, p.online, p.connecting, p.pending_pair, p.caps, p.my_perms, p.their_perms])]);
    if (sig !== peerSignature) blockedMsg = "";
    setText(clipLive, recovery?.message ?? (pending ? "Waiting for clipboard status…" : blockedMsg || clipMsg));
    clipFailure.hidden = !(recovery || (!pending && !blockedMsg && clipMsg && clipMsg === failure) ||
      (showOperation && ["unconfirmed", "timed_out", "too_large", "failed"].includes(cb.status)));
    if (sig === peerSignature) return;
    peerSignature = sig;
    clipBox.replaceChildren(...rows.map(({ peer, name }) => clipboardRow(peer, name, local, sig, pendingHint)));
  }

  return {
    section,
    ingest,
    draw,
    toggleClipboard,
    checkClipboard,
    recovery: () => pausing?.recovery,
    pending: () => !!pausing,
    unmount() {
      dead = true;
      clearTimeout(pausing?.timer);
      clearTimeout(sendingClip?.timer);
    },
  };
}

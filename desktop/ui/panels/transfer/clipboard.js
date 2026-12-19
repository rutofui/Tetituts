import { clipboardAccess, clipboardScope, routeName, sharingName } from "../../lib/sharing.js";
import { errText, setAriaFlag, setText, shout, transferElements } from "./view.js";

export function createClipboardSection(root, ctx, render) {
  const { h, text, btn, title } = transferElements(root.ownerDocument);
  let state = null;
  let dead = false;
  let peerSignature = null;
  let clipMsg = "";
  let blockedMsg = "";
  let pausing = null;
  let sendingClip = null;

  const clipScope = text("p", { "data-clip-scope": "" }, "");
  const clipStatus = text("p", { "aria-live": "polite", "data-clip-status": "" }, "");
  const clipRoute = text("p", { "data-clip-route": "" }, "");
  const clipBox = h("div", {});
  const pause = btn("Pause sharing", toggleClipboard, { "data-fk": "c|pause" });
  const clipLive = text("p", { "aria-live": "polite", "data-clip-msg": "" }, "");
  const clipAuto = text("p", { class: "clip-auto" }, "New text may sync automatically to multiple devices, wherever your pointer is.");
  const clipHelp = h("details", { class: "clip-help" },
    text("summary", {}, "How sharing works"),
    text("p", {}, "“Send to” requests a single transfer. It cannot recall earlier copies."),
    text("p", {}, "Text already on the clipboard at launch or copied while paused requires an explicit send. Files need separate file permissions and may follow the controlled device."));
  const section = h("section", { class: "panel-group", "aria-labelledby": "tr-clip-judul", "data-clipboard": "" },
    h("div", { class: "transfer-head" }, title("tr-clip-judul", "clipboard", "Clipboard", { tabindex: "-1", "data-clipboard-title": "" }), pause),
    h("div", { class: "clip-summary" }, clipStatus, clipRoute, clipScope, clipLive, clipAuto),
    clipHelp, clipBox);

  function ingest(snapshot) {
    if (state?.clipboard && snapshot?.clipboard && state.clipboard.paused !== snapshot.clipboard.paused) clipMsg = "";
    state = snapshot;
    if (pausing && state?.clipboard?.paused === pausing.on) {
      clearTimeout(pausing.timer);
      pausing = null;
      ctx.refreshClipboard?.();
    }
  }

  async function toggleClipboard() {
    if (dead || pausing || !state?.clipboard) return;
    const on = !state.clipboard.paused;
    const request = pausing = { on };
    ctx.refreshClipboard?.();
    clipMsg = "";
    render();
    const fail = message => {
      if (dead || pausing !== request) return;
      clearTimeout(request.timer);
      pausing = null;
      ctx.refreshClipboard?.();
      clipMsg = message;
      if (root.hidden) ctx.notify?.(clipMsg);
      render();
    };
    // Cover both a stalled IPC request and a missing state update. Only the
    // snapshot can confirm that sharing really paused or resumed.
    request.timer = setTimeout(() => fail("Clipboard status did not change. Check sharing before copying sensitive text."), 5000);
    request.timer.unref?.();
    try {
      await ctx.ipc.invoke("clipboard_pause", { on });
    } catch (e) {
      fail(`Could not ${on ? "pause" : "resume"} sharing. ${errText(e)}`);
    }
  }

  async function sendClipboard(peer, name, why, sig) {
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
    request.timer = setTimeout(() => finish(`Send to ${name} not confirmed. Check the destination before trying again.`), 8000);
    request.timer.unref?.();
    try {
      await ctx.ipc.invoke("clipboard_send", { peer });
      finish();
    } catch (e) {
      finish(`Could not send to ${name}. ${errText(e)}`);
    }
  }

  function clipboardRow(p, name, local, sig) {
    const access = clipboardAccess(p, state.backends?.caps);
    const unavailable = p.pending_pair ? "Finish pairing first" : !p.online ? "Device disconnected"
      : !access.local ? "Clipboard sharing is unavailable on this computer"
      : !access.text && !access.files ? "No compatible clipboard format is available with this device" : "";
    const info = h("div", { class: "clip-info" });
    const fixes = h("div", { class: "clip-fixes" });
    const fix = (direction, label) => fixes.appendChild(btn(label, () => {
      if (!dead && sig === peerSignature) ctx.show?.("devices", { clipboardFor: p.id, direction });
    }, { class: "sharing-link", "data-fk": `c|fix|${direction}|${p.id}`, "aria-label": `${label} for ${name}` }));
    let outgoing = unavailable;
    if (unavailable) {
      info.appendChild(text("span", {}, unavailable));
      if (!access.connected) fixes.appendChild(btn("Open Devices", () => ctx.show?.("devices", { device: p.id }),
        { class: "sharing-link", "data-fk": `c|open|${p.id}`, "aria-label": `Open Devices to connect ${name}` }));
    } else {
      if (!p.my_perms?.clip_read) {
        outgoing = `Allow ${name} to read this clipboard`;
        fix("read", "Review read access");
      } else if (!access.outgoing) outgoing = `On ${name}, allow ${local} to write to its clipboard`;
      else if (!access.mesh && state.me?.controller === false) outgoing = "Sending to this device requires a controller or compatible versions on both computers";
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
      if (!access.text) info.appendChild(text("span", {}, "Text sharing unavailable. Files require separate permissions."));
      else if (!access.mesh) info.appendChild(text("span", {}, "Automatic text sharing may require an update on this device."));
    }
    const why = state.clipboard?.paused ? "Sharing paused" : !state.clipboard ? "Checking status" : outgoing;
    if (fixes.children.length) info.appendChild(fixes);
    const sendClip = btn(`Send to ${name}`, () => sendClipboard(p.id, name, why, sig), {
      "data-fk": `c|send|${p.id}`, "aria-disabled": why || pausing || sendingClip ? "true" : null,
      ...(why ? { "data-tooltip": why, "aria-label": `Send to ${name}, ${why}` } : {}),
    });
    return h("div", { class: "clipboard-peer", "data-clip-peer": p.id },
      h("div", { class: "transfer-head" }, text("strong", {}, name), sendClip), info);
  }

  function draw() {
    const cb = state.clipboard;
    const { kind, summary } = clipboardScope(state);
    const operation = !cb || cb.paused ? "" : ({
      idle: "",
      sending: "Sending clipboard contents…",
      unconfirmed: "Receipt not confirmed. Check the destination clipboard before sending again.",
      receiving: "Preparing clipboard contents. You can still use your local clipboard.",
      applied: "Ready to paste",
      too_large: "Clipboard contents are too large to send",
      failed: "Clipboard sharing failed. Check permissions and compatibility on both devices.",
    })[cb.status] ?? "Unknown sharing status";
    setText(clipScope, operation ? summary : "");
    clipScope.hidden = !operation;
    setText(clipStatus, operation || summary);
    const o = routeName(state, cb?.origin, cb?.recipient), r = routeName(state, cb?.recipient, cb?.origin);
    setText(clipRoute, `${o ? `From: ${o}` : ""}${o && r ? ". " : ""}${r ? `Recipient: ${r}` : ""}`);
    clipRoute.hidden = !operation || !(o || r);
    clipAuto.hidden = kind !== "allowed";
    setText(pause, cb?.paused ? "Resume sharing" : "Pause sharing");
    setAriaFlag(pause, "aria-busy", pausing);
    setAriaFlag(pause, "aria-disabled", !cb || pausing);
    const local = sharingName(state, state.me?.id);
    const rows = (state.peers ?? []).map(peer => ({ peer, name: sharingName(state, peer.id) }));
    const sig = JSON.stringify([cb?.paused, !!pausing, !!sendingClip, local, state.me?.controller, state.backends?.caps,
      rows.map(({ peer: p, name }) => [p.id, name, p.online, p.pending_pair, p.caps, p.my_perms, p.their_perms])]);
    if (sig !== peerSignature) blockedMsg = "";
    setText(clipLive, pausing ? "Waiting for clipboard status…" : blockedMsg || clipMsg);
    if (sig === peerSignature) return;
    peerSignature = sig;
    clipBox.replaceChildren(...rows.map(({ peer, name }) => clipboardRow(peer, name, local, sig)));
  }

  return {
    section,
    ingest,
    draw,
    toggleClipboard,
    pending: () => !!pausing,
    unmount() {
      dead = true;
      clearTimeout(pausing?.timer);
      clearTimeout(sendingClip?.timer);
    },
  };
}

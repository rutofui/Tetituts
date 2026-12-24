// Kode `why` dari src/transfer_mgr.rs (reject_text, cancel_text, dan literal Failed{why}).
const WHY = {
  relay_broken: "lost the connection through the controller. Send the files again to restart the transfer",
  peer_gone: "lost the connection to the device",
  peer_cancelled: "canceled by the other device",
  peer_revoked: "the other device revoked permission or trust",
  revoked: "permission or trust was revoked",
  peer_timeout: "the transfer timed out on the other computer. Check what was saved before sending again",
  peer_error: "the other computer reported an error. Check Sharing on the other computer for details",
  peer_unavailable: "device unavailable",
  verify_failed: "file verification failed",
  source_changed: "the source files changed during transfer. Check the latest files and send them again",
  manifest_changed: "the file list changed before the transfer resumed",
  nothing_to_send: "there are no files to send",
  file_too_large: "the file is too large",
  expired: "the transfer timed out. Check what was saved before sending again",
  setup_timeout: "the destination folder took too long to prepare. Check the folder and available space, then send the files again",
  conflict_timeout: "the time to resolve file names expired",
  no_answer: "Offer expired before confirmation arrived. Check Sharing on both computers before sending again.",
  offer_not_sent: "the file offer could not be sent. Check the connection and try again",
  declined: "the recipient declined the offer",
  no_permission: "permission to send files is required",
  busy: "the target device is busy",
  no_space: "insufficient disk space on the receiving computer. Free up space there and check what was saved before sending again",
  invalid_manifest: "the file list is invalid",
  unsupported: "the target device does not support this transfer",
  unsafe_volume: "the destination volume cannot safely save the files",
  bad_resume: "the transfer could not resume",
  io: "an error occurred while reading or writing files",
};
// Kode tak dikenal tidak ditampilkan mentah (KEWAJIBAN WS-31: why selalu kode dari tabel ini).
const whyText = (w) => (typeof w === "string" && Object.hasOwn(WHY, w) ? WHY[w] : "unknown reason");

function savedCount(entries, total) {
  const saved = entries.filter(e => e.outcome?.type === "published").length;
  return `Saved ${saved} of ${total} item${total === 1 ? "" : "s"}.`;
}

function phaseText(t, answering) {
  const st = t.state ?? {};
  if (st.type === "declined" || (st.type === "failed" && st.why === "declined")) {
    return t.direction === "receive" ? "You declined this offer." : "The recipient declined the offer.";
  }
  switch (st.type) {
    case "queued": return "Queued. Waiting for a transfer slot.";
    case "preparing": return "Preparing files to send…";
    case "offered":
      if (answering) return "Waiting for confirmation";
      return t.direction === "receive" ? "Accept this transfer?" : "Waiting for the recipient";
    case "accepted": return t.destination_progress
      ? "Offer accepted. Preparing the destination folder…" : "Offer accepted. Preparing transfer…";
    case "running": return "In progress";
    case "suspended": return "Disconnected. Keep both apps open to resume when they reconnect.";
    case "verified": return t.direction === "receive"
      ? "Verified. Saving files…" : "Verified. Waiting for the recipient to finish saving.";
    case "conflict": return "Some names already exist in the destination folder. Choose an action for each one.";
    case "done": return savedCount(st.entries ?? [], st.entries?.length ?? 0);
    case "failed": {
      if (st.why === "no_answer") {
        // The sender's timer can win while an older peer stages an accepted offer.
        return t.direction === "receive"
          ? "Offer expired. Ask the sender to send the files again."
          : WHY.no_answer;
      }
      const reason = `Failed: ${whyText(st.why)}`;
      return t.relay === true && !["relay_broken", "source_changed", "no_space", "expired", "peer_timeout", "setup_timeout"].includes(st.why)
        ? reason + ". Send the files again to restart the transfer through the controller" : reason;
    }
    case "cancelled": return "Canceled";
    default: return "Unknown status";
  }
}

// Only a receiver can have published part of a batch before its final result.
export function transferStatus(t, answering) {
  const st = t.state ?? {};
  const partial = t.direction === "receive" && ["conflict", "cancelled", "failed"].includes(st.type) ? t.partial : null;
  let status = phaseText(t, answering);
  if (partial?.entries?.length) {
    const left = partial.total - partial.entries.length;
    const remaining = `${left} remaining item${left === 1 ? "" : "s"}`;
    if (st.type === "cancelled") status = left > 0 ? `Canceled the transfer of ${remaining}.` : "Cancellation arrived after saving finished.";
    else if (st.why === "conflict_timeout") status = `Time expired before ${remaining} could be saved.`;
    else if (st.why === "no_space" && left > 0) {
      const unsaved = left === 1 ? "the remaining item" : `the remaining ${left} items`;
      status = `Free up disk space, then resend ${unsaved}.`;
    }
    status = `${savedCount(partial.entries, partial.total)} ${status}`;
  }
  let entries = st.type === "done" ? st.entries ?? [] : partial?.entries;
  if (st.type !== "conflict" && partial?.unfinished?.length) {
    // Only the receiver has this local summary. Keep unfinished names out
    // of saved-file actions, even if a different item was saved under one.
    entries = [...(entries ?? []), ...partial.unfinished.map(entry => ({ entry, outcome: { type: "unfinished" } }))];
  }
  return { status, entries };
}

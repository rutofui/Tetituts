// Kode `why` dari src/transfer_mgr.rs (reject_text, cancel_text, dan literal Failed{why}).
const WHY = {
  relay_broken: "lost the connection through the controller. Send the files again to restart the transfer",
  peer_gone: "lost the connection to the device",
  peer_cancelled: "canceled by the other device",
  peer_revoked: "the other device revoked permission or trust",
  revoked: "permission or trust was revoked",
  peer_timeout: "the other device did not respond",
  peer_error: "an error occurred on the other device",
  peer_unavailable: "device unavailable",
  verify_failed: "file verification failed",
  source_changed: "the source files changed during transfer",
  manifest_changed: "the file list changed before the transfer resumed",
  nothing_to_send: "there are no files to send",
  file_too_large: "the file is too large",
  expired: "the offer expired",
  conflict_timeout: "the time to resolve file names expired",
  no_answer: "the recipient did not respond",
  offer_not_sent: "the file offer could not be sent. Check the connection and try again",
  declined: "the recipient declined the offer",
  no_permission: "permission to send files is required",
  busy: "the target device is busy",
  no_space: "insufficient disk space",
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
  switch (st.type) {
    case "queued": return "Queued. Waiting for a transfer slot.";
    case "preparing": return "Preparing files to send…";
    case "offered":
      if (answering) return "Waiting for confirmation";
      return t.direction === "receive" ? "Accept this transfer?" : "Waiting for the recipient";
    case "accepted": return "Offer accepted. Preparing transfer…";
    case "running": return "In progress";
    case "suspended": return "Disconnected. The transfer will resume.";
    case "verified": return "Verified. Waiting to save.";
    case "conflict": return "Some names already exist in the destination folder. Choose an action for each one.";
    case "done": return savedCount(st.entries ?? [], st.entries?.length ?? 0);
    case "failed": {
      const reason = `Failed: ${whyText(st.why)}`;
      return t.relay === true && st.why !== "relay_broken"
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
    status = `${savedCount(partial.entries, partial.total)} ${status}`;
  }
  return { status, entries: st.type === "done" ? st.entries ?? [] : partial?.entries };
}

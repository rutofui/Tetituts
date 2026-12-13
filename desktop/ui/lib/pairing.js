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

export function pairingChoices(d, sharedPointer) {
  const choices = [
    ["none", "Pair only", {}],
    ["control", "Mouse & keyboard", { control: !d.initiator }],
    ["files", "Files only", d.initiator ? { files_send: true } : { files_receive: true }],
    ["text", "Clipboard", d.initiator ? { clip_read: true } : { clip_write: true }],
  ];
  if (sharedPointer) choices.push(["shared", "Shared pointer", { control: true }]);
  return choices;
}

// Keep the full disclosure outside the expandable checkboxes. A preset must
// never obscure a grant, even if the user edits and collapses the details.
export function pairingSummary(d) {
  const who = d.name || "the other computer";
  const lines = PERMS.filter(([key]) => d.perms[key]).map(([, label]) => label(who) + ".");
  if (d.goal === "control" && d.initiator) {
    lines.push(`Use this keyboard and mouse to control ${who} if it allows control.`);
  }
  if (d.make) lines.push("Enable “Control other devices” for this computer. This also applies to other paired devices that allow control.");
  if (d.goal === "shared") lines.push("Allow control on both computers and turn on shared pointer in Settings on each one.");
  if (!lines.length) lines.push("Pair without granting access. You can change permissions in Devices later.");
  if (d.existing) lines.push("Pairing again replaces this device’s previous permissions with these choices.");
  return lines.join(" ");
}

export function pairingDecision(event, state) {
  const fingerprint = String(event.fingerprint ?? "");
  // The engine supplies the full peer fingerprint in lowercase hex. A name or
  // abbreviated ID is never enough to inherit permissions.
  const known = /^[0-9a-f]{64}$/.test(fingerprint) && state?.peers?.find(p => p.id === fingerprint);
  return {
    attempt: event.attempt, name: String(event.name ?? ""), code: String(event.code ?? ""),
    initiator: !!event.initiator, fingerprint, existing: !!known,
    perms: allPerms(known?.my_perms), make: false, goal: known ? "custom" : "none",
  };
}

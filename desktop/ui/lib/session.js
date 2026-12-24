import { deviceLabel } from "./device-label.js";
import { sessionOs } from "./support.js";

// Mirror engine::settings::shared_mode for profiles moved between platforms.
export function sharedPointerEnabled(state, os) {
  return sessionOs(state?.backends, os) !== "linux" && !!state?.settings?.shared_pointer;
}

function inputName(mode) {
  if (mode === "keyboard") return "Keyboard";
  if (mode === "pointer") return "Mouse";
  if (mode === "both") return "Mouse & keyboard";
  return "";
}

export function broadcastReceivers(state) {
  const focus = state?.focus;
  const receivers = new Set();
  if (focus?.mode !== "broadcast") return receivers;
  const inactive = new Set(focus.evicted);
  for (const peer of state.peers ?? []) if (peer.online === false) inactive.add(peer.id);
  for (const member of focus.members ?? []) {
    const id = typeof member === "string" ? member : member.peer;
    if (id && !inactive.has(id)) receivers.add(id);
  }
  return receivers;
}

// A receiver is a computer, not a particular monitor. Never infer it from
// controller permissions, the selected card or a command still in flight.
export function sessionView(state, os) {
  const receivers = new Set();
  const view = (kind, message, label = "", command = null) => ({ kind, message, label, command, receivers });
  const here = state?.me?.id;
  const name = id => deviceLabel(state, id, "another device");
  const mark = id => {
    if (id && (id === here || !state?.peers?.some(p => p.id === id && p.online === false))) receivers.add(id);
  };
  const local = ["focus_set", { target: { type: "local" } }];
  if (state?.session_blocked) return view("blocked", "Remote input and clipboard sharing paused until the system confirms this desktop is active and unlocked.");
  const owner = state?.controlled_by;
  if (state?.shared_controllers?.length) {
    mark(here);
    const ids = new Set(state.shared_controllers.map(p => p.device));
    if (owner?.peer) ids.add(owner.peer);
    return view("incoming", `Receiving input from ${[...ids].map(name).join(", ")}`, "Take back control", ["take_over"]);
  }
  if (owner?.peer) {
    mark(here);
    const prefix = owner.broadcast ? "Receiving a broadcast from" : "Controlled by";
    return view("incoming", `${prefix} ${name(owner.peer)}`, "Take back control", ["take_over"]);
  }
  const holder = state?.pointer_on;
  if (holder) {
    mark(holder);
    if (holder === here) return view("pointer", "Pointer is on this computer");
    return view("pointer", receivers.size ? `Pointer is on ${name(holder)}` : "Pointer location unknown", "Bring pointer here", local);
  }
  const focus = state?.focus;
  if (focus?.mode === "remote") {
    mark(focus.peer);
    return view("remote", receivers.size ? `Controlling ${name(focus.peer)}` : "Control destination unavailable", "Return to this computer", local);
  }
  if (focus?.mode === "broadcast") {
    for (const id of broadcastReceivers(state)) receivers.add(id);
    const n = receivers.size;
    const input = inputName(focus.broadcast_mode);
    const message = n ? `Broadcasting to ${n} device${n === 1 ? "" : "s"}` : "Starting Broadcast";
    return view("broadcast", input ? `${message} · ${input}` : message, "Stop Broadcast", ["broadcast_stop"]);
  }
  if (!here || focus?.mode !== "local") return view("unknown", "Checking device status…");
  if (sharedPointerEnabled(state, os)) return view("unknown", "Pointer location unknown");
  mark(here);
  return view("local", "Using this computer");
}

export function sessionReceiverLabel(state, view) {
  if (view.kind === "pointer") return "Pointer here";
  if (view.kind === "broadcast") return inputName(state.focus.broadcast_mode) || "Receiving Broadcast";
  if (view.kind === "local") return "In use";
  return "Receiving input";
}

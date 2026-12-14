// AppState terakhir. Sumber: invoke("app_state") awal + event tetituts://state.
// Tambahan aditif: start() (inisialisasi, mengembalikan Promise<AppState|null>),
// reset() (untuk tes; berhenti mendengar dan melupakan state).
import { invoke, listen, waitForRead, EVENTS } from "./ipc.js";

let current = null;
let subs = new Set();
let stopListen = null;

function set(next) {
  current = next;
  for (const fn of [...subs]) fn(current);
}

export function get() {
  return current;
}

export function subscribe(fn) {
  subs.add(fn);
  return () => subs.delete(fn);
}

// Generasi start(): snapshot dari start() lama, atau snapshot yang selesai setelah
// event tetituts://state tiba, dibuang agar tidak menimpa state yang lebih baru.
let generation = 0;

export async function start(onFailure = () => {}) {
  if (stopListen) stopListen();
  const gen = ++generation;
  let eventSeen = false;
  try {
    stopListen = listen(EVENTS.state, (s) => {
      if (gen !== generation || !s) return;
      eventSeen = true;
      set(s);
    }, true);
    await waitForRead(stopListen.ready);
    if (gen !== generation) return current;
    const snapshot = await waitForRead(invoke("app_state"));
    if (gen === generation && !eventSeen) {
      if (!snapshot) throw new Error("No snapshot available");
      set(snapshot);
    }
  } catch (error) {
    if (gen === generation && !eventSeen) onFailure(error);
  }
  return current;
}

// Rechecking must not disconnect listeners or replace an event that arrived
// while the snapshot was in flight.
export async function refresh() {
  const gen = generation, before = current;
  let snapshot;
  try {
    snapshot = await waitForRead(invoke("app_state"));
  } catch (error) {
    if (gen !== generation || current !== before) return;
    throw error;
  }
  if (gen !== generation || current !== before) return;
  if (!snapshot) throw new Error("No snapshot available");
  set(snapshot);
}

export function reset() {
  generation++;
  if (stopListen) stopListen();
  stopListen = null;
  current = null;
  subs = new Set();
}

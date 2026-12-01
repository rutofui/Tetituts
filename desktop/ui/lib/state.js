// AppState terakhir (K-5). Sumber: invoke("app_state") awal + event tetituts://state.
// Tambahan aditif: start() (inisialisasi, mengembalikan Promise<AppState|null>),
// reset() (untuk tes; berhenti mendengar dan melupakan state).
import { invoke, listen, EVENTS } from "./ipc.js";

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

export async function start() {
  if (stopListen) stopListen();
  const gen = ++generation;
  let eventSeen = false;
  stopListen = listen(EVENTS.state, (s) => {
    if (gen !== generation) return;
    eventSeen = true;
    set(s);
  });
  await stopListen.ready;
  if (gen !== generation) return current;
  try {
    const snapshot = await invoke("app_state");
    if (gen === generation && !eventSeen) set(snapshot);
  } catch {
    /* backend belum siap: tunggu event */
  }
  return current;
}

export function reset() {
  generation++;
  if (stopListen) stopListen();
  stopListen = null;
  current = null;
  subs = new Set();
}

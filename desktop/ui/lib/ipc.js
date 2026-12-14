// Satu-satunya modul yang boleh menyentuh globalThis.__TAURI__.
//
// Kontrak: invoke(cmd, args) -> Promise; listen(event, handler) -> () => void (sinkron);
//          useFake({ state, handlers }).
// Tambahan aditif:
//   listen(...).ready     - Promise yang selesai saat pendengar benar-benar terdaftar (listen
//                           Tauri asinkron); event yang dipancarkan sebelumnya hilang.
//   emit(event, payload)  - hanya backend palsu: memicu pendengar event.
//   calls()               - salinan catatan panggilan invoke palsu [{cmd, args}].
//   onFileDrop(fn,onDrag,onMove) - fn(paths,position) saat lepas, onDrag?(active), onMove?(position)
//                           untuk sorotan sementara. Aman tanpa __TAURI__.
//   useReal()             - kembali ke backend nyata (untuk tes).
//   EVENTS                - nama event K-5.
// Backend palsu: handlers[cmd](args) -> nilai/Promise; tanpa handler -> reject
// { code: "belum_tersedia", message }; "app_state" bawaan dari fixture.state.

export const EVENTS = Object.freeze({
  state: "tetituts://state",
  pairing: "tetituts://pairing",
  layout_preview: "tetituts://layout_preview",
  transfer: "tetituts://transfer",
  diagnosis: "tetituts://diagnosis",
  notice: "tetituts://notice",
  app_update_progress: "tetituts://app-update-progress",
});

let fake = null;
let log = [];

function belumTersedia(cmd) {
  return { code: "belum_tersedia", message: `Command "${cmd}" is unavailable.` };
}

function tauri() {
  return globalThis.__TAURI__ ?? null;
}

export function useFake(fixture) {
  fake = {
    state: fixture?.state,
    handlers: { ...(fixture?.handlers ?? {}) },
    listeners: new Map(),
  };
  log = [];
}

export function useReal() {
  fake = null;
  log = [];
}

export function calls() {
  return log.map((c) => ({ ...c }));
}

// A timeout only stops waiting. Use this for reads and listener setup, never
// to retry a command whose effects could still be applied by the engine.
export async function waitForRead(promise, ms = 8000) {
  let timer;
  const timeout = new Promise((_, reject) => {
    timer = setTimeout(() => reject(new Error("Tetituts took too long to respond.")), ms);
    timer.unref?.();
  });
  try { return await Promise.race([promise, timeout]); }
  finally { clearTimeout(timer); }
}

export function invoke(cmd, args) {
  if (fake) {
    log.push({ cmd, args });
    const h = fake.handlers[cmd];
    try {
      if (typeof h === "function") return Promise.resolve(h(args));
      if (cmd === "app_state" && fake.state !== undefined) return Promise.resolve(fake.state);
    } catch (e) {
      return Promise.reject(e);
    }
    return Promise.reject(belumTersedia(cmd));
  }
  const t = tauri();
  if (!t?.core?.invoke) return Promise.reject(belumTersedia(cmd));
  return Promise.resolve(t.core.invoke(cmd, args));
}

export function listen(event, handler, required = false) {
  if (fake) {
    const set = fake.listeners.get(event) ?? new Set();
    fake.listeners.set(event, set);
    set.add(handler);
    const stop = () => set.delete(handler);
    stop.ready = Promise.resolve();
    return stop;
  }
  const t = tauri();
  if (!t?.event?.listen) {
    const noop = () => {};
    noop.ready = required ? Promise.reject(belumTersedia(event)) : Promise.resolve();
    return noop;
  }
  let stopped = false;
  let unlisten = null;
  const ready = Promise.resolve(t.event.listen(event, (e) => { if (!stopped) handler(e.payload); })).then(
    (u) => {
      if (stopped) u();
      else unlisten = u;
    },
    (error) => { if (required) throw error; },
  );
  const stop = () => {
    stopped = true;
    if (unlisten) {
      unlisten();
      unlisten = null;
    }
  };
  stop.ready = ready;
  return stop;
}

export function emit(event, payload) {
  if (!fake) return;
  for (const h of [...(fake.listeners.get(event) ?? [])]) h(payload);
}

export function onFileDrop(fn, onDrag, onMove) {
  let dragging = false;
  const highlight = (active) => {
    if (dragging === active) return;
    dragging = active;
    onDrag?.(active);
  };
  const drop = listen("tauri://drag-drop", (p) => {
    highlight(false);
    const paths = Array.isArray(p?.paths) ? p.paths : [];
    if (paths.length) fn(paths, p.position);
  });
  if (!onDrag && !onMove) return drop;
  const move = (p) => {
    highlight(true);
    onMove?.(p?.position);
  };
  // A drag can already be in progress when the WebView starts listening.
  const listeners = [
    drop,
    listen("tauri://drag-enter", move),
    listen("tauri://drag-over", move),
    listen("tauri://drag-leave", () => highlight(false)),
  ];
  const stop = () => { for (const unlisten of listeners) unlisten(); };
  stop.ready = Promise.all(listeners.map((off) => off.ready));
  return stop;
}

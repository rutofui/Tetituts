// The only workspace module that talks to globalThis.__TAURI__.
// In a packaged app this module is served directly as lib/ipc.js.
export const EVENTS = Object.freeze({
  state: "tetituts://state",
  pairing: "tetituts://pairing",
  layout_preview: "tetituts://layout_preview",
  transfer: "tetituts://transfer",
  diagnosis: "tetituts://diagnosis",
  notice: "tetituts://notice",
  app_update_progress: "tetituts://app-update-progress",
  drag_window: "tetituts://drag-window",
});

export function unavailable(cmd) {
  return { code: "belum_tersedia", message: `Command "${cmd}" is unavailable.` };
}

function tauri() {
  return globalThis.__TAURI__ ?? null;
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
  const t = tauri();
  if (!t?.core?.invoke) return Promise.reject(unavailable(cmd));
  return Promise.resolve(t.core.invoke(cmd, args));
}

export function listen(event, handler, required = false) {
  const t = tauri();
  if (!t?.event?.listen) {
    const noop = () => {};
    noop.ready = required ? Promise.reject(unavailable(event)) : Promise.resolve();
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

export function onFileDrop(fn, onDrag, onMove, subscribe = listen) {
  let dragging = false;
  // WebKit on macOS hides the window width from the page. The app sends it when
  // a drag starts, just after the first position.
  let windowWidth = 0, last;
  const place = (position) => (last = position) && { ...position, windowWidth };
  const highlight = (active) => {
    if (dragging === active) return;
    dragging = active;
    onDrag?.(active);
  };
  const drop = subscribe("tauri://drag-drop", (p) => {
    highlight(false);
    const paths = Array.isArray(p?.paths) ? p.paths : [];
    if (paths.length) fn(paths, place(p.position));
  });
  if (!onDrag && !onMove) return drop;
  const move = (p) => {
    highlight(true);
    onMove?.(place(p?.position));
  };
  // A drag can already be in progress when the WebView starts listening.
  const listeners = [
    drop,
    subscribe(EVENTS.drag_window, (p) => {
      windowWidth = p?.width > 0 ? p.width : 0;
      if (dragging) onMove?.(place(last));
    }),
    subscribe("tauri://drag-enter", move),
    subscribe("tauri://drag-over", move),
    subscribe("tauri://drag-leave", () => highlight(false)),
  ];
  const stop = () => { for (const unlisten of listeners) unlisten(); };
  stop.ready = Promise.all(listeners.map((off) => off.ready));
  return stop;
}

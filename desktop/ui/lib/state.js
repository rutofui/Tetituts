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

// Command results arrive on a separate channel. Subscribe first, then allow
// dispatch. A failed subscription is retired until the next explicit request.
export function resultListener(ipc, event, handle) {
  let current = null;
  let closed = false;
  function release(sub) {
    if (!sub || current !== sub) return;
    current = null;
    sub.stop?.();
  }
  function subscribe() {
    if (closed || current) return current;
    const sub = current = { active: false };
    try {
      sub.stop = ipc.listen(event, value => {
        if (current === sub && sub.active) handle(value);
      }, true);
      sub.ready = Promise.resolve(sub.stop.ready).then(
        () => { if (current === sub) sub.active = true; },
        () => release(sub),
      );
    } catch { release(sub); }
    return current;
  }
  subscribe();
  return {
    get active() { return current?.active === true; },
    async ready(timeout = 5000) {
      const sub = subscribe();
      if (!sub) return false;
      if (!sub.active) {
        sub.wait ??= waitForRead(sub.ready, timeout).catch(() => release(sub));
        await sub.wait;
      }
      return current === sub && sub.active;
    },
    stop() {
      closed = true;
      release(current);
    },
  };
}

// A successful retry only acknowledges the request. The network and Bluetooth
// backends publish their actual status separately. Retire a pending request as
// soon as its target changes, so a late reply cannot describe a new listener.
export function listenerRecovery(ctx, render) {
  let target = null;
  let pending = null;
  let message = "";

  function reset(next = null) {
    clearTimeout(pending?.timer);
    pending = null;
    message = "";
    target = next;
  }

  function observe(button, next) {
    if (next !== target) reset(next);
    if (pending) button.setAttribute("aria-disabled", "true");
    else button.removeAttribute("aria-disabled");
    return message;
  }

  function finish(request, note) {
    if (request !== pending) return;
    reset(target);
    message = note;
    render();
  }

  async function check(request) {
    if (request !== pending || request.checking) return;
    request.checking = true;
    message = "Checking incoming connections…";
    render();
    try { await ctx.state?.refresh?.(); }
    catch { /* The last observed status is still visible. */ }
    finish(request, request.conflict
      ? "Incoming connections changed. Check Settings before retrying."
      : "Could not confirm the change. Check Settings or try again.");
  }

  async function start() {
    if (pending || target === null) return;
    const request = pending = {};
    const reviewed = target === "bluetooth" ? target : { port: target };
    request.timer = setTimeout(() => check(request), 5000);
    request.timer.unref?.();
    message = "Retrying incoming connections…";
    render();
    try { await ctx.ipc.invoke("retry_listening", { target: reviewed }); }
    catch (error) {
      if (request !== pending) return;
      if (error?.code === "settings_conflict") {
        request.conflict = true;
        await check(request);
      } else {
        finish(request, error?.message || "Could not retry incoming connections. Check Settings.");
      }
    }
  }

  return { observe, start, reset };
}

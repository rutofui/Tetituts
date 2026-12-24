// Only the source tree and self-test builds use this adapter. Production
// embeds native-ipc.js at this URL, without the fixture backend or call log.
import * as native from "./native-ipc.js";
export { EVENTS, waitForRead } from "./native-ipc.js";

let fake = null;
let log = [];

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
    return Promise.reject(native.unavailable(cmd));
  }
  return native.invoke(cmd, args);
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
  return native.listen(event, handler, required);
}

export function emit(event, payload) {
  if (!fake) return;
  for (const h of [...(fake.listeners.get(event) ?? [])]) h(payload);
}

export function onFileDrop(fn, onDrag, onMove) {
  return native.onFileDrop(fn, onDrag, onMove, listen);
}

import { element, listenerScope } from "./dom.js";
import { helpButton } from "./help.js";
import { watchSize } from "./resize.js";

// Keep one visible message. A temporary error may interrupt an action, but
// resolving or dismissing it must bring that action back. Transfer requests
// also have their own complete list and a badge in the sidebar.
const LIMIT = 8;
// Notices can expire while someone looks at the other computer. The recent
// ones stay readable until the app closes. They are never written to disk.
const PAST = 30;

export function mountNotices(doc, sections, show, activePanel, openHelp) {
  const box = doc.querySelector("[data-notice]");
  const listeners = listenerScope();
  let items = [], serial = 0, shown, timer, next, close, hovered = false, stopped = false;
  let past = [], pastChanged = () => {};
  function record({ key, panel, opts, message }) {
    // A hint repeats what a panel already shows.
    if (opts.ifIdle) return;
    const same = past.find(item => item.key === key && item.message === message);
    const item = Object.assign(same ?? {}, { key, panel, opts, message, time: new Date() });
    past = [item, ...past.filter(other => other !== item)].slice(0, PAST);
    pastChanged();
  }
  const focused = () => !!box?.contains(doc.activeElement);
  // The notice floats. Tell the scroll area how much room it covers.
  const main = doc.querySelector("main");
  function reserve() {
    if (!main?.style.setProperty) return;
    const body = doc.querySelector("body");
    if (box.offsetHeight) body.style.setProperty("--notice-room", box.offsetHeight + 14 + "px");
    else body.style.removeProperty("--notice-room");
  }
  const stopSize = watchSize(box, reserve);
  function expire() {
    clearTimeout(timer);
    // A hint may link to details without asking for a decision.
    if (!shown || (shown.panel && !shown.opts.ifIdle) || hovered || focused()) return;
    const { id, message } = shown;
    timer = setTimeout(() => dismiss(id), Math.max(6000, message.length * 70));
    timer?.unref?.();
  }
  if (box) {
    listeners.on(box, "pointerenter", () => { hovered = true; expire(); });
    listeners.on(box, "pointerleave", () => { hovered = false; expire(); });
    listeners.on(box, "focusin", () => clearTimeout(timer));
    listeners.on(box, "focusout", () => queueMicrotask(() => { if (!stopped) expire(); }));
  }
  function button(action, text, run) {
    const b = element(doc, "button", { type: "button", "data-action": `notice-${action}` }, text);
    b.addEventListener("click", run);
    return b;
  }
  function updateCount() {
    if (!next && items.length > 1) {
      next = button("next", "", () => {
        if (items.length < 2) return;
        items.push(items.shift());
        render();
      });
      box.insertBefore(next, close);
    }
    if (!next) return;
    if (items.length === 1) {
      if (doc.activeElement === next) close.focus?.();
      next.remove();
      next = null;
    } else {
      const text = `Next (${items.length})`;
      if (next.textContent !== text) {
        next.textContent = text;
        next.setAttribute("aria-label", `${text} · Cycle notifications`);
      }
    }
  }
  function render() {
    if (!box || stopped) return;
    const current = items[0];
    if (current === shown) { updateCount(); return; }
    const retainFocus = focused();
    const cycling = next && next === doc.activeElement;
    shown = current;
    next = close = null;
    box.textContent = current?.message ?? "";
    box.scrollTop = 0;
    if (current) {
      const { panel, opts } = current;
      if (panel) box.append(button("open", opts.label || "Open", () => {
        if (shown === current) show(panel, true, current.opts);
      }));
      // A failure with a screen of its own is explained there.
      else if (opts.help) box.append(helpButton(doc, { help: openHelp }, opts.help));
      close = button("dismiss", "×", () => dismiss(current.id));
      close.setAttribute("aria-label", "Dismiss notification");
      close.setAttribute("data-tooltip", "Dismiss notification");
      box.append(close);
      updateCount();
    }
    if (retainFocus) {
      const target = (cycling && next) || close || activePanel();
      if (target && !current) target.setAttribute("tabindex", "-1");
      target?.focus?.({ preventScroll: true });
    }
    expire();
  }
  function remove(matches) {
    if (!items.some(matches)) return;
    items = items.filter(item => !matches(item));
    render();
  }
  function dismiss(id) { if (id) remove(item => item.id === id); }
  function notify(text, opts = {}) {
    if (stopped || !box || !text || (opts.ifIdle && items.length)) return 0;
    const panel = typeof opts.panel === "string" && Object.hasOwn(sections, opts.panel) ? opts.panel : null;
    const key = panel && JSON.stringify([panel, opts.offer, opts.device, opts.label]);
    const message = String(text);
    const keep = shown && (hovered || focused());
    const same = items.find(item => item.key === key && item.message === message);
    record({ key, panel, opts, message });
    if (same) {
      if (same === shown) expire();
      return same.id;
    }
    const id = ++serial;
    // Refresh the same action in place so a focused button stays usable.
    // The old warning must not resurface once the new one is resolved.
    if (keep && key && key === shown.key) {
      Object.assign(shown, { id, message, opts });
      box.firstChild.textContent = message;
      return id;
    }
    // Preserve the target of an ongoing click or keyboard interaction.
    items = items.filter(item => (item === shown && keep) || (item.key && item.key !== key && !item.opts.ifIdle));
    items.splice(keep ? 1 : 0, 0, { id, key, panel, opts, message });
    if (items.length > LIMIT) items.length = LIMIT;
    render();
    return id;
  }
  return {
    notify, dismiss,
    past: () => past,
    onPast(changed) { pastChanged = changed; changed(); },
    opened(panel, opts) {
      // Distinct shortcuts on the same screen can each need attention.
      remove(item => item.panel === panel && (opts !== shown?.opts || item.opts === opts || panel === "transfer"));
    },
    reconcile(pending) {
      remove(item => item.opts.offer && !pending.some(t => t.offer === item.opts.offer));
    },
    stop() {
      stopped = true;
      stopSize();
      listeners.clear();
      clearTimeout(timer);
      items = past = [];
      if (box) box.textContent = "";
    },
  };
}

import { element, listenerScope } from "./dom.js";

// Keep one visible message. A temporary error may interrupt an action, but
// resolving or dismissing it must bring that action back. Transfer requests
// also have their own complete list and a badge in the sidebar.
const LIMIT = 8;

export function mountNotices(doc, sections, show, activePanel) {
  const box = doc.querySelector("[data-notice]");
  const listeners = listenerScope();
  let items = [], serial = 0, shown, timer, next, close, hovered = false, stopped = false;
  const focused = () => !!box?.contains(doc.activeElement);
  function expire() {
    clearTimeout(timer);
    if (!shown || shown.panel || hovered || focused()) return;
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
    opened(panel, opts) {
      // Distinct shortcuts on the same screen can each need attention.
      remove(item => item.panel === panel && (opts !== shown?.opts || item.opts === opts || panel === "transfer"));
    },
    reconcile(pending) {
      remove(item => item.opts.offer && !pending.some(t => t.offer === item.opts.offer));
    },
    stop() {
      stopped = true;
      listeners.clear();
      clearTimeout(timer);
      items = [];
      if (box) box.textContent = "";
    },
  };
}

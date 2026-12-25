import { element } from "./dom.js";

// One panel at the side of the window. It supports the current view and does
// not block it, so instructions can stay open while someone follows them.
// Only one owner uses it at a time.
export function mountSheet(doc, fallback = () => null) {
  let root, title, back, content, owner = null, opener = null, onBack = null, onClose = null;
  function build() {
    root = element(doc, "div", { class: "shell-sheet", role: "dialog", "aria-labelledby": "shell-sheet-title", "data-sheet": "" });
    const head = element(doc, "div", { class: "shell-sheet-head" });
    back = element(doc, "button", { type: "button", "data-action": "sheet-back" });
    title = element(doc, "h2", { id: "shell-sheet-title", tabindex: "-1" });
    const done = element(doc, "button", { type: "button", class: "shell-close", "data-action": "sheet-close", "aria-label": "Close", "data-tooltip": "Close (Esc)" }, "×");
    content = element(doc, "div", { class: "shell-sheet-body" });
    back.addEventListener("click", () => onBack?.());
    done.addEventListener("click", () => close());
    root.addEventListener("keydown", event => {
      if (event.key !== "Escape" || event.defaultPrevented || event.isComposing) return;
      event.preventDefault();
      event.stopPropagation();
      close();
    });
    head.append(back, title, done);
    root.append(head, content);
  }
  // `nodes` replaces the content. Moving between pages of one owner keeps the
  // control that opened the panel, so closing can return focus to it.
  function open(name, text, nodes, opts = {}) {
    if (!root) build();
    if (owner !== name) {
      const previous = onClose;
      if (owner === null) opener = doc.activeElement;
      owner = name;
      onClose = null;
      previous?.();
    }
    onBack = opts.back ?? null;
    onClose = opts.closed ?? null;
    back.hidden = !onBack;
    back.textContent = opts.backLabel ?? "Back";
    title.textContent = text;
    content.replaceChildren(...nodes);
    content.scrollTop = 0;
    if (!root.parentNode && !root.parent) doc.querySelector("body")?.append(root);
    if (opts.focus !== false) title.focus?.({ preventScroll: true });
    return content;
  }
  function close(restore = true) {
    if (owner === null) return;
    const inside = root.contains(doc.activeElement);
    const target = opener, closed = onClose;
    owner = opener = onBack = onClose = null;
    root.remove();
    content.replaceChildren();
    closed?.();
    if (!restore || !inside) return;
    const usable = target && doc.contains(target) && !target.closest?.("[hidden]") && !target.disabled
      && target.getClientRects?.().length !== 0;
    (usable ? target : fallback())?.focus?.({ preventScroll: true });
  }
  return { open, close, owner: () => owner, content: () => content, stop() { close(false); } };
}

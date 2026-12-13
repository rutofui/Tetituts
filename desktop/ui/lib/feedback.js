import { element } from "./dom.js";

// Keep brief confirmations separate from actionable notices and their lifetime.
export function mountFeedback(doc) {
  const win = doc.defaultView;
  const toastBox = element(doc, "div", { class: "shell-toast", role: "status", "aria-atomic": "true", "data-toast": "" });
  const tipId = "shell-tooltip";
  const tip = element(doc, "div", { class: "shell-tooltip", role: "tooltip", id: tipId });
  tip.hidden = true;
  doc.querySelector("body").append(toastBox, tip);
  let toastTimer, showTimer, leaveTimer, owner;
  const cleanup = [];
  function on(target, type, fn, capture = false) {
    if (!target?.addEventListener) return;
    target.addEventListener(type, fn, capture);
    cleanup.push(() => target.removeEventListener(type, fn, capture));
  }
  function avoidFocus() {
    if (!toastBox.textContent || !win) return;
    const focus = doc.activeElement;
    const rect = focus && focus !== doc.body && focus.getBoundingClientRect?.();
    if (rect && rect.bottom > win.innerHeight - toastBox.offsetHeight - 28) toastBox.setAttribute("data-top", "");
    else toastBox.removeAttribute("data-top");
  }
  function toast(message) {
    clearTimeout(toastTimer);
    toastBox.textContent = message;
    avoidFocus();
    const dismiss = () => {
      if (timer !== toastTimer) return;
      clearTimeout(timer);
      toastTimer = null;
      toastBox.textContent = "";
    };
    const timer = toastTimer = setTimeout(dismiss, Math.max(3200, message.length * 60));
    timer.unref?.();
    return dismiss;
  }

  // One tooltip, shared by controls that are rebuilt as device state changes.
  // Descriptions supplied by the panel (permissions, warnings, etc.) stay intact.
  const observer = win?.MutationObserver && new win.MutationObserver(() => {
    if (owner && (!doc.contains(owner) || owner.closest("[hidden]") ||
        owner.getAttribute("data-tooltip") !== tip.textContent)) hide();
  });
  function hide() {
    clearTimeout(showTimer);
    clearTimeout(leaveTimer);
    observer?.disconnect();
    if (owner && !tip.hidden) {
      const ids = (owner.getAttribute("aria-describedby") || "").split(/\s+/).filter(id => id && id !== tipId);
      if (ids.length) owner.setAttribute("aria-describedby", ids.join(" "));
      else owner.removeAttribute("aria-describedby");
    }
    owner = null;
    tip.hidden = true;
    tip.textContent = "";
  }
  function reveal() {
    const text = owner?.getAttribute("data-tooltip");
    if (!text || !doc.contains(owner) || !owner.getClientRects?.().length) return hide();
    tip.textContent = text;
    tip.hidden = false;
    const rect = owner.getBoundingClientRect();
    const { offsetWidth: w, offsetHeight: h } = tip;
    const above = rect.top - h - 7;
    const below = rect.bottom + 7;
    const x = Math.min(win.innerWidth - w - 8, rect.left + (rect.width - w) / 2);
    const y = above >= 8 ? above : Math.min(below, win.innerHeight - h - 8);
    tip.style.left = Math.max(8, x) + "px";
    tip.style.top = Math.max(8, y) + "px";
    if (text !== owner.getAttribute("aria-label")) {
      owner.setAttribute("aria-describedby", [owner.getAttribute("aria-describedby"), tipId].filter(Boolean).join(" "));
    }
    observer?.observe(doc.body, { subtree: true, childList: true, attributeFilter: ["hidden", "data-tooltip"] });
  }
  function enter(e) {
    if (e.pointerType === "touch" || e.buttons) return;
    if (tip.contains(e.target)) { clearTimeout(leaveTimer); return; }
    const target = e.target.closest?.("[data-tooltip]");
    if (!target || (e.type === "focusin" && !target.matches?.(":focus-visible"))) return;
    clearTimeout(leaveTimer);
    if (owner === target) return;
    hide();
    owner = target;
    showTimer = setTimeout(reveal, e.type === "focusin" ? 120 : 450);
    showTimer.unref?.();
  }
  function leave(e) {
    if (!owner || (!owner.contains(e.target) && !tip.contains(e.target))) return;
    if (owner.contains(e.relatedTarget) || tip.contains(e.relatedTarget)) return;
    if (tip.hidden || e.type === "focusout") return hide();
    leaveTimer = setTimeout(hide, 120);
    leaveTimer.unref?.();
  }
  on(doc, "pointerover", enter);
  on(doc, "pointerout", leave);
  on(doc, "focusin", enter);
  on(doc, "focusin", avoidFocus);
  on(doc, "focusout", leave);
  on(doc, "keydown", e => { if (e.key === "Escape") hide(); }, true);
  on(doc, "pointerdown", hide, true);
  on(doc, "scroll", e => { if (e.target !== tip) hide(); }, true);
  on(win, "resize", () => { hide(); avoidFocus(); });
  on(win, "blur", hide);
  return {
    toast, hide,
    stop() {
      hide();
      clearTimeout(toastTimer);
      for (const remove of cleanup) remove();
      tip.remove?.();
      toastBox.remove?.();
    },
  };
}

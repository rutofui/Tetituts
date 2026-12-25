import { element, liveStatus } from "./dom.js";

// Keep brief confirmations separate from actionable notices and their lifetime.
export function mountFeedback(doc) {
  const win = doc.defaultView;
  const toastBox = element(doc, "div", { class: "shell-toast", ...liveStatus, "data-toast": "" });
  const tipId = "shell-tooltip";
  const tip = element(doc, "div", { class: "shell-tooltip", role: "tooltip", id: tipId });
  tip.hidden = true;
  // Keep feedback in the main landmark and outside individual panels, which
  // can be hidden or replaced while a message is still visible.
  const surface = doc.querySelector("main") ?? doc.querySelector("body");
  surface.append(toastBox, tip);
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
  function available() {
    return owner && doc.contains(owner) && !owner.closest("[hidden]") && !owner.closest("[inert]");
  }
  const observer = win?.MutationObserver && new win.MutationObserver(() => {
    if (!available() || owner.getAttribute("data-tooltip") !== tip.textContent) hide();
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
    // Some buttons show their label or only an icon, depending on the width.
    const labelled = owner.textContent === text && parseFloat(win.getComputedStyle(owner).fontSize) > 0;
    if (!text || labelled || !available() || !owner.getClientRects?.().length) return hide();
    const rect = owner.getBoundingClientRect();
    const bounds = surface.contains(owner) ? surface.getBoundingClientRect?.() : null;
    if (rect.bottom <= (bounds?.top ?? 0) || rect.top >= (bounds?.bottom ?? win.innerHeight) ||
        rect.right <= (bounds?.left ?? 0) || rect.left >= (bounds?.right ?? win.innerWidth)) return hide();
    tip.textContent = text;
    tip.hidden = false;
    const { offsetWidth: w, offsetHeight: h } = tip;
    const above = rect.top - h - 7;
    const below = rect.bottom + 7;
    // Beside the sidebar, so that a hint doesn't cover the next menu item.
    const beside = !bounds && surface.getBoundingClientRect?.().left >= rect.right;
    const x = beside ? rect.right + 7 : Math.min(win.innerWidth - w - 8, rect.left + (rect.width - w) / 2);
    const y = beside ? rect.top + (rect.height - h) / 2 : above >= 8 ? above : Math.min(below, win.innerHeight - h - 8);
    tip.style.left = Math.max(8, x) + "px";
    tip.style.top = Math.max(8, y) + "px";
    if (text !== owner.getAttribute("aria-label") && text !== owner.textContent) {
      owner.setAttribute("aria-describedby", [owner.getAttribute("aria-describedby"), tipId].filter(Boolean).join(" "));
    }
    observer?.observe(doc.body, { subtree: true, childList: true, attributeFilter: ["hidden", "inert", "data-tooltip"] });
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
  on(doc, "scroll", e => {
    if (e.target === tip) return;
    // Tabbing can scroll the newly focused control into view just after
    // focusin. Let the pending keyboard hint measure its final position.
    if (tip.hidden && owner?.contains(doc.activeElement) && owner.matches?.(":focus-visible")) return;
    hide();
  }, true);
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

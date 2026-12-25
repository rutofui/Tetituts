import { element } from "../../lib/dom.js";

export function createDeviceView(root, missingPeer) {
  const doc = root.ownerDocument;
  const el = element.bind(null, doc);
  const btn = (action, text, onClick, extra = {}) => {
    const b = el("button", { type: "button", "data-action": action, ...extra }, text);
    b.addEventListener("click", onClick);
    return b;
  };
  const check = (label, checked, onChange, attrs) => {
    const l = el("label", { class: "dev-check" });
    const i = el("input", { type: "checkbox", ...attrs });
    i.checked = !!checked;
    if (checked) i.setAttribute("checked", "");
    i.addEventListener("change", () => {
      if (i.disabled) i.checked = i.hasAttribute("checked");
      else onChange(!!i.checked);
    });
    l.append(i, typeof label === "string" ? el("span", {}, label) : label);
    return l;
  };

  // Still part of the panel, not an old node that a render has replaced.
  const attached = (e) => {
    let n = e;
    for (; n && n !== root; n = n.parentNode ?? n.parent) {
      const up = n.parentNode ?? n.parent;
      if (!up || !Array.from(up.children).includes(n)) return false;
    }
    return n === root;
  };

  // A focus key is the nearest container plus the action, permission or option.
  const SCOPES = ["data-peer", "data-section", "data-slot"];
  function focusKey() {
    const a = doc.activeElement;
    if (!a?.closest || !root.contains(a)) return null;
    if (a.getAttribute("id") === "dev-h-peers") return { heading: "dev-h-peers" };
    const at = ["data-perm", "data-option", "data-action"].find((x) => a.getAttribute(x) != null);
    if (!at) return null;
    for (const s of SCOPES) {
      const c = a.closest(`[${s}]`);
      if (c) {
        if (c.getAttribute(s) === "dialog") return null;
        return { s, sv: c.getAttribute(s), at, v: a.getAttribute(at) };
      }
    }
    return null;
  }
  function usable(node) {
    if (!node || node.disabled || node.hasAttribute("disabled")) return null;
    for (let n = node; n; n = n.parentElement ?? n.parent) {
      const up = n.parentElement ?? n.parent;
      if (n.hidden || (up?.tagName === "DETAILS" && !up.hasAttribute("open") && n.tagName !== "SUMMARY")) return null;
    }
    return node;
  }
  function restoreFocus(k) {
    if (!k) return;
    if (k.heading) { const target = root.querySelector(`[id="${k.heading}"]`); target?.focus?.(); return !!target; }
    const c = Array.from(root.querySelectorAll(`[${k.s}]`)).find((r) => r.getAttribute(k.s) === k.sv);
    if (!c && k.s === "data-peer" && k.at === "data-perm") {
      missingPeer()?.focus?.();
      return true;
    }
    // A disabled target cannot take focus, for example Control after its
    // access was withdrawn. Neither can one inside a closed <details>. Move to
    // the first usable control on the same row instead.
    const firstUsable = c ? Array.from(c.querySelectorAll("button")).find((b) => usable(b)) : null;
    const connection = k.s === "data-peer" && ["connect", "disconnect"].includes(k.v)
      ? usable(c?.querySelector("[data-connection]")) : null;
    const recovery = k.s === "data-peer" && (k.at === "data-perm" || k.at === "data-option" || k.v === "check-settings")
      ? usable(c?.querySelector('[data-action="check-settings"]')) ?? usable(c?.querySelector('[data-action="details"]'))
        ?? usable(c?.querySelector("[data-perm]")) : null;
    const removal = k.s === "data-peer" && (k.v.startsWith("forget") || k.v === "check-settings")
      ? !c ? root.querySelector('[id="dev-h-peers"]')
        : usable(c.querySelector('[data-action="forget-cancel"]'))
          ?? usable(c.querySelector('[data-action="check-settings"]'))
          ?? usable(c.querySelector('[data-action="forget"]')) : null;
    const next = connection ?? usable(c?.querySelector(`[${k.at}="${k.v}"]`)) ?? recovery ?? removal
      ?? firstUsable ?? usable(c?.querySelector("summary"));
    next?.focus?.();
    return !!next;
  }

  return { el, btn, check, attached, focusKey, restoreFocus, usable };
}

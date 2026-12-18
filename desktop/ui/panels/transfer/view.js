import { preventRepeatedEnter } from "../../lib/dom.js";

export function errText(e) {
  return (e && typeof e.message === "string" && e.message) || "Something went wrong.";
}

// setText: idempoten (render tiap snapshot), NBSP penanda di akhir diabaikan. shout: pengumuman
// tindakan pengguna (dipanggil sebelum render); teks yang sama dengan sebelumnya diberi/dilepas
// NBSP di akhir supaya wilayah aria-live tetap berubah dan diumumkan ulang.
export const setText = (el, t) => { if (el.textContent.replace(/\u00a0$/, "") !== t) el.textContent = t; };
export const shout = (el, t) => { el.textContent = el.textContent === t ? `${t}\u00a0` : t; };

export function setAriaFlag(el, attr, enabled) {
  if (enabled) el.setAttribute(attr, "true");
  else el.removeAttribute(attr);
}

export function transferElements(doc) {
  function h(tag, attrs, ...kids) {
    const el = doc.createElement(tag);
    for (const [key, value] of Object.entries(attrs)) {
      if (value != null && value !== false) el.setAttribute(key, value === true ? "" : value);
    }
    el.append(...kids);
    return el;
  }
  function text(tag, attrs, t) { const el = h(tag, attrs); el.textContent = t; return el; }
  function btn(label, onClick, attrs) {
    const b = text("button", { type: "button", ...(attrs ?? {}) }, label);
    b.addEventListener("keydown", preventRepeatedEnter);
    b.addEventListener("click", onClick);
    return b;
  }
  const title = (id, icon, label, attrs) => text("h3", { id, class: "group-title", "data-icon": icon, ...attrs }, label);
  return { h, text, btn, title };
}

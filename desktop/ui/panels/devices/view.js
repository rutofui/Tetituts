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
    l.append(i, el("span", {}, label));
    return l;
  };

  // Masih terpasang di panel (bukan simpul lama yang sudah diganti render).
  const attached = (e) => {
    let n = e;
    for (; n && n !== root; n = n.parentNode ?? n.parent) {
      const up = n.parentNode ?? n.parent;
      if (!up || !Array.from(up.children).includes(n)) return false;
    }
    return n === root;
  };

  // Kunci fokus = wadah terdekat (peer | kandidat | section | slot) + atribut aksi/izin/opsi.
  const SCOPES = ["data-peer", "data-cand-id", "data-candidate", "data-section", "data-slot"];
  function focusKey() {
    const a = doc.activeElement;
    if (!a?.closest || !root.contains(a)) return null;
    // Judul daftar kandidat (tujuan fokus saat kandidat terfokus hilang) dibangun ulang tiap render.
    if (["dev-h-cand", "dev-h-peers"].includes(a.getAttribute("id"))) return { heading: a.getAttribute("id") };
    const at = ["data-perm", "data-option", "data-action"].find((x) => a.getAttribute(x) != null);
    if (!at) return null;
    for (const s of SCOPES) {
      const c = a.closest(`[${s}]`);
      if (c) {
        if (c.getAttribute(s) === "dialog") return null;
        const k = { s, sv: c.getAttribute(s), at, v: a.getAttribute(at) };
        if (s === "data-cand-id") { k.base = c.getAttribute("data-cand-base"); k.addrs = c.getAttribute("data-cand-addrs"); }
        return k;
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
    let c = Array.from(root.querySelectorAll(`[${k.s}]`)).find((r) => r.getAttribute(k.s) === k.sv);
    if (!c && k.s === "data-peer" && k.at === "data-perm") {
      missingPeer()?.focus?.();
      return true;
    }
    // Discovery menambah/mengurangi alamat kandidat yang sama: cari kandidat dengan nama sama
    // yang masih berbagi alamat. Bila tidak tepat satu, identitasnya ambigu (lihat di bawah).
    if (!c && k.base) {
      const was = new Set((k.addrs ?? "").split(",").filter(Boolean));
      const hits = Array.from(root.querySelectorAll("[data-cand-base]")).filter((r) => r.getAttribute("data-cand-base") === k.base
        && (r.getAttribute("data-cand-addrs") ?? "").split(",").some((x) => was.has(x)));
      if (hits.length === 1) c = hits[0];
    }
    // Target yang kini nonaktif (mis. Kendalikan setelah izin dicabut) tidak bisa difokus:
    // pindah ke kontrol aktif pertama pada baris yang sama.
    // Target harus aktif DAN terlihat: kontrol di dalam <details> tertutup (selain summary-nya)
    // atau di bawah elemen tersembunyi tidak bisa menerima fokus.
    const firstUsable = c ? Array.from(c.querySelectorAll("button")).find((b) => usable(b)) : null;
    const connection = k.s === "data-peer" && ["connect", "disconnect"].includes(k.v)
      ? usable(c?.querySelector("[data-connection]")) : null;
    const recovery = k.s === "data-peer" && (k.at === "data-perm" || k.at === "data-option" || k.v === "check-settings")
      ? usable(c?.querySelector('[data-action="check-settings"]')) ?? usable(c?.querySelector('[data-action="details"]')) : null;
    const removal = k.s === "data-peer" && (k.v.startsWith("forget") || k.v === "check-settings")
      ? !c ? root.querySelector('[id="dev-h-peers"]')
        : usable(c.querySelector('[data-action="forget-cancel"]'))
          ?? usable(c.querySelector('[data-action="check-settings"]'))
          ?? usable(c.querySelector('[data-action="forget"]')) : null;
    const next = connection ?? usable(c?.querySelector(`[${k.at}="${k.v}"]`)) ?? recovery ?? removal
      ?? firstUsable ?? usable(c?.querySelector("summary"))
      ?? (k.s === "data-cand-id" ? root.querySelector('[id="dev-h-cand"]') : null);
    next?.focus?.();
    return !!next;
  }

  return { el, btn, check, attached, focusKey, restoreFocus, usable };
}

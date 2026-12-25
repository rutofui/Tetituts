import { parseManual } from "./addresses.js";
import { element, liveStatus } from "./dom.js";
import { onTextKey } from "./keyboard.js";

// Perangkat dan Koneksi mengamati satu pencarian LAN milik shell.
export function lanDiscovery(ctx) {
  return ctx.lanDiscovery ??= new EventTarget();
}

export const TS_TEXT = {
  running: "Tailscale is running",
  stopped: "Tailscale is stopped or signed out",
  absent: "Tailscale was not found",
  unknown: "Tailscale status is unknown",
};

export function localAddressList(doc, notify, toast = notify) {
  const h = element.bind(null, doc);
  const root = h("div", { class: "local-addresses" });
  const title = h("strong", {}, "This computer’s addresses");
  let previous = null;
  function update(me) {
    const addresses = new Set();
    if (me?.listening) for (const raw of me.addresses ?? []) {
      const parsed = parseManual(raw, me.port);
      if (parsed.ok) addresses.add(parsed.canonical);
    }
    const key = JSON.stringify([...addresses]);
    if (key === previous) return;
    previous = key;
    root.hidden = addresses.size === 0;
    root.replaceChildren(title);
    for (const address of addresses) {
      const row = h("div");
      const input = h("input", { type: "text", readonly: "", "aria-label": "This computer’s LAN address" });
      input.value = address;
      const copy = h("button", { type: "button", "aria-label": `Copy address ${address}` }, "Copy address");
      copy.addEventListener("click", async () => {
        try {
          await doc.defaultView.navigator.clipboard.writeText(address);
        } catch {
          input.focus();
          input.select();
          try {
            if (doc.execCommand?.("copy")) {
              toast?.("This computer’s address was copied.");
              return;
            }
          } catch { /* WebView membatasi akses papan klip; alamat tetap terpilih. */ }
          notify?.("Address selected. Use the Copy shortcut to copy it.");
          return;
        }
        toast?.("This computer’s address was copied.");
      });
      row.append(input, copy);
      root.append(row);
    }
  }
  return { root, update };
}

// Keep choices local to a panel. Multiple devices can share a name, so an
// address change replaces only the choice belonging to this particular row.
export function createAddressPicker(doc, onChange) {
  const choices = new Map();
  return (candidate, addresses, attrs) => {
    const key = `${candidate.source}|${candidate.name}`;
    const saved = () => (choices.get(key) ?? []).find(address => addresses.includes(address));
    if (addresses.length < 2) return { select: null, current: () => addresses[0] };

    const select = element(doc, "select", attrs);
    for (const address of addresses) select.append(element(doc, "option", { value: address }, address));
    select.value = saved() ?? addresses[0];
    select.addEventListener("change", () => {
      onChange?.();
      const others = (choices.get(key) ?? []).filter(address => !addresses.includes(address));
      choices.set(key, [...others, select.value]);
    });
    return {
      select,
      current: () => addresses.includes(select.value) ? select.value : saved() ?? addresses[0],
    };
  };
}

// The same computer can appear on several transports. A search narrows
// the original rows without guessing which address or device to pair.
export function candidatePages(doc, scope, label, render) {
  const pageSize = 10;
  const make = element.bind(null, doc);
  const tools = make("div", { class: "discovery-search" });
  const input = make("input", {
    type: "search", "aria-label": `Search ${label} by name or address`,
    placeholder: "Name or address", "data-action": `search-${scope}`,
    spellcheck: "false", autocomplete: "off", autocapitalize: "none",
  });
  const nav = make("div", { class: "discovery-pages" });
  const count = make("span", { ...liveStatus, "data-range": scope });
  let candidates = [], offset = 0, total = 0, signature;
  function button(name, step) {
    const button = make("button", {
      type: "button", "aria-label": `${name} ${label}`, "data-action": `${name.toLowerCase()}-${scope}`,
    }, name);
    button.addEventListener("click", () => {
      if (offset + step < 0 || offset + step >= total) return;
      offset += step;
      draw();
    });
    return button;
  }
  const prev = button("Previous", -pageSize);
  const next = button("Next", pageSize);
  nav.append(prev, count, next);
  tools.append(input, nav);
  tools.hidden = true;
  function draw() {
    const query = (input.value || "").trim().toLowerCase();
    const matches = [];
    candidates.forEach((candidate, index) => {
      if (!query || [candidate.name, candidate.ble_id, ...(candidate.addresses ?? [])]
        .some(value => typeof value === "string" && value.toLowerCase().includes(query))) matches.push({ candidate, index });
    });
    total = matches.length;
    const last = Math.floor(Math.max(0, total - 1) / pageSize) * pageSize;
    offset = Math.min(offset, last);
    const end = Math.min(total, offset + pageSize);
    tools.hidden = candidates.length <= pageSize && !input.value && !tools.contains(doc.activeElement);
    const text = total ? `${offset + 1}–${end} of ${total}` : "No matches";
    if (text !== count.textContent) count.textContent = text;
    prev.setAttribute("aria-disabled", String(offset === 0));
    next.setAttribute("aria-disabled", String(end >= total));
    // Preserve a keyboard selection or an open address picker when a
    // device outside this page changes.
    const rows = matches.slice(offset, end);
    const nextSignature = JSON.stringify(rows);
    if (signature === nextSignature) return;
    signature = nextSignature;
    render(rows);
  }
  function search() { offset = 0; draw(); }
  input.addEventListener("input", search);
  onTextKey(input, "Escape", e => {
    if (!input.value) return;
    e.preventDefault?.();
    e.stopPropagation?.();
    input.value = "";
    search();
  });
  return {
    tools,
    update(rows) {
      candidates = rows;
      if (!rows.length && !tools.contains(doc.activeElement)) input.value = "";
      draw();
    },
  };
}

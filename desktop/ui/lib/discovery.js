import { parseManual } from "./addresses.js";
import { element } from "./dom.js";

// Perangkat dan Koneksi mengamati satu pencarian LAN milik shell.
export function lanDiscovery(ctx) {
  return ctx.lanDiscovery ??= new EventTarget();
}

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

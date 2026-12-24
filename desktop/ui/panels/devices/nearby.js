import { liveError } from "../../lib/dom.js";
import { DEFAULT_PORT, parseManual, sortAddresses } from "../../lib/addresses.js";
import { candidatePages, createAddressPicker } from "../../lib/discovery.js";
import { localOs } from "../../lib/support.js";
import { pairingProblem } from "../../lib/pairing.js";
import { SOURCES } from "./labels.js";

export function createNearbyDevices(doc, ctx, { el, btn, attached }, {
  discovery, pairing, getState, say, sayError, showEarlierFailure,
}) {
  const addressPicker = createAddressPicker(doc);
  const candEl = el("section", { class: "dev-section panel-group", id: "dev-nearby", "aria-labelledby": "dev-h-cand", "data-section": "candidates" });
  let candSig = null;

  // Identitas kandidat: sumber + nama + id BLE + alamat (kandidat bernama sama punya alamat
  // berbeda). Bila identitas itu tidak ada lagi, fokus pindah ke judul daftar, bukan ke
  // kandidat lain yang kebetulan bernama sama.
  const candId = (c) => `${c.source}|${c.name}|${c.ble_id ?? ""}|${sortAddresses(c.addresses).join(",")}`;
  function candRow(c, i) {
    // data-cand-id: identitas stabil untuk memulihkan fokus walau urutan kandidat berubah.
    const row = el("li", {
      class: "dev-cand", "data-candidate": String(i), "data-cand-id": candId(c),
      "data-cand-base": `${c.source}|${c.name}|${c.ble_id ?? ""}`, "data-cand-addrs": sortAddresses(c.addresses).join(","),
    });
    const info = el("div", { class: "dev-info" });
    info.append(el("strong", { "data-field": "name" }, c.name || "Unnamed device"));
    const meta = el("div", { class: "dev-meta" });
    meta.append(el("span", { "data-field": "source" }, SOURCES[c.source] ?? c.source));
    // Beberapa alamat sudah tampil di <select>: jangan cetak dua kali.
    const multi = c.source !== "ble" && (c.addresses ?? []).length > 1;
    meta.append(el("span", { "data-field": "address" },
      multi ? `${c.addresses.length} addresses` : (c.addresses ?? []).join(", ") || c.ble_id || "Address unavailable"));
    if (c.paired_hint) meta.append(el("span", { "data-field": "paired" }, "Already paired"));
    info.append(meta);
    row.append(info);
    let endpoint = null;
    const list = c.source === "ble" ? [] : sortAddresses(c.addresses);
    const { select: sel, current: addrOf } = addressPicker(c, list, {
      "data-action": "address", "aria-label": `Address for ${c.name || "this device"}`,
    });
    const toEndpoint = (addr) => {
      const parsed = parseManual(addr, getState()?.me?.port || DEFAULT_PORT);
      return { type: "ip", value: parsed.ok ? parsed.canonical : addr };
    };
    if (c.source === "ble") { if (c.ble_id) endpoint = { type: "ble", value: c.ble_id }; }
    else if (list.length) endpoint = toEndpoint(addrOf());
    const b = btn("pair", c.paired_hint ? "Pair again" : "Pair", () => {
      const ep = c.source === "ble" ? endpoint : list.length ? toEndpoint(addrOf()) : null;
      if (!ep || !attached(b) || pairing.pending()) return;
      say("Sending pairing request…", ep);
      pairing.start(ep, earlier => {
        if (!earlier) say(`Pairing with ${c.name || "this device"}…`, ep);
      }, (result, earlier) => {
        if (result.why !== "unconfirmed") return;
        const message = pairingProblem(result.why).message;
        if (earlier) showEarlierFailure(ep, c.name, message);
        else sayError(message, { panel: "devices" }, ep);
      }, c.name).catch(e => sayError(e?.message || "Could not start pairing.", undefined, ep));
    });
    b.setAttribute("aria-label", `${b.textContent} · ${c.name || c.ble_id || "Unnamed device"}`);
    if (!endpoint) { b.disabled = true; b.setAttribute("disabled", ""); }
    const acts = el("div", { class: "dev-actions" });
    if (sel) acts.append(sel);
    acts.append(b);
    row.append(acts);
    return row;
  }

  const nearby = el("div", { class: "dev-list-heading" });
  nearby.append(el("h3", { id: "dev-h-cand", class: "group-title", "data-icon": "devices", tabindex: "-1" }, "Nearby devices"),
    btn("connect-address", "Connect by address", () => ctx.show("connect", { manual: true })));
  const hint = el("p", { class: "dev-hint" },
    "Select Allow pairing on the other computer, then select Pair next to its name here.");
  const error = el("div");
  const cl = el("ul", { class: "dev-list" });
  const pages = candidatePages(doc, "nearby", "nearby devices", matches => {
    cl.replaceChildren(...matches.map(({ candidate, index }) => candRow(candidate, index)));
    if (pairing.pending()) pairing.refresh();
  });
  const empty = el("div", { class: "dev-nearby-empty" });
  empty.append(el("span", { class: "ui-empty-art", "aria-hidden": "true" }),
    el("p", { class: "dev-empty" }, "No devices found yet. Open Tetituts on a computer on the same network and select Allow pairing there."));
  const actions = el("div", { class: "dev-actions" });
  candEl.append(nearby, hint, error, pages.tools, cl, empty, actions);

  function renderCandidates(state) {
    const cands = state?.candidates ?? [];
    // Daftar kandidat dibangun ulang hanya bila isinya berubah: snapshot lain (mis. progres
    // transfer) tidak boleh melepas pemilih alamat yang sedang terbuka.
    const needsNetwork = (ctx.os ?? localOs()) === "macos" &&
      ["denied", "not_determined"].includes(state?.os_permissions?.local_network);
    const nextCandSig = JSON.stringify([cands, discovery.error ?? null, !!state, state?.me?.port ?? null, needsNetwork]);
    if (nextCandSig !== candSig) {
      candSig = nextCandSig;
      hint.hidden = cl.hidden = !cands.length;
      empty.hidden = !!cands.length || !!discovery.error;
      pages.update(cands);
      error.replaceChildren();
      error.hidden = !discovery.error;
      if (discovery.error) {
        error.append(el("p", { class: "dev-error", ...liveError }, discovery.error),
          btn("lan-retry", "Try again", () => discovery.retry?.()));
      }
      actions.replaceChildren();
      actions.hidden = !!cands.length;
      if (!cands.length) {
        if (needsNetwork) actions.append(btn("network-permission", "Check Local Network access", () => ctx.show("onboarding")));
        if (!discovery.error) actions.append(btn("lan-search", "Search again", () => {
          discovery.retry?.();
          if (!discovery.error) say("Looking for nearby computers…");
        }));
        actions.append(btn("network", "Network & Tailscale", () => ctx.show("connect")));
      }
    }
    candEl.hidden = !state;
  }

  return { candEl, renderCandidates };
}

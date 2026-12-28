// The macOS checklist. Each permission appears once: first what mouse and
// keyboard control needs, in order, then what single features need.
import { macInputNeeds, macInputProgress } from "../../lib/control.js";

// [name, what it is for, where it is in System Settings → Privacy & Security]
const ROWS = {
  accessibility: ["Accessibility", "Lets Tetituts control the pointer and keyboard.", "Accessibility"],
  listen_events: ["Input Monitoring", "Lets this Mac’s mouse and keyboard control other computers.", "Input Monitoring"],
  local_network: ["Local Network", "Finds and connects to computers on the same network.", "Local Network"],
  bluetooth: ["Bluetooth", "Connects to computers over Bluetooth.", "Bluetooth"],
  pasteboard: ["Clipboard", "Syncs text and files you copy, without asking each time.", "Paste from Other Apps"],
};
const set = (node, text) => { if (node.textContent !== text) node.textContent = text; };
const missing = status => status === "denied" || status === "not_determined";

/**
 * @param {object} o
 * @param {(tag: string, attrs?: object, text?: string) => Element} o.el
 * @param {(which: string, button: Element, place: string) => void} o.request
 * @param {(button: Element) => void} o.reveal
 * @param {(button: Element) => void} o.relaunch
 * @param {() => void} o.connect
 */
export function macChecklist({ doc, el, summary, request, reveal, relaunch, connect }) {
  const node = el("div", { class: "onb-mac", "data-macos-guide": true, hidden: true });

  const group = (key, title, tag) => {
    const section = el("section", { class: "panel-group onb-group", "aria-labelledby": `onb-h-${key}`, "data-group": key });
    const head = el("div", { class: "onb-group-head" });
    head.append(el("h3", { class: "group-title", id: `onb-h-${key}` }, title));
    const list = el(tag, { class: "onb-list ui-rows", "data-role": `${key}-list` });
    section.append(head, list);
    return { section, head, list };
  };
  const required = group("required", "Required for mouse and keyboard", "ol");
  required.head.append(summary);
  const other = group("other", "Other permissions", "ul");
  other.head.append(el("p", { class: "onb-note" }, "Each one is only needed for the feature it names."));

  const rows = {};
  for (const [key, [name, why, place]] of Object.entries(ROWS)) {
    const li = el("li", { class: "onb-row", "data-perm": key });
    const info = el("div");
    const reason = el("p", { "data-role": "why" }, why);
    info.append(el("strong", { "data-role": "name" }, name), reason);
    const state = el("span", { class: "onb-state", "data-role": "state" });
    const open = el("button", { type: "button", "data-action": "request", "aria-label": `Open ${name} settings` }, "Open settings");
    open.addEventListener("click", () => request(rows[key].which, open, place));
    li.append(info, state, open);
    rows[key] = { li, reason, state, open, why, which: key };
  }
  // The status of Local Network cannot be read. A computer found on the network is the proof.
  const connectButton = el("button", { type: "button", "data-action": "view-computers" }, "Connect a computer");
  connectButton.addEventListener("click", connect);
  rows.local_network.li.append(connectButton);

  const restart = el("div", { class: "onb-restart", "data-role": "restart", hidden: true });
  const restartText = el("p");
  let actionHome;
  const relaunchButton = el("button", { type: "button", "data-action": "relaunch-app" }, "Restart app");
  relaunchButton.addEventListener("click", () => relaunch(relaunchButton));
  restart.append(restartText);
  required.section.append(restart);

  const help = el("details", { class: "onb-help", "data-role": "macos-help" });
  const revealButton = el("button", { type: "button", "data-action": "reveal-app" }, "Show app in Finder");
  revealButton.addEventListener("click", () => reveal(revealButton));
  const helpActions = el("div", { class: "onb-help-actions" });
  help.append(
    el("summary", {}, "Tetituts missing from a list, or control still not working?"),
    el("p", {}, "Choose Show app in Finder to locate the copy of Tetituts that’s running. In System Settings, use + under the permission list to add that copy."),
    el("p", {}, "If an older copy is listed, remove its entry with − before adding the current copy. Turn the permission on, then restart Tetituts."),
    helpActions,
  );
  node.append(required.section, other.section, help);

  function place(list, keys) {
    const now = [...list.children];
    const next = keys.map(key => rows[key].li);
    if (now.length === next.length && next.every((li, i) => now[i] === li)) return;
    list.replaceChildren(...next);
  }

  function render(perms, { roles, lan, ble, restartReason }) {
    const status = key => perms?.[key] ?? "unknown";
    // Before a role is known, both permissions are part of the feature.
    const wanted = roles.source || roles.target ? roles : { source: true, target: true };
    const needs = macInputNeeds(perms, wanted);
    const before = doc.activeElement;
    const inside = before && node.contains(before);

    const requiredKeys = wanted.source ? ["accessibility", "listen_events"] : ["accessibility"];
    const otherKeys = [...(wanted.source ? [] : ["listen_events"]), "local_network", ...(ble ? ["bluetooth"] : []), "pasteboard"]
      .filter(key => status(key) !== "not_applicable");
    place(required.list, requiredKeys);
    place(other.list, otherKeys);

    const show = (key, state, text, actionable) => {
      const row = rows[key];
      row.state.setAttribute("data-state", state);
      set(row.state, text);
      row.open.hidden = !actionable;
      row.open.classList.remove("ui-primary");
    };
    const label = { granted: "Granted", unknown: "Unknown" };
    // Sending input is listed under Accessibility in System Settings.
    const accessibility = needs.accessibility ? "denied" : status("accessibility");
    rows.accessibility.which = needs.accessibility && !missing(status("accessibility")) ? "post_events" : "accessibility";
    show("accessibility", accessibility, label[accessibility] ?? "Permission needed", accessibility !== "granted");
    for (const key of ["listen_events", "bluetooth", "pasteboard"]) {
      const value = status(key), must = key === "listen_events" && wanted.source;
      show(key, value, label[value] ?? (must ? "Permission needed" : value === "denied" ? "Off" : "Not requested"), value !== "granted");
    }
    set(rows.listen_events.reason, wanted.source ? rows.listen_events.why
      : "Only needed to control other computers from this Mac.");
    const local = status("local_network"), found = lan && local !== "denied";
    show("local_network", found ? "granted" : local, found ? "Working" : { granted: "Granted", denied: "Off", not_determined: "Not requested" }[local] ?? "Not reported by macOS",
      !found && local !== "granted");
    connectButton.hidden = !rows.local_network.open.hidden;
    set(rows.local_network.reason, rows.local_network.why + (!found && local === "unknown" ? " Check it if no computers appear." : ""));

    const next = needs.accessibility ? "accessibility" : needs.monitoring ? "listen_events" : missing(local) && !found ? "local_network" : null;
    if (next) rows[next].open.classList.add("ui-primary");

    const { done, total } = macInputProgress(perms, wanted);
    set(summary, `${done} of ${total} done`);
    summary.setAttribute("data-complete", String(done === total));

    set(restartText, restartReason);
    const home = restartReason ? restart : helpActions;
    if (actionHome !== home) (actionHome = home).append(revealButton, relaunchButton);
    restart.hidden = !restartReason;
    node.hidden = false;

    // Granting a permission removes its button; continue with the next one.
    if (!inside) return;
    const row = Object.values(rows).find(r => r.open === before);
    if (row?.open.hidden) (next ? rows[next].open : row === rows.local_network ? connectButton : help.querySelector("summary")).focus?.();
    else if (before === connectButton && connectButton.hidden) rows.local_network.open.focus?.();
    else if (doc.activeElement !== before) before.focus?.();
  }

  return { node, render };
}

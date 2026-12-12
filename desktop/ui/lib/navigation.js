import { element } from "./dom.js";
import { deviceLabel } from "./device-label.js";
import { formatChord } from "./keyboard.js";
import { localOs } from "./support.js";

// Keep the wide and compact controls on the same list, including live badges.
// Native select must retain focus on change so arrow keys keep working.
export function mountNavigation(doc, show, ctx) {
  const sidebar = doc.querySelector("[data-sidebar]");
  const buttons = [...doc.querySelectorAll("[data-nav]")];
  const el = (tag, attrs, text) => element(doc, tag, attrs, text);
  const compact = el("div", { class: "shell-compact" });
  const picker = el("select", { "aria-label": "Current panel", "data-panel-picker": "" });
  const pending = el("button", { type: "button", "data-pending-files": "" });
  pending.hidden = true;
  compact.append(picker, pending);
  const options = buttons.map(button => {
    const name = button.getAttribute("data-nav");
    const option = el("option", { value: name }, button.textContent);
    button.addEventListener("click", () => show(name));
    picker.append(option);
    return { button, option, name };
  });
  let selected;
  function sync() {
    for (const { button, option, name } of options) {
      const label = button.getAttribute("aria-label") || button.textContent;
      if (label !== option.textContent) option.textContent = label;
      option.hidden = button.hidden && name !== selected;
      option.disabled = option.hidden;
    }
    if (picker.value !== selected) picker.value = selected;
  }
  picker.addEventListener("change", () => {
    if (!show(picker.value)) picker.value = selected;
  });
  pending.addEventListener("click", () => show("transfer", true));
  const session = el("div", { class: "shell-session", "data-session": "" });
  const status = el("strong", { role: "status" });
  const shortcut = el("span", {});
  const action = el("button", { type: "button", "data-session-return": "" });
  session.hidden = true;
  session.append(status, action, shortcut);
  sidebar?.append(compact, session);
  let command;
  action.addEventListener("click", async () => {
    if (!command || action.disabled) return;
    action.disabled = true;
    try {
      await ctx.ipc.invoke(...command);
    } catch (e) {
      ctx.notify(`Could not return control. ${e?.message ?? e}`);
    } finally {
      action.disabled = false;
    }
  });
  function updateSession(s) {
    const owner = s?.controlled_by?.peer;
    const holder = s?.pointer_on;
    const focus = s?.focus;
    const here = holder && holder === s.me?.id;
    const name = id => deviceLabel(s, id, "another device");
    let message = "";
    let label = "";
    command = undefined;
    if (owner) {
      message = `Controlled by ${name(owner)}`;
      label = "Take control";
      command = ["take_over"];
    } else if (holder) {
      message = here ? "Pointer is on this computer" : `Pointer is on ${name(holder)}`;
      if (!here) label = "Bring pointer here";
    } else if (focus?.mode === "remote" && focus.peer) {
      message = `Controlling ${name(focus.peer)}`;
      label = "Return to this computer";
    } else if (focus?.mode === "broadcast") {
      const count = focus.members?.length ?? 0;
      message = count ? `Broadcasting to ${count} device${count === 1 ? "" : "s"}` : "Starting Broadcast";
      label = "Stop Broadcast";
      command = ["broadcast_stop"];
    }
    if (label && !command) command = ["focus_set", { target: { type: "local" } }];
    if (status.textContent !== message) status.textContent = message;
    if (action.textContent !== label) action.textContent = label;
    action.hidden = !command;
    const chord = command ? formatChord(s.settings?.chord, ctx.os ?? localOs()) : "";
    if (shortcut.textContent !== chord) shortcut.textContent = chord;
    shortcut.hidden = !chord;
    session.hidden = !message;
  }
  return {
    select(name) {
      selected = name;
      for (const { button, name: key } of options) {
        if (key === name) button.setAttribute("aria-current", "page");
        else button.removeAttribute("aria-current");
      }
      sync();
    },
    sync,
    update(state, count) {
      pending.hidden = count === 0;
      pending.textContent = `Files (${count})`;
      pending.setAttribute("aria-label", `View ${count} pending transfer${count === 1 ? "" : "s"}`);
      updateSession(state);
      sync();
    },
  };
}

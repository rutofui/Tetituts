import { element, preventRepeatedEnter } from "./dom.js";
import { formatChord } from "./keyboard.js";
import { localOs } from "./support.js";
import { sessionView } from "./session.js";

export const MENUS = { home: "Workspace", transfer: "Sharing", broadcast: "Broadcast", settings: "Settings" };
const parents = { devices: "home", layout: "home", connect: "settings", onboarding: "settings" };
export const parentMenu = name => parents[name] ?? name;

// Arrows move focus within a group. Enter/Space activates the focused button.
// Tab keeps its native behaviour and can always leave either navigation group.
export function navigateGroup(items) {
  const handlers = items.map(({ button }) => {
    function move(e) {
      if (e.altKey || e.metaKey || e.ctrlKey || e.shiftKey || e.isComposing) return;
      const visible = items.map(item => item.button).filter(b => !b.hidden && !b.disabled);
      const i = visible.indexOf(button);
      if (i < 0) return;
      let next;
      switch (e.key) {
        case "Home": next = visible[0]; break;
        case "End": next = visible.at(-1); break;
        case "ArrowLeft": case "ArrowUp": next = visible.at(i - 1); break;
        case "ArrowRight": case "ArrowDown": next = visible[(i + 1) % visible.length]; break;
        default: return;
      }
      e.preventDefault();
      next.focus();
    }
    button.addEventListener("keydown", move);
    return () => button.removeEventListener("keydown", move);
  });
  return () => handlers.forEach(remove => remove());
}

// Keep the compact selector and the four destinations in sync. Changing a
// native select must not move focus while the user is still using arrow keys.
export function mountNavigation(doc, show, ctx) {
  const sidebar = doc.querySelector("[data-sidebar]");
  const menu = sidebar?.querySelector("nav");
  const toolbar = doc.querySelector("[data-toolbar]") ?? sidebar;
  const el = (tag, attrs, text) => element(doc, tag, attrs, text);
  const compact = el("div", { class: "shell-compact" });
  const picker = el("select", { "aria-label": "Current panel", "data-panel-picker": "" });
  const pending = el("button", { type: "button", "data-pending-files": "" });
  pending.hidden = true;
  compact.append(picker, pending);
  sidebar?.append(compact);
  const options = [...doc.querySelectorAll("[data-nav]")].map(button => {
    const name = button.getAttribute("data-nav");
    const option = el("option", { value: name }, button.textContent);
    const choose = () => name === "transfer" && button.hasAttribute("data-pending")
      ? show(name, true, { pending: true }) : show(name);
    button.addEventListener("click", choose);
    picker.append(option);
    return { button, option, name, choose };
  });
  let selected;
  function placeMark() {
    const active = options.find(item => item.name === selected)?.button;
    if (!menu || !active?.offsetWidth) return;
    menu.style.setProperty("--mark-x", active.offsetLeft + active.offsetWidth / 2 + "px");
    menu.style.setProperty("--mark-y", active.offsetTop + active.offsetHeight / 2 + "px");
  }
  const resize = menu && globalThis.ResizeObserver && new ResizeObserver(placeMark);
  resize?.observe(menu);
  function sync() {
    for (const { button, option } of options) {
      const label = button.getAttribute("aria-label") || button.textContent;
      if (label !== option.textContent) option.textContent = label;
    }
    if (picker.value !== selected) picker.value = selected;
  }
  picker.addEventListener("change", () => {
    if (!show(picker.value)) picker.value = selected;
  });
  pending.addEventListener("click", () => show("transfer", true, { pending: true }));

  const head = el("div", { class: "shell-heading" });
  const title = el("h1");
  const back = el("button", { type: "button", "aria-label": "Back", "data-back": "", "data-tooltip": "Back to previous view" }, "Back");
  back.hidden = true;
  back.addEventListener("click", () => ctx.back());
  const views = el("nav", { class: "shell-views" });
  const sub = Object.entries({
    home: "Home", devices: "Devices", layout: "Arrange displays",
    settings: "General", onboarding: "System permissions", connect: "Network",
  }).map(([name, text]) => {
    const button = el("button", { type: "button", "data-view": name }, text);
    button.addEventListener("click", () => show(name));
    views.append(button);
    return { button, name };
  });
  head.append(back, title, views);
  const stopMainKeys = navigateGroup(options);
  const stopViewKeys = navigateGroup(sub);
  const session = el("div", { class: "shell-session", "data-session": "" });
  const status = el("strong", { role: "status" });
  const shortcut = el("span", { "data-session-shortcut": "" });
  const action = el("button", { type: "button", "data-session-return": "" });
  const check = el("button", { type: "button", "data-check-session": "" }, "Check status");
  const progress = el("span", { role: "status", "data-session-progress": "" });
  session.hidden = check.hidden = progress.hidden = true;
  session.append(status, progress, shortcut, action, check);
  toolbar?.append(head, session);
  let view, shortcutFailure, current;
  const shortcutKey = state => JSON.stringify([state?.controlled_by?.peer, state?.shared_controllers, state?.settings?.chord]);
  function clearShortcutFailure() {
    if (shortcutFailure) ctx.dismiss_notice(shortcutFailure.notice);
    shortcutFailure = null;
  }
  action.addEventListener("keydown", preventRepeatedEnter);
  action.addEventListener("click", () => ctx.recover());
  check.addEventListener("click", () => ctx.recheck());
  function updateSession() {
    if (!view) return;
    const busy = ctx.pendingControl();
    if (status.textContent !== view.message) status.textContent = view.message;
    if (action.textContent !== view.label) action.textContent = view.label;
    action.hidden = !view.command;
    // Preserve keyboard focus while an in-flight recovery blocks a second request.
    if (busy?.recovering && !busy.expired) action.setAttribute("aria-disabled", "true");
    else action.removeAttribute("aria-disabled");
    const chord = current?.settings?.chord;
    shortcut.hidden = !view.command || !chord;
    const hint = shortcutFailure ? "Shortcut unavailable · Use the tray" : formatChord(chord, ctx.os ?? localOs());
    if (shortcut.textContent !== hint) shortcut.textContent = hint;
    check.hidden = view.kind !== "unknown" && !busy?.expired;
    progress.hidden = !busy;
    const text = busy?.expired ? "Still waiting for confirmation." : busy?.label ?? "";
    if (progress.textContent !== text) progress.textContent = text;
    session.hidden = !busy && (!current || view.kind === "local");
  }
  return {
    select(name, canGoBack) {
      selected = parentMenu(name);
      for (const { button, name: key } of options) {
        if (key === selected) button.setAttribute("aria-current", "page");
        else button.removeAttribute("aria-current");
      }
      for (const { button, name: key } of sub) {
        // The permissions tab is independently omitted on platforms without actionable grants.
        const visible = parentMenu(key) === selected && !(key === "onboarding" && button.hasAttribute("data-unavailable"));
        button.hidden = !visible;
        if (key === name) button.setAttribute("aria-current", "page");
        else button.removeAttribute("aria-current");
      }
      back.hidden = !canGoBack;
      title.textContent = MENUS[selected];
      views.hidden = !["home", "settings"].includes(selected);
      views.setAttribute("aria-label", MENUS[selected] + " views");
      placeMark();
      sync();
    },
    stop() {
      resize?.disconnect();
      stopMainKeys();
      stopViewKeys();
      for (const { button, choose } of options) button.removeEventListener("click", choose);
      for (const part of [compact, head, session]) part.remove?.();
    },
    sync,
    updateSession,
    shortcutFailed(message) {
      // Global shortcut registration belongs only to the incoming session.
      if (view?.kind !== "incoming") return;
      shortcutFailure = { key: shortcutKey(current), notice: ctx.notify(message) };
      updateSession();
    },
    shortcutRestored() { clearShortcutFailure(); updateSession(); },
    update(state, count) {
      if (shortcutFailure && shortcutFailure.key !== shortcutKey(state)) clearShortcutFailure();
      current = state;
      view = sessionView(state, ctx.os);
      pending.hidden = count === 0;
      pending.textContent = `Sharing (${count})`;
      pending.setAttribute("aria-label", `View ${count} pending transfer${count === 1 ? "" : "s"}`);
      updateSession();
      sync();
    },
  };
}

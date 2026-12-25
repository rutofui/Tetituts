import { element, liveStatus, preventRepeatedEnter } from "./dom.js";
import { formatChord, isComposingKey, matchesReturnChord, modifierLabels } from "./keyboard.js";
import { sessionOs } from "./support.js";
import { sessionView } from "./session.js";
import { needsAction } from "./transfers.js";

export const MENUS = { home: "Workspace", transfer: "Sharing", broadcast: "Broadcast", settings: "Settings" };
const parents = { devices: "home", layout: "home", connect: "home", onboarding: "settings" };
export const parentMenu = name => parents[name] ?? name;
// Settings has several pages in one panel. Each has its own tab.
export const settingsView = page => page && page !== "general" ? "settings/" + page : "settings";

// Arrows move focus within a group. Enter/Space activates the focused button.
// Tab keeps its native behaviour and can always leave either navigation group.
export function navigateGroup(items) {
  const handlers = items.map(({ button }) => {
    function move(e) {
      if (e.altKey || e.metaKey || e.ctrlKey || e.shiftKey || e.defaultPrevented || isComposingKey(e)) return;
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
    // Main destinations come from index.html, outside the element helper.
    button.addEventListener("keydown", preventRepeatedEnter);
    button.addEventListener("click", choose);
    picker.append(option);
    return { button, option, name, choose };
  });
  // Ctrl+1 to Ctrl+4 open the menus in order and Ctrl+comma opens Settings,
  // with Cmd instead of Ctrl on a Mac. The names are in each menu's tooltip.
  const mac = ctx.os === "macos";
  for (const [i, { button, name }] of options.entries()) {
    const keys = [String(i + 1), ...(name === "settings" ? [","] : [])];
    button.setAttribute("aria-keyshortcuts", keys.map(key => `${mac ? "Meta" : "Control"}+${key}`).join(" "));
    button.setAttribute("data-tooltip", keys.map(key => `${modifierLabels(ctx.os)[mac ? "meta" : "ctrl"]} + ${key}`).join(" or "));
  }
  function openMenu(event) {
    if (event.defaultPrevented || event.repeat || event.altKey || event.shiftKey || isComposingKey(event) ||
        !event[mac ? "metaKey" : "ctrlKey"] || event[mac ? "ctrlKey" : "metaKey"]) return;
    const item = options.find((_, i) => event.code === `Digit${i + 1}`) ??
      (event.key === "," ? options.find(({ name }) => name === "settings") : null);
    if (!item || sidebar?.hasAttribute("inert") || matchesReturnChord(event, current?.settings?.chord)) return;
    event.preventDefault();
    // The focused control may be in the panel that is now hidden.
    if (item.choose()) (item.button.getClientRects?.().length === 0 ? picker : item.button).focus?.({ preventScroll: true });
  }
  doc.addEventListener("keydown", openMenu);
  let selected;
  // A width or height change can hide the focused navigation control.
  // Some WebViews blur it before reporting the resize, others afterwards.
  function restoreNavigationFocus(from) {
    const compactItem = from === picker || from === pending;
    if (!compactItem && !options.some(item => item.button === from)) return;
    if (doc.hasFocus?.() === false || from.getClientRects?.().length !== 0) return;
    const name = from === pending ? "transfer" : selected;
    const target = compactItem ? options.find(item => item.name === name)?.button : picker;
    if (target?.getClientRects?.().length) target.focus({ preventScroll: true });
  }
  function leavingNavigation(event) {
    if (!event.relatedTarget) restoreNavigationFocus(event.target);
  }
  sidebar?.addEventListener("focusout", leavingNavigation);
  function placeMark() {
    const active = options.find(item => item.name === selected)?.button;
    if (!menu || !active?.offsetWidth) return;
    menu.style.setProperty("--mark-x", active.offsetLeft + active.offsetWidth / 2 + "px");
    menu.style.setProperty("--mark-y", active.offsetTop + active.offsetHeight / 2 + "px");
  }
  const resize = menu && globalThis.ResizeObserver && new ResizeObserver(() => {
    placeMark();
    restoreNavigationFocus(doc.activeElement);
  });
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
  let waiting = 0, ongoing = null;
  pending.addEventListener("click", () => show("transfer", true, waiting || !ongoing ? { pending: true } : { transfer: ongoing.offer }));
  // Count decisions first. Work under way needs no answer, but it must stay
  // visible before someone disconnects, sleeps or quits.
  function setTransfers(transfers, running) {
    waiting = (transfers ?? []).filter(needsAction).length;
    ongoing = running;
    const button = options.find(item => item.name === "transfer")?.button;
    const label = [waiting && `${waiting} pending transfer${waiting === 1 ? "" : "s"}`,
      running && `${running.count} in progress`].filter(Boolean).join(", ");
    if (button) {
      if (waiting) button.setAttribute("data-pending", String(waiting));
      else button.removeAttribute("data-pending");
      if (running) button.setAttribute("data-running", running.percent === null ? "…" : `${running.percent}%`);
      else button.removeAttribute("data-running");
      button.style.setProperty?.("--share", String((running?.percent ?? 100) / 100));
      if (label) button.setAttribute("aria-label", `Sharing, ${label}`);
      else button.removeAttribute("aria-label");
    }
    if (!label && doc.activeElement === pending) picker.focus?.({ preventScroll: true });
    pending.hidden = !label;
    const text = waiting ? `Sharing (${waiting})` : `Sharing · ${running?.percent == null ? "…" : `${running.percent}%`}`;
    if (label && pending.textContent !== text) pending.textContent = text;
    pending.setAttribute("aria-label", waiting ? `${text} · Review pending transfer${waiting === 1 ? "" : "s"}` : `Sharing, ${label}`);
    sync();
  }

  const head = el("div", { class: "shell-heading" });
  const title = el("h1");
  const back = el("button", { type: "button", "aria-label": "Back", "data-back": "", "data-tooltip": "Back to previous view" }, "Back");
  back.hidden = true;
  back.addEventListener("click", () => ctx.back());
  const views = el("nav", { class: "shell-views" });
  const sub = Object.entries({
    home: "Home", devices: "Devices", layout: "Arrange displays", connect: "Connect a computer",
    settings: "General", "settings/input": "Mouse & keyboard", onboarding: "System permissions",
    "settings/network": "Network", "settings/advanced": "Advanced",
  }).map(([name, text]) => {
    const button = el("button", { type: "button", "data-view": name }, text);
    const [panel, page] = name.split("/");
    // Choosing this view is the request to connect. Selecting it again is not.
    button.addEventListener("click", () => show(panel, false, { page, start: name === "connect" && !button.hasAttribute("aria-current") }));
    views.append(button);
    return { button, name };
  });
  const permissionTab = sub.find(item => item.name === "onboarding").button;
  let permissionsAvailable = true;
  function syncPermissionTab() {
    // Keep the user's current view until they leave it, even if the last
    // permission was just granted. Other views can omit the extra tab.
    const available = permissionsAvailable || permissionTab.hasAttribute("aria-current");
    if (available) permissionTab.removeAttribute("data-unavailable");
    else permissionTab.setAttribute("data-unavailable", "");
    if (!available && doc.activeElement === permissionTab) {
      sub.find(item => item.button.hasAttribute("aria-current"))?.button.focus?.({ preventScroll: true });
    }
    permissionTab.hidden = selected !== "settings" || !available;
  }
  head.append(back, title, views);
  const stopMainKeys = navigateGroup(options);
  const stopViewKeys = navigateGroup(sub);
  const session = el("div", { class: "shell-session", "data-session": "" });
  const status = el("strong", { ...liveStatus });
  const shortcut = el("span", { "data-session-shortcut": "" });
  const action = el("button", { type: "button", class: "ui-primary", "data-session-return": "" });
  const check = el("button", { type: "button", "data-check-session": "" }, "Check status");
  const progress = el("span", { ...liveStatus, "data-session-progress": "" });
  session.hidden = check.hidden = progress.hidden = true;
  session.append(status, progress, shortcut, action, check);
  toolbar?.append(head, session);
  let view, shortcutFailure, current;
  const shortcutKey = state => JSON.stringify([
    state?.controlled_by?.peer, !!state?.controlled_by?.broadcast,
    state?.peers?.find(p => p.id === state?.controlled_by?.peer)?.session,
    state?.shared_controllers, state?.settings?.chord,
  ]);
  function clearShortcutFailure() {
    if (shortcutFailure) ctx.dismiss_notice(shortcutFailure.notice);
    shortcutFailure = null;
  }
  // Native Wayland windows do not receive the plugin's X11 grabs. Keep
  // outbound shortcuts in the capture backend and only handle incoming
  // sessions here, before a focused dialog or editor consumes the key.
  const inWindow = () => view?.kind === "incoming" && current?.backends?.session === "wayland";
  // Mutter can reserve Ctrl+Alt+Shift+Escape and deliver only the Escape
  // release. Accept that release solely after a modifier in this incoming
  // session. Any intervening key, including a normal Escape press, disarms it.
  let escapeSession;
  const disarmEscape = () => { escapeSession = null; };
  function takeBack(event) {
    if (!inWindow() || !event.isTrusted) return;
    const pending = escapeSession;
    disarmEscape();
    if (event.type === "keyup") {
      if (!pending || pending !== shortcutKey(current) || event.code !== "Escape" ||
          !event.ctrlKey || !event.altKey || !event.shiftKey || event.metaKey) return;
    } else if (!isComposingKey(event) && /^(Control|Alt|Shift)(Left|Right)$/.test(event.code)) {
      escapeSession = shortcutKey(current);
      return;
    }
    if (!matchesReturnChord(event, current.settings?.chord)) return;
    event.preventDefault();
    event.stopImmediatePropagation();
    if (!event.repeat) ctx.recover();
  }
  doc.addEventListener("keydown", takeBack, true);
  doc.addEventListener("keyup", takeBack, true);
  doc.defaultView?.addEventListener?.("blur", disarmEscape);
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
    const keys = formatChord(chord, sessionOs(current?.backends, ctx.os));
    const hint = shortcutFailure ? "Shortcut unavailable" : inWindow() && keys ? `In this window · ${keys}` : keys;
    if (shortcut.textContent !== hint) shortcut.textContent = hint;
    check.hidden = view.kind !== "unknown" && !busy?.expired;
    progress.hidden = !busy;
    const text = busy?.expired ? "Still waiting for confirmation." : busy?.label ?? "";
    if (progress.textContent !== text) progress.textContent = text;
    session.hidden = !busy && (!current || view.kind === "local");
  }
  return {
    select(name, canGoBack, page) {
      selected = parentMenu(name);
      const current = name === "settings" ? settingsView(page) : name;
      for (const { button, name: key } of options) {
        if (key === selected) button.setAttribute("aria-current", "page");
        else button.removeAttribute("aria-current");
      }
      for (const { button, name: key } of sub) {
        if (button !== permissionTab) button.hidden = parentMenu(key.split("/")[0]) !== selected;
        if (key === current) button.setAttribute("aria-current", "page");
        else button.removeAttribute("aria-current");
      }
      syncPermissionTab();
      back.hidden = !canGoBack;
      title.textContent = MENUS[selected];
      views.hidden = !["home", "settings"].includes(selected);
      views.setAttribute("aria-label", MENUS[selected] + " views");
      placeMark();
      sync();
    },
    setPermissionAvailability(available) {
      if (permissionsAvailable === available) return;
      permissionsAvailable = available;
      syncPermissionTab();
    },
    stop() {
      resize?.disconnect();
      sidebar?.removeEventListener("focusout", leavingNavigation);
      doc.removeEventListener("keydown", openMenu);
      doc.removeEventListener("keydown", takeBack, true);
      doc.removeEventListener("keyup", takeBack, true);
      doc.defaultView?.removeEventListener?.("blur", disarmEscape);
      stopMainKeys();
      stopViewKeys();
      for (const { button, choose } of options) {
        button.removeEventListener("keydown", preventRepeatedEnter);
        button.removeEventListener("click", choose);
      }
      for (const part of [compact, head, session]) part.remove?.();
    },
    sync,
    setTransfers,
    updateSession,
    shortcutFailed(message) {
      // Global shortcut registration belongs only to the incoming session.
      if (view?.kind !== "incoming" || inWindow()) return;
      shortcutFailure = { key: shortcutKey(current), notice: ctx.notify(message) };
      updateSession();
    },
    shortcutRestored() { clearShortcutFailure(); updateSession(); },
    update(state) {
      if (shortcutFailure && shortcutFailure.key !== shortcutKey(state)) clearShortcutFailure();
      current = state;
      view = sessionView(state, ctx.os);
      if (escapeSession && (!inWindow() || shortcutKey(state) !== escapeSession)) disarmEscape();
      updateSession();
      sync();
    },
  };
}

import { KEY_LABELS, isSinglePress, modifierLabels, onTextKey } from "../lib/keyboard.js";
import { captureFailed, captureIssue, WAYLAND_REMOTE_UNAVAILABLE } from "../lib/control.js";
import { helpButton } from "../lib/help.js";
import { settingsView } from "../lib/navigation.js";
import { localAddressList, TS_TEXT } from "../lib/discovery.js";
import { waitForRead } from "../lib/ipc.js";
import { listenerRecovery } from "../lib/state.js";
import { element, listenerScope, liveError, liveStatus } from "../lib/dom.js";
import { shortcutRecorder } from "../lib/recorder.js";
import { createSettingsDraft, displayFolder, patchKey } from "../lib/settings.js";
import { supportFor, sessionOs, matrixOs, availableBackends, bluetoothHint, supportNotice, LABEL_UNVERIFIED, LABEL_NOT_IN_BUILD, LABEL_NOT_DONE } from "../lib/support.js";
import { addDiagnosticActions } from "./settings/diagnostics.js";
import { createAppUpdates } from "./settings/updates.js";

export { validateSettings } from "../lib/settings.js";

const MODS = ["ctrl", "alt", "shift", "meta"];
const INTEGRATIONS = [
  ["drag_native", "Drag files between computers"],
  ["ble", "Bluetooth"],
  ["wayland", "Wayland"],
];

export const PAGES = ["general", "input", "network", "advanced"];
// These wait for their own Save, because a half-typed value must not be applied.
// Everything else takes effect as soon as it changes.
const TYPED = { name: "Computer name", port: "Connection port", chord: "Return shortcut" };
const CONFIRM_MS = 5000;
const UNCONFIRMED = "Couldn’t confirm this change yet. The last saved value is shown.";

const errText = (e) => e?.message ?? String(e);
const rowKey = key => key.replace(/^exp_/, "");

export function mount(root, ctx) {
  const doc = root.ownerDocument;
  const el = element.bind(null, doc);
  const subscriptions = listenerScope();
  const { on } = subscriptions;

  let alive = true;
  const isAlive = () => alive;
  // Writes go out one at a time. The queue holds settings, not values: a setting
  // is read when its turn comes, so quick changes end on the last choice.
  let pendingSave = null;
  const queue = [];
  const uncertain = new Map(); // setting -> the write that was never answered
  let loadingSettings = false;
  const savingKey = () => pendingSave?.key ?? null;
  const saving = () => pendingSave !== null || queue.length > 0;
  let actual = ctx.state?.get?.()?.me;
  let bindError = "";
  const listenerRetry = listenerRecovery(ctx, showListener);
  let picking = false;
  let relaunching = false;
  let appUpdates = null;
  const restartPending = () => relaunching || !!appUpdates?.installing();
  let support = ctx.state?.get?.()?.support;
  let backends = ctx.state?.get?.()?.backends;

  // ---- DOM ----
  const form = el("div", { class: "settings-form" });
  // The shell shows one page at a time as a tab beside System permissions.
  const pages = Object.fromEntries(PAGES.map(name =>
    [name, el("div", { class: "settings-page", "data-page": name, hidden: "" })]));
  let page = "general";
  pages[page].hidden = false;
  const group = (icon, title, parent) => {
    const id = `settings-group-${icon}`;
    const section = el("section", { class: "panel-group", "aria-labelledby": id });
    section.append(el("h2", { id, class: "group-title", "data-icon": icon }, title));
    parent.append(section);
    return section;
  };
  const load = el("div", { class: "settings-load panel-group", hidden: "" });
  const loadStatus = el("p", { ...liveStatus, "data-role": "settings-load-status", id: "settings-load-status" });
  const reload = el("button", { type: "button", "data-action": "reload-settings", "aria-describedby": "settings-load-status" }, "Reload settings");
  load.append(loadStatus, reload);
  form.append(load, ...Object.values(pages));
  const errs = {};
  const rows = {};
  const controls = {};
  const supports = {};
  const featureNames = {};
  const hardware = group("status", "Support status", pages.advanced);
  hardware.setAttribute("data-role", "hardware-checks");
  const pendingFeatures = el("p", { class: "settings-hint" });
  hardware.append(pendingFeatures, helpButton(doc, ctx, "experimental", "Bluetooth, Wayland and the tray"));
  const row = (section, key, label, control, withSupport, forId) => {
    const r = el("div", { class: "settings-row" });
    const l = forId ? el("label", { for: forId }, label) : el("span", { class: "settings-label" }, label);
    r.append(l, control);
    if (withSupport) {
      const id = `settings-support-${key}`;
      featureNames[key] = label;
      supports[key] = el("span", { id, class: "ui-badge", "data-support": key });
      control.setAttribute("aria-describedby", id);
      r.append(supports[key]);
    }
    errs[key] = el("p", { id: `settings-error-${key}`, class: "settings-error", "data-error": key, ...liveError });
    r.append(errs[key]);
    section.append(r);
    return (rows[key] = r);
  };
  const editors = {};
  // Save and Cancel appear only while the typed value differs from the saved one.
  const editor = (key, before) => {
    const name = TYPED[key].toLowerCase();
    const box = el("span", { class: "settings-editor", role: "group", "aria-label": `Unsaved ${name}` });
    const save = el("button", { type: "button", class: "ui-primary", "data-action": `save-${key}`, "data-save": "", "aria-label": `Save ${name}` }, "Save");
    const cancel = el("button", { type: "button", "data-action": `cancel-${key}`, "aria-label": `Cancel changes to ${name}` }, "Cancel");
    box.append(save, cancel);
    box.hidden = true;
    rows[key].append(box);
    editors[key] = { box, save, cancel };
    on(save, "click", e => { if (!(e.detail > 1)) commit(key); });
    on(cancel, "click", () => cancelEdit(key));
  };
  const input = (field, type, id = `settings-${field}`) => {
    const c = el("input", { type, "data-field": field, id });
    if (type === "checkbox") {
      c.classList.add("ui-switch");
      c.setAttribute("role", "switch");
    }
    return (controls[field] = c);
  };
  const checkbox = (field, id) => input(field, "checkbox", id);
  const line = (section, key, label, type, withSupport) => row(section, key, label, input(key, type), withSupport, `settings-${key}`);

  const os = sessionOs(backends, ctx.os);
  const device = group("computer", "This computer", pages.general);
  line(device, "name", "Computer name", "text");
  editor("name");
  const network = group("network", "Incoming connections", pages.network);
  const incoming = line(network, "listening", "Accept incoming connections", "checkbox");
  const port = line(network, "port", "Connection port", "number");
  const portNote = el("p", { class: "settings-hint", "data-role": "port-note", id: "settings-port-note" },
    "After you change the port, other computers must reconnect using the new port.");
  portNote.hidden = true;
  editor("port");
  port.append(portNote);
  controls.port.setAttribute("min", "1");
  controls.port.setAttribute("max", "65535");
  const listener = el("p", { id: "settings-listener", class: "settings-hint", "data-role": "listener", ...liveStatus });
  controls.listening.setAttribute("aria-describedby", "settings-listener");
  const retry = el("button", { type: "button", "data-action": "retry-listener" }, "Retry listening");
  retry.hidden = true;
  const listenerHelp = helpButton(doc, ctx, "listening", "incoming connections");
  listenerHelp.hidden = true;
  incoming.append(listener, retry, listenerHelp);
  const reach = group("route", "Addresses and other networks", pages.network);
  const addresses = localAddressList(doc, ctx.notify, ctx.toast);
  const tailnet = el("p", { "data-role": "tailscale" });
  const openConnect = el("button", { type: "button", "data-action": "open-connect" }, "Connect a computer");
  on(openConnect, "click", () => ctx.show("connect"));
  const checkAddress = el("button", { type: "button", "data-action": "check-address" }, "Check a connection");
  on(checkAddress, "click", () => ctx.show("connect", { manual: true }));
  const reachActions = el("div", { class: "settings-reach" });
  reachActions.append(openConnect, checkAddress);
  reach.append(addresses.root, tailnet, el("p", { class: "settings-hint" },
    "Connect a computer can also use an address, Tailscale or Bluetooth. If a computer doesn’t answer, check its address."), reachActions);
  function showNetwork(state) {
    addresses.update(state?.me);
    const tailscale = state?.me?.tailscale;
    const own = tailscale?.state === "running" ? tailscale.addresses ?? [] : [];
    const text = [TS_TEXT[tailscale?.state] ?? TS_TEXT.unknown, ...own].join(" · ");
    if (tailnet.textContent !== text) tailnet.textContent = text;
  }
  const startup = line(device, "autostart", "Launch Tetituts at sign-in", "checkbox");
  startup.append(el("p", { class: "settings-hint", id: "settings-startup-note" },
    os === "linux"
      ? "Closing the window keeps Tetituts in the system tray when available. Without a tray, closing the window quits Tetituts."
      : `Closing the window keeps Tetituts in the ${os === "macos" ? "menu bar" : "system tray"}.`));
  controls.theme = el("select", { "data-field": "theme", id: "settings-theme" });
  for (const [value, label] of [["system", "System"], ["light", "Light"], ["dark", "Dark"]]) controls.theme.append(el("option", { value }, label));
  row(device, "theme", "Theme", controls.theme, false, "settings-theme");
  const loginHint = el("p", { class: "settings-hint", id: "settings-login-status", ...liveStatus, "data-state": "error" });
  const retryLogin = el("button", { type: "button", "data-action": "retry-autostart",
    "aria-describedby": "settings-login-status" }, "Retry launch at sign-in");
  loginHint.hidden = retryLogin.hidden = true;
  startup.append(loginHint, retryLogin);
  controls.autostart.setAttribute("aria-describedby", "settings-startup-note settings-login-status");
  let loginError = "";
  let retryingLogin = false;
  function showLogin() {
    const focused = doc.activeElement === retryLogin;
    if (loginHint.textContent !== loginError) loginHint.textContent = loginError;
    loginHint.hidden = retryLogin.hidden = !loginError || startup.hidden;
    retryLogin.disabled = saving() || restartPending() || !draft.latest;
    if (retryingLogin) retryLogin.setAttribute("aria-disabled", "true");
    else retryLogin.removeAttribute("aria-disabled");
    if (focused && retryLogin.hidden) controls.autostart.focus?.({ preventScroll: true });
  }
  on(retryLogin, "click", async () => {
    if (!alive || retryLogin.hidden || retryLogin.disabled || retryingLogin || restartPending()) return;
    retryingLogin = true;
    retryLogin.setAttribute("aria-busy", "true");
    showLogin();
    try {
      await ctx.ipc.invoke("retry_autostart");
      if (alive) {
        loginError = "";
        ctx.toast?.("Launch at sign-in updated.");
      }
    } catch (e) {
      if (alive && loginError) loginError = errText(e);
    } finally {
      retryingLogin = false;
      retryLogin.removeAttribute("aria-busy");
      if (alive) showLogin();
    }
  });

  const control = group("input", "Using several computers", pages.input);
  line(control, "controller", "Control other computers", "checkbox", true)
    .append(el("p", { class: "settings-hint", id: "settings-controller-note" }, "Use this computer’s mouse and keyboard on your other computers."));
  controls.controller.setAttribute("aria-describedby", "settings-controller-note settings-support-controller");
  const captureHint = el("span", { id: "settings-capture", ...liveStatus });
  const retryCapture = el("button", { type: "button", "data-action": "retry-capture",
    "aria-describedby": "settings-capture" }, "Retry input capture");
  const captureRow = el("div", { class: "settings-capture", hidden: "" });
  captureRow.append(captureHint, retryCapture, helpButton(doc, ctx, "control", "mouse and keyboard control"));
  control.append(captureRow);
  let captureState = ctx.state?.get?.();
  let retryingCapture = false;
  let captureError = "";
  function showCapture(state) {
    const focused = doc.activeElement === retryCapture;
    if (captureState?.capture !== state?.capture) captureError = "";
    captureState = state;
    const issue = captureIssue(state);
    const blocked = state?.session_blocked;
    const message = captureError || (blocked ? "Input capture needs an active, unlocked desktop." : issue);
    if (captureHint.textContent !== message) captureHint.textContent = message;
    captureRow.hidden = !issue;
    retryCapture.hidden = !captureFailed(state);
    if (retryingCapture || blocked || restartPending()) retryCapture.setAttribute("aria-disabled", "true");
    else retryCapture.removeAttribute("aria-disabled");
    if (focused && (captureRow.hidden || retryCapture.hidden)) controls.controller.focus?.();
  }
  showNetwork(captureState);
  on(retryCapture, "click", async () => {
    if (!alive || retryingCapture || restartPending() || !captureFailed(captureState) || captureState.session_blocked) return;
    retryingCapture = true;
    captureError = "";
    retryCapture.setAttribute("aria-busy", "true");
    showCapture(captureState);
    try {
      await ctx.ipc.invoke("retry_capture");
    } catch (e) {
      if (alive && captureFailed(captureState)) captureError = `Could not retry input capture. ${errText(e)}`;
    } finally {
      retryingCapture = false;
      retryCapture.removeAttribute("aria-busy");
      if (alive) showCapture(captureState);
    }
  });
  showCapture(captureState);
  const pointer = line(control, "shared_pointer", "Shared pointer", "checkbox", true);
  const pointerNote = el("p", { class: "settings-hint", "data-role": "shared-pointer-note", id: "settings-shared_pointer-note" });
  const pointerHelp = el("details", { class: "settings-learn" });
  pointerHelp.append(el("summary", { "aria-label": "Learn more about the shared pointer" }, "Learn more"));
  pointer.append(pointerHelp);
  let sharedOff;
  function showPointerAvailability() {
    const disabled = sessionOs(backends, os) === "linux";
    if (disabled !== sharedOff) {
      sharedOff = disabled;
      pointerHelp.hidden = disabled;
      pointerNote.textContent = disabled ? "Use Mouse & keyboard on Linux. Shared pointer requires macOS or Windows on both computers."
        : "Only one cursor stays visible. Any connected mouse or keyboard can control it. Turn this on and connect every computer to every other, with control allowed in both directions. Use Broadcast separately to send input to several computers at once.";
      (disabled ? pointer : pointerHelp).append(pointerNote);
      controls.shared_pointer.setAttribute("aria-describedby", disabled
        ? "settings-shared_pointer-note" : "settings-support-shared_pointer settings-shared_pointer-note");
    }
  }
  showPointerAvailability();
  const modLabels = modifierLabels(os);
  const shortcut = el("details", { class: "settings-shortcut" });
  const shortcutSummary = el("summary");
  const keycaps = el("span", { class: "settings-keycaps", "aria-hidden": "true" });
  shortcutSummary.append(keycaps, el("span", { class: "settings-edit-key" }, " Edit"));
  const recordBox = el("div", { class: "settings-record" });
  const recordButton = el("button", { type: "button", "data-action": "record-shortcut", "aria-describedby": "settings-record-status" });
  const recordStatus = el("p", { class: "settings-hint", id: "settings-record-status", ...liveStatus });
  recordBox.append(recordButton, recordStatus);
  const chordBox = el("span", { class: "settings-chord", role: "group", "aria-label": "Choose the keys of the return shortcut" });
  for (const m of MODS) {
    const lab = el("label");
    const cb = (controls[`chord_${m}`] = el("input", { type: "checkbox", "data-field": `chord_${m}`, id: `settings-chord_${m}` }));
    lab.append(cb, el("span", {}, modLabels[m]));
    chordBox.append(lab);
  }
  controls.chord_key = el("select", { "data-field": "chord_key", id: "settings-chord_key", "aria-label": "Main key for the return shortcut" });
  const shortcutNote = el("p", { class: "settings-hint", id: "settings-chord-note" },
    "When receiving input on Wayland, press the shortcut with the Tetituts window active or choose Take back control. When controlling another computer, press it to return here.");
  let shortcutOptions;
  function updateSessionControls() {
    shortcutNote.hidden = backends?.session !== "wayland";
    for (const item of [shortcutSummary, controls.chord_key]) {
      if (shortcutNote.hidden) item.removeAttribute("aria-describedby");
      else item.setAttribute("aria-describedby", "settings-chord-note");
    }
    const excluded = backends?.unsupported_return_keys ?? [];
    const signature = JSON.stringify(excluded);
    if (signature !== shortcutOptions) {
      shortcutOptions = signature;
      const key = controls.chord_key.value;
      controls.chord_key.replaceChildren(...Array.from(KEY_LABELS)
        .filter(([value]) => !excluded.includes(value))
        .map(([value, label]) => el("option", { value }, label)));
      if (key && !excluded.includes(key)) controls.chord_key.value = key;
    }
    startup.hidden = !!backends?.named_profile;
  }
  updateSessionControls();
  chordBox.append(controls.chord_key);
  shortcut.append(shortcutSummary, recordBox, el("p", { class: "settings-hint" }, "Or choose the keys:"), chordBox);
  row(group("shortcut", "Return shortcut", pages.input), "chord", "Press this to bring the pointer and keyboard back to this computer", shortcut);
  editor("chord");
  rows.chord.append(shortcutNote);
  function showShortcut() {
    const keys = MODS.filter(m => controls["chord_" + m].checked).map(m => modLabels[m]);
    keys.push(KEY_LABELS.get(controls.chord_key.value) ?? "Choose a key");
    const label = keys.join(" + ") + " Edit return shortcut";
    shortcutSummary.setAttribute("aria-label", label);
    drawKeys(keys);
  }
  let drawnKeys = "";
  function drawKeys(keys) {
    if (drawnKeys === keys.join("\n")) return;
    drawnKeys = keys.join("\n");
    keycaps.replaceChildren(...keys.map((key, i) => {
      const cap = el("kbd", {}, key);
      if (i === 0) return cap;
      const pair = el("span");
      pair.append(el("span", {}, " + "), cap);
      return pair;
    }));
  }
  const recorder = shortcutRecorder({
    doc, button: recordButton, status: recordStatus, os, listen: on,
    excluded: () => backends?.unsupported_return_keys ?? [],
    show(held) {
      if (held) drawKeys([...MODS.filter(m => held[m]).map(m => modLabels[m]), "…"]);
      else showShortcut();
    },
    take(chord, label) {
      const fields = [...MODS.map(m => `chord_${m}`), "chord_key"];
      for (const m of MODS) controls[`chord_${m}`].checked = chord[m];
      controls.chord_key.value = chord.key;
      // Pin every part, so a snapshot can't mix the old shortcut with the new one.
      for (const field of fields) draft.edit(field, savingKey());
      markEdited("chord_key");
      return draft.edited("chord") ? `${label} is ready. Save to use it.` : `${label} is already the return shortcut.`;
    },
  });
  on(shortcut, "toggle", () => { if (!shortcut.open) recorder.stop(); });
  on(shortcut, "keydown", e => {
    if (!isSinglePress(e, "Escape") || !shortcut.open) return;
    e.stopPropagation();
    cancelEdit("chord");
  });

  const files = group("folder", "Incoming files", pages.general);
  const dirVal = el("output", { class: "settings-dir", "data-field": "receive_dir", id: "settings-receive_dir", tabindex: "0", dir: "ltr" });
  const pick = el("button", { type: "button", "data-action": "pick-dir" }, "Choose folder");
  const dirBox = el("span", { class: "settings-folder" });
  dirBox.append(dirVal, pick);
  row(files, "receive_dir", "Destination folder", dirBox, false, "settings-receive_dir");
  const accept = line(files, "auto_accept_files", "Accept files automatically", "checkbox", true);
  accept.append(el("p", { class: "settings-hint", id: "accept-risk", "data-role": "accept-warning" },
    "Paired computers with file access can save files here without asking first."));
  controls.auto_accept_files.setAttribute("aria-describedby", "accept-risk settings-support-auto_accept_files");

  const integrations = group("integrations", "Experimental features", pages.advanced);
  const diagnostics = group("info", "Diagnostics", pages.advanced);
  line(diagnostics, "diagnostics", "Keep a local diagnostics log", "checkbox");
  diagnostics.append(el("p", { class: "settings-hint" },
    "Event codes stay on this computer. The log uses up to 2 MiB and excludes input, names and addresses."));
  addDiagnosticActions(diagnostics, ctx, { el, on, alive: isAlive });
  appUpdates = createAppUpdates(group("update", "App updates", pages.general), ctx, {
    el, subscriptions, os,
    alive: isAlive,
    panelHidden: () => root.hidden,
    relaunching: () => relaunching,
    editBlock: () => picking ? "Finish choosing a folder before installing the update."
      : saving() ? "Wait for your settings to finish saving."
      : unsaved().length ? "Save or cancel your changes before installing the update." : null,
    lockForRestart,
  });


  const restart = el("p", { class: "settings-hint", "data-role": "integration-restart" });
  const restartButton = el("button", { type: "button", "data-action": "restart-backends" }, "Restart Tetituts");
  restartButton.hidden = true;
  const restartError = el("p", { class: "settings-error", "data-error": "restart", ...liveError });
  const availableRows = el("div", { class: "settings-integrations" });
  const unavailable = el("details", { class: "settings-unavailable" });
  const unavailableSummary = el("summary");
  const unavailableRows = el("div");
  unavailable.append(unavailableSummary, unavailableRows);
  integrations.append(restart, restartButton, restartError, availableRows, unavailable);
  const integrationRows = new Map();
  const hints = {};
  for (const [k, label] of INTEGRATIONS) {
    const id = "settings-integrations-" + k;
    integrationRows.set(k, row(availableRows, k, label, checkbox("exp_" + k, id), true, id));
    hints[k] = el("p", { class: "settings-hint", id: id + "-hint", "data-role": k + "-hint" });
    hints[k].hidden = true;
    integrationRows.get(k).append(hints[k]);
    controls["exp_" + k].setAttribute("aria-describedby", "settings-support-" + k + " " + id + "-hint");
  }

  const openBluetooth = el("button", { type: "button", "data-action": "open-bluetooth" }, "Open Bluetooth in Connect a computer");
  openBluetooth.hidden = true;
  on(openBluetooth, "click", () => {
    if (!openBluetooth.hidden && !openBluetooth.disabled) ctx.show("connect", { bluetooth: true });
  });
  integrationRows.get("ble").append(openBluetooth);

  const openCapture = el("button", { type: "button", "data-action": "open-capture",
    "aria-describedby": hints.wayland.getAttribute("id") }, "Open input settings");
  openCapture.hidden = true;
  on(openCapture, "click", () => {
    if (alive && !openCapture.hidden && !openCapture.disabled) ctx.show("settings", { capture: true });
  });
  integrationRows.get("wayland").append(openCapture);

  const remoteRetry = el("button", { type: "button", "data-action": "retry-remote-input",
    "aria-describedby": hints.wayland.getAttribute("id") }, "Request remote input access");
  remoteRetry.hidden = true;
  hints.wayland.setAttribute("aria-live", "polite");
  hints.wayland.setAttribute("aria-atomic", "true");
  integrationRows.get("wayland").append(remoteRetry);
  let requestingRemote = false;
  let remoteError = "";
  on(remoteRetry, "click", async () => {
    if (!alive || remoteRetry.hidden || remoteRetry.disabled || requestingRemote || restartPending()) return;
    requestingRemote = true;
    remoteError = "";
    remoteRetry.setAttribute("aria-busy", "true");
    showBackendState();
    try {
      await ctx.ipc.invoke("retry_remote_input");
    } catch (e) {
      if (alive && !remoteRetry.hidden) remoteError = `Could not request access. ${errText(e)}`;
    } finally {
      requestingRemote = false;
      remoteRetry.removeAttribute("aria-busy");
      if (alive) showBackendState();
    }
  });
  pages.advanced.append(hardware); // after the features it describes
  root.replaceChildren(form);

  // ---- settings <-> controls ----
  let draftDir = ""; // The exact path, with the label from the folder picker
  let draftDirLabel = "";
  const inert = () => {
    const available = availableBackends(support, os, backends);
    return { exp_drag_native: !available.drag, exp_ble: !available.ble, exp_wayland: !available.wayland };
  };
  const draft = createSettingsDraft(draftValue,
    field => field === "autostart" ? !backends?.named_profile : !inert()[field], os);
  const { effective } = draft;
  const unsaved = () => Object.keys(TYPED).filter(draft.edited);
  const waiting = key => savingKey() === key || queue.includes(key);

  function setDisabled(node, off) {
    node.disabled = off;
    if (off) node.setAttribute("disabled", "");
    else node.removeAttribute("disabled");
  }
  function syncDisabled() {
    const locked = !draft.latest || restartPending();
    const off = inert();
    off.autostart = startup.hidden;
    // Allow a profile copied from another OS to turn the option off.
    off.shared_pointer = sharedOff && !controls.shared_pointer.checked;
    for (const [field, control] of Object.entries(controls)) {
      const key = patchKey(field);
      setDisabled(control, locked || !!off[field] || (uncertain.has(key) && !TYPED[key]));
    }
    setDisabled(pick, locked || uncertain.has("receive_dir"));
    setDisabled(recordButton, locked);
  }

  function sync() {
    const open = unsaved();
    for (const [key, { box, save, cancel }] of Object.entries(editors)) {
      const busy = waiting(key);
      if (!open.includes(key) && !busy && box.contains(doc.activeElement)) editorHome(key).focus?.({ preventScroll: true });
      box.hidden = !open.includes(key) && !busy;
      save.textContent = busy ? "Saving…" : "Save";
      if (busy) save.setAttribute("aria-busy", "true");
      else save.removeAttribute("aria-busy");
      for (const button of [save, cancel]) {
        if (busy || restartPending() || (button === save && uncertain.has(key))) button.setAttribute("aria-disabled", "true");
        else button.removeAttribute("aria-disabled");
      }
    }
    syncDisabled();
    appUpdates.editsChanged();
    // A half-typed value stays behind when the user leaves its page.
    for (const [name, key] of [["general", "name"], ["input", "chord"], ["network", "port"]]) {
      const tab = doc.querySelector(`[data-view="${settingsView(name)}"]`);
      if (open.includes(key)) {
        tab?.setAttribute("data-draft", "");
        tab?.setAttribute("aria-label", `${tab.textContent}, unsaved changes`);
      } else {
        tab?.removeAttribute("data-draft");
        tab?.removeAttribute("aria-label");
      }
    }
    showListener();
    showLogin();
    showBackendState();
    const portChanged = open.includes("port");
    portNote.hidden = !portChanged;
    if (portChanged) controls.port.setAttribute("aria-describedby", "settings-port-note");
    else controls.port.removeAttribute("aria-describedby");
  }
  // Where the keyboard continues when Save and Cancel disappear.
  const editorHome = key => key === "chord" ? shortcutSummary : controls[key];

  function showListener() {
    if (!actual || !draft.latest) return;
    const s = effective();
    const mismatch = s.listening && (!actual.listening || actual.port !== s.port);
    const focused = doc.activeElement === retry;
    const note = listenerRetry.observe(retry, mismatch ? s.port : null);
    const endpoint = actual.listening ? `Listening on port ${actual.port}.` : "Not listening.";
    const status = mismatch ? `${endpoint} Saved port ${s.port} is unavailable. ${note || bindError}`.trim() : endpoint;

    if (listener.textContent !== status) listener.textContent = status;
    listener.setAttribute("data-state", mismatch ? "error" : actual.listening ? "listening" : "off");
    if (!mismatch && doc.activeElement === listenerHelp) controls.listening.focus?.({ preventScroll: true });
    retry.hidden = listenerHelp.hidden = !mismatch;
    retry.disabled = saving() || restartPending() || draft.edited("port");
    if (focused && retry.hidden && !root.hidden) controls.listening.focus?.({ preventScroll: true });
  }
  on(retry, "click", () => {
    if (!alive || retry.hidden || retry.disabled) return;
    void listenerRetry.start();
  });
  const mine = (f) => !draft.touched(f);
  /** Refill every control that is not being edited from the saved settings. */
  function fill() {
    if (!draft.latest) return;
    const s = effective();
    if (mine("name")) controls.name.value = s.name ?? "";
    if (mine("port")) controls.port.value = String(s.port ?? "");
    if (mine("listening")) controls.listening.checked = !!s.listening;
    if (mine("controller")) controls.controller.checked = !!s.controller;
    if (mine("shared_pointer")) controls.shared_pointer.checked = !!s.shared_pointer;
    showPointerAvailability();
    if (mine("receive_dir")) { draftDir = s.receive_dir ?? ""; draftDirLabel = ""; showDir(); }
    for (const m of MODS) if (mine(`chord_${m}`)) controls[`chord_${m}`].checked = !!s.chord?.[m];
    if (mine("chord_key")) controls.chord_key.value = s.chord?.key ?? "";
    showShortcut();
    if (mine("diagnostics")) controls.diagnostics.checked = s.diagnostics !== false;
    if (mine("auto_accept_files")) controls.auto_accept_files.checked = !!s.auto_accept_files;
    if (mine("autostart")) controls.autostart.checked = !!s.autostart;
    if (mine("theme")) controls.theme.value = s.theme ?? "system";
    for (const [k] of INTEGRATIONS) if (mine(`exp_${k}`)) controls[`exp_${k}`].checked = !!s.experimental?.[k];
  }
  function showDir() {
    const path = displayFolder(draftDir, os);
    const showLabel = draftDirLabel && draftDirLabel !== draftDir && !path.endsWith((os === "windows" ? "\\" : "/") + draftDirLabel);
    const text = showLabel ? `${draftDirLabel} (${path})` : path;
    if (dirVal.textContent !== text) dirVal.textContent = text;
    if (!draftDir) dirVal.removeAttribute("data-tooltip");
    else if (dirVal.getAttribute("data-tooltip") !== draftDir) dirVal.setAttribute("data-tooltip", draftDir);
  }

  function draftValue(field) {
    if (field === "receive_dir") return draftDir;
    const control = controls[field];
    return control.getAttribute("type") === "checkbox" ? control.checked : control.value;
  }

  let lastUnavailable;
  const RESTART_NOTE = "Wayland changes need a restart.";
  function showBackendState() {
    if (!backends || !draft.latest) {
      restart.textContent = RESTART_NOTE;
      restart.hidden = !availableBackends(support, os, backends).wayland;
      restartButton.hidden = openBluetooth.hidden = openCapture.hidden = remoteRetry.hidden = true;
      return;
    }
    const savedSettings = effective();
    const enabled = savedSettings.experimental;
    const available = availableBackends(support, os, backends);
    const caps = backends.caps ?? [];
    const remote = captureState?.remote_input;
    const liveWayland = available.wayland && enabled.wayland && backends.wayland;
    const currentWayland = liveWayland && controls.exp_wayland.checked;
    const showInput = currentWayland && captureFailed(captureState);
    const canRequest = currentWayland && ["permission_denied", "failed"].includes(remote);
    if ((!canRequest && doc.activeElement === remoteRetry) || (!showInput && doc.activeElement === openCapture)) {
      controls.exp_wayland.focus?.({ preventScroll: true });
    }
    openCapture.hidden = !showInput;
    openCapture.disabled = saving() || restartPending() || !!captureState?.session_blocked;
    remoteRetry.hidden = !canRequest;
    remoteRetry.disabled = requestingRemote || saving() || restartPending() || !!captureState?.session_blocked;
    if (!canRequest) remoteError = "";
    const retryPortal = liveWayland &&
      ((!remote && !caps.includes("control_target")) ||
       ((!remote || remote === "ready") && !caps.includes("clip_text")) ||
       (savedSettings.controller && !captureState?.capture && !caps.includes("control_source") &&
        captureState?.os_permissions?.listen_events !== "not_applicable"));
    const pending = available.wayland && !!enabled.wayland !== !!backends.wayland;
    const edits = unsaved().length > 0;
    const message = !pending && !retryPortal ? (available.wayland ? RESTART_NOTE : "")
      : edits ? "Save or cancel your changes above, then restart Tetituts."
      : pending ? "Restart Tetituts to apply your Wayland changes."
      : "After changing system permissions, restart Tetituts to request access again.";
    if (restart.textContent !== message) restart.textContent = message;
    restart.hidden = !message;
    restartButton.hidden = !pending && !retryPortal;
    restartButton.disabled = edits || picking || saving() || restartPending();
    openBluetooth.hidden = !available.ble || !enabled.ble || !controls.exp_ble.checked;
    openBluetooth.disabled = saving() || restartPending();
    const hint = (key, text) => {
      const note = hints[key];
      if (note.textContent !== text) note.textContent = text;
      note.hidden = !text;
    };
    const radio = backends.radio;
    hint("drag_native", !available.drag ? "" :
      "Drop files on a computer on Home, or drag a saved item from Sharing into a folder to copy it. You can always drop files on a recipient in Sharing." +
      (["windows", "macos"].includes(backends.session) ? " For cross-screen dragging, open the computer in Devices." : ""));
    const overBluetooth = (captureState?.peers ?? []).filter(p => p.online && p.route?.kind === "ble").length;
    hint("ble", !available.ble ? "" : !enabled.ble
      ? "Find nearby computers without Wi-Fi. Your system may ask for Bluetooth access."
      : overBluetooth ? `Turning this off disconnects ${overBluetooth === 1 ? "the computer" : `${overBluetooth} computers`} connected over Bluetooth.`
      : bluetoothHint(radio));
    // A compositor can support the protocol even when this session
    // has been declined or closed. Keep the two directions independent.
    const capture = captureState?.capture;
    const input = ({
      starting: "Waiting for input capture",
      running: "Input capture ready",
      permission_denied: "Input capture needs system permission",
      failed: "Input capture stopped",
    })[capture] ?? (caps.includes("control_source") ? "Input capture available" : "Input capture unavailable");
    const target = ({
      starting: "waiting for remote input access",
      paused: "remote input paused by the desktop",
      unsupported: "remote input unavailable",
      permission_denied: "remote input access denied",
      failed: "remote input session closed",
    })[remote] ?? (caps.includes("control_target") ? "remote input ready" : "remote input not ready");
    const clipboard = caps.includes("clip_text") ? "text clipboard available" : "text clipboard unavailable";
    const missing = [
      savedSettings.controller && !capture && !caps.includes("control_source") && "InputCapture",
      !caps.includes("control_target") && "RemoteDesktop",
      !caps.includes("clip_text") && "Clipboard",
    ].filter(Boolean);
    const recovery = remote === "failed"
      ? "Check that your desktop’s RemoteDesktop portal is running, then try again."
      : "Approve the system prompt to let allowed computers control this computer.";
    const advice = canRequest
      ? ` ${remoteError || recovery} File transfers are still available.`
      : remote === "unsupported" ? ` ${WAYLAND_REMOTE_UNAVAILABLE} File transfers are still available.`
      : remote === "starting" || capture === "starting" ? " Check the desktop permission prompt. File transfers are still available."
      : missing.length ? ` Check ${missing.join(", ")} access in your desktop portals. File transfers are still available.` : "";
    hint("wayland", !available.wayland ? "" : backends.wayland && !enabled.wayland
      ? "After restart, mouse, keyboard and clipboard sharing will stop. File transfers stay available."
      : !backends.wayland
      ? "Use the desktop portals to share input. Approve the system prompts after restart. File transfers also work without input access."
      : captureState?.session_blocked
      ? "Mouse, keyboard and clipboard sharing are paused. Return to an active, unlocked desktop."
      : `${input}, ${target}, ${clipboard}.${advice}`);
  }
  // Both operations can end the process. Freeze edits immediately, then
  // restore availability from the latest session if the operation fails.
  function lockForRestart() {
    appUpdates.setDisabled(relaunching);
    sync();
    return () => {
      if (!alive) return;
      appUpdates.setDisabled(false);
      updateSessionControls();
      showSupport();
      fill();
      sync();
    };
  }
  on(restartButton, "click", async () => {
    if (restartButton.hidden || restartButton.disabled || unsaved().length || restartPending()) return;
    relaunching = true;
    const unlock = lockForRestart();
    restartButton.setAttribute("aria-busy", "true");
    restartError.textContent = "";
    try {
      await ctx.ipc.invoke("app_relaunch", {});
    } catch (e) {
      if (alive) restartError.textContent = `Could not restart Tetituts. ${errText(e)}`;
    } finally {
      relaunching = false;
      restartButton.removeAttribute("aria-busy");
      unlock();
    }
  });
  function showSupport() {
    const available = availableBackends(support, os, backends);
    const local = matrixOs(backends, os);
    const labels = {
      // GF-POINTER is tracked separately from the capture and injection cells.
      shared_pointer: sharedOff ? null : LABEL_UNVERIFIED,
      controller: supportFor(support, { os: local, role: "controller", feature: "capture", route: "lan" }),
      auto_accept_files: supportFor(support, { os: local, feature: "file_transfer", route: "lan" }),
      drag_native: available.drag ? supportFor(support, { os: local, feature: "drop_zone", route: "lan" }) : LABEL_NOT_DONE,
      ble: available.ble ? supportFor(support, { os: local, route: "ble" }) : LABEL_NOT_IN_BUILD,
      wayland: !["linux", "linux_wayland"].includes(local) ? "Only available on Linux" :
        backends && backends.session !== "wayland" ? "Sign in to a Wayland session to use this feature." :
        available.wayland ? supportFor(support, { os: "linux_wayland", route: "lan" }) : LABEL_NOT_IN_BUILD,
    };
    const unverified = [];
    for (const [k, node] of Object.entries(supports)) {
      const pending = labels[k] === LABEL_UNVERIFIED;
      if (pending) unverified.push(featureNames[k]);
      const text = labels[k] ?? "";
      if (node.textContent !== text) node.textContent = text;
      // Say it on the row only when it sets this feature apart from others.
      node.hidden = !supportNotice(support, labels[k]);
    }
    hardware.hidden = !unverified.length;
    const summary = `${LABEL_UNVERIFIED}: ${unverified.join(", ")}. Try these features on both computers before relying on them.`;
    if (pendingFeatures.textContent !== summary) pendingFeatures.textContent = summary;
    if (restartPending()) return;
    // Keep settings from other devices/builds intact until their backend is available.
    const off = inert();
    const unavailableKeys = INTEGRATIONS.map(([k]) => k).filter(k => off["exp_" + k]);
    if (lastUnavailable !== unavailableKeys.join(",")) {
      lastUnavailable = unavailableKeys.join(",");
      const focus = doc.activeElement;
      const wasEditing = focus && availableRows.contains(focus);
      const active = [...integrationRows].filter(([k]) => !off["exp_" + k]).map(([, row]) => row);
      availableRows.replaceChildren(...active);
      unavailableRows.replaceChildren(...unavailableKeys.map(k => integrationRows.get(k)));
      availableRows.hidden = !active.length;
      unavailable.hidden = !unavailableKeys.length;
      unavailableSummary.textContent = `Unavailable features (${unavailableKeys.length})`;
      if (wasEditing) (availableRows.contains(focus) ? focus : unavailableSummary).focus?.({ preventScroll: true });
    }
  }

  // ---- saving ----
  const invalid = { name: () => controls.name, port: () => controls.port, chord: () => controls.chord_key };
  for (const [key, field] of Object.entries(invalid)) field().setAttribute("aria-errormessage", errs[key].getAttribute("id"));
  function showError(key, message) {
    const error = errs[rowKey(key)];
    if (error.textContent !== message) error.textContent = message;
    if (!message) invalid[key]?.().removeAttribute("aria-invalid");
  }

  function markEdited(f) {
    const key = patchKey(f);
    if (key === "chord") showShortcut();
    if (!uncertain.has(key)) showError(key, "");
    draft.edit(f, savingKey());
    if (TYPED[key]) sync();
    else commit(key);
  }

  function cancelEdit(key) {
    if (waiting(key) || restartPending()) return;
    const inside = rows[key].contains(doc.activeElement);
    draft.discard(key);
    showError(key, uncertain.has(key) ? UNCONFIRMED : "");
    fill();
    if (key === "chord") {
      recorder.clear();
      shortcut.open = false;
    }
    if (inside) editorHome(key).focus?.({ preventScroll: true });
    sync();
  }

  function commit(key) {
    if (!alive || !draft.latest || restartPending() || uncertain.has(key)) return;
    // A setting that is being written is compared again when the answer arrives.
    if (!waiting(key) && draft.edited(key)) queue.push(key);
    pump();
  }

  function pump() {
    while (alive && !pendingSave && queue.length) {
      const key = queue.shift();
      if (draft.edited(key)) void send(key);
    }
    if (alive) sync();
  }

  async function send(key) {
    const request = draft.prepare(key);
    if (!request.ok) {
      showError(key, request.error);
      invalid[key]?.().setAttribute("aria-invalid", "true");
      if (key === "chord") shortcut.open = true;
      invalid[key]?.().focus?.();
      return;
    }
    showError(key, "");
    const task = { key, request };
    pendingSave = task;
    task.timer = setTimeout(() => void confirm(task), CONFIRM_MS);
    task.timer.unref?.();
    try {
      settle(task, { reply: await ctx.ipc.invoke("settings_set", { patch: request.patch }) });
    } catch (failure) {
      settle(task, { failure: failure ?? new Error("No confirmation received.") });
    }
  }

  // The write was answered, or a newer snapshot already shows its result. An
  // answer can still arrive after the panel stopped waiting for it.
  function settle(task, { reply, failure }) {
    if (!alive || task.settled) return;
    task.settled = true;
    clearTimeout(task.timer);
    const { key, request } = task;
    if (pendingSave === task) pendingSave = null;
    const checking = uncertain.get(key) === task;
    const refocus = checking && doc.activeElement === task.check;
    if (checking) release(task);
    if (failure === undefined) {
      request.accept(reply);
      showError(key, "");
      if (key === "chord" && !draft.edited(key)) recorder.clear();
      if (!draft.edited(key) && (TYPED[key] || key === "receive_dir")) {
        if (key === "chord" && rows.chord.contains(doc.activeElement)) {
          shortcut.open = false;
          shortcutSummary.focus?.({ preventScroll: true });
        }
        ctx.toast?.(`${TYPED[key] ?? "Destination folder"} saved.`);
      }
      if (!TYPED[key] && draft.edited(key) && !queue.includes(key)) queue.unshift(key);
    } else {
      const conflict = failure.code === "settings_conflict";
      if (conflict) draft.rebase(key);
      if (!TYPED[key]) {
        if (request.superseded() && draft.edited(key)) queue.unshift(key);
        else {
          draft.discard(key);
          showError(key, conflict ? "This setting was just changed elsewhere, so your change wasn’t applied."
            : `Couldn’t save this change. ${errText(failure)}`);
        }
      } else {
        showError(key, conflict ? "This setting was just changed elsewhere. Check your edit, then save again."
          : `Couldn’t save this change. ${errText(failure)}`);
      }
    }
    fill();
    pump();
    if (refocus) focusRow(key);
  }

  function focusRow(key) {
    const target = TYPED[key] ? editorHome(key) : key === "receive_dir" ? pick : controls[key];
    target.focus?.({ preventScroll: true });
  }

  // No answer in time. Read the saved settings instead of sending the change again.
  async function confirm(task) {
    if (!alive || task.settled || task.reading) return;
    const known = task.request.confirmed();
    if (known) return settle(task, { reply: known });
    task.reading = true;
    if (task.check) {
      task.check.setAttribute("aria-busy", "true");
      task.check.setAttribute("aria-disabled", "true");
    }
    const previous = draft.latest;
    let checked;
    try {
      await ctx.state.refresh();
      if (draft.latest !== previous) checked = draft.latest;
    } catch { /* A later state event or reply can still confirm the change. */ }
    if (!alive || task.settled) return;
    task.reading = false;
    const confirmed = task.request.confirmed(checked);
    if (confirmed) return settle(task, { reply: confirmed });
    if (!task.check) return doubt(task);
    task.check.removeAttribute("aria-busy");
    task.check.removeAttribute("aria-disabled");
    if (!checked) return showError(task.key, "Couldn’t read the saved settings. Try again in a moment.");
    // The answer no longer matters: the control follows the saved value from here.
    task.settled = true;
    const focused = doc.activeElement === task.check;
    release(task);
    showError(task.key, "This change isn’t in the saved settings. You can try again.");
    fill();
    sync();
    if (focused) focusRow(task.key);
  }

  function doubt(task) {
    const { key } = task;
    const row = rows[rowKey(key)];
    const focused = row.contains(doc.activeElement) && !TYPED[key];
    if (pendingSave === task) pendingSave = null;
    uncertain.set(key, task);
    if (!TYPED[key]) draft.discard(key);
    task.check = el("button", { type: "button", "data-action": "check-settings",
      "aria-describedby": errs[rowKey(key)].getAttribute("id") }, "Check again");
    task.check.addEventListener("click", () => {
      if (task.check.getAttribute("aria-disabled") !== "true") void confirm(task);
    });
    showError(key, TYPED[key] ? "Couldn’t confirm this change yet. Your edit is still here."
      : UNCONFIRMED);
    row.append(task.check);
    fill();
    pump();
    if (focused) task.check.focus?.({ preventScroll: true });
  }

  function release(task) {
    uncertain.delete(task.key);
    task.check?.remove();
    task.check = null;
  }

  async function doPick() {
    if (picking || restartPending() || uncertain.has("receive_dir")) return;
    picking = true;
    sync();
    pick.setAttribute("aria-disabled", "true");
    pick.setAttribute("aria-busy", "true");
    showError("receive_dir", "");
    let r;
    try {
      r = await ctx.ipc.invoke("pick_receive_dir");
    } catch (e) {
      if (alive) showError("receive_dir", `Could not choose a folder. ${errText(e)}`);
      return;
    } finally {
      picking = false;
      pick.removeAttribute("aria-disabled");
      pick.removeAttribute("aria-busy");
      if (alive) sync();
    }
    if (!alive || !r || typeof r.path !== "string" || !r.path) return; // Canceled: nothing changes.
    draftDir = r.path;
    draftDirLabel = r.label ?? "";
    showDir();
    // As with any control, choosing the saved folder again is not a change.
    markEdited("receive_dir");
  }

  for (const [f, c] of Object.entries(controls)) {
    const mark = () => markEdited(f);
    if (c.getAttribute("type") !== "checkbox") on(c, "input", mark);
    on(c, "change", mark);
  }
  for (const key of ["name", "port"]) {
    onTextKey(controls[key], "Enter", e => {
      if (!draft.edited(key) || waiting(key) || uncertain.has(key)) return;
      e.preventDefault?.();
      commit(key);
    }, on);
    onTextKey(controls[key], "Escape", e => {
      if (!draft.edited(key) || waiting(key)) return;
      e.preventDefault?.();
      cancelEdit(key);
    }, on);
  }
  on(pick, "click", () => { void doPick(); });
  on(reload, "click", () => { void loadSettings(); });
  appUpdates.start();

  function showLoad(message, reading) {
    load.hidden = !message;
    if (loadStatus.textContent !== message) loadStatus.textContent = message;
    for (const name of ["aria-busy", "aria-disabled"]) {
      if (reading) reload.setAttribute(name, "true");
      else reload.removeAttribute(name);
    }
  }
  function loaded() {
    const focused = load.contains(doc.activeElement);
    showLoad("");
    if (focused && !root.hidden) controls.name.focus?.({ preventScroll: true });
  }

  async function loadSettings() {
    if (!alive || draft.latest || loadingSettings) return;
    loadingSettings = true;
    if (!load.hidden) showLoad("Loading settings…", true);
    let result;
    try { result = await waitForRead(ctx.ipc.invoke("settings_get", { with_revision: true })); }
    catch { /* The application's state may still have the saved settings. */ }
    loadingSettings = false;
    if (!alive || draft.latest) return;
    // A legacy response is just Settings. Never pair those values with a
    // revision from a different read.
    const snapshot = result?.settings ? result : result ? { settings: result } : ctx.state?.get?.();
    if (draft.observe(snapshot?.settings, snapshot?.settings_rev)) {
      fill();
      sync();
      loaded();
    } else showLoad("Could not load settings. Reload to see and change them.", false);
  }
  showSupport();
  syncDisabled();
  void loadSettings();

  function showPage(name) {
    page = PAGES.includes(name) ? name : "general";
    for (const [key, node] of Object.entries(pages)) node.hidden = key !== page;
    return page;
  }

  // Shortcuts from other panels name what they are about, not where it is.
  function locate(opts) {
    if (opts.shortcut) {
      shortcut.open = true;
      return ["input", recordButton];
    }
    if (opts.sharedPointer) {
      pointerHelp.open = true;
      return ["input", controls.shared_pointer];
    }
    if (opts.capture && !captureRow.hidden && !retryCapture.hidden) return ["input", retryCapture];
    if (opts.control || opts.capture) return ["input", controls.controller];
    if (opts.network) return ["network", controls.port];
    if (opts.listening) return ["network", controls.listening];
    if (opts.destination) return ["general", pick];
    if (opts.login) return ["general", retryLogin.hidden || retryLogin.disabled ? controls.autostart : retryLogin];
    if (opts.update) return ["general", appUpdates.section];
    if (opts.wayland || opts.bluetooth || opts.drag) {
      if (opts.remoteInput && !remoteRetry.hidden && !remoteRetry.disabled) return ["advanced", remoteRetry];
      const toggle = controls[opts.wayland ? "exp_wayland" : opts.bluetooth ? "exp_ble" : "exp_drag_native"];
      if (!unavailable.contains(toggle)) return ["advanced", toggle.disabled ? null : toggle];
      unavailable.open = true;
      return ["advanced", unavailableSummary];
    }
    return [opts.page ?? "general", null];
  }

  return {
    get page() { return page; },
    // Opens the page for a shortcut and returns the control to focus, if any.
    open(opts = {}) {
      const [name, target] = locate(opts);
      showPage(name);
      return target;
    },
    restartBlock: () => picking ? "Finish choosing the receiving folder before restarting."
      : saving() ? "Wait for your settings to finish saving."
      : unsaved().length ? "Save or cancel your settings changes before restarting." : null,
    listenFailed(message) { bindError = message; showListener(); },
    loginIssue(message) { loginError = message; showLogin(); },
    update(state) {
      if (!alive) return;
      support = state?.support;
      backends = state?.backends;
      showCapture(state);
      showNetwork(state);
      showPointerAvailability();
      updateSessionControls();
      showLogin();
      showSupport();
      // Settings also change outside this panel. Follow them, except for a control being edited.
      const firstSettings = !draft.latest;
      if (draft.observe(state?.settings, state?.settings_rev, savingKey())) {
        actual = state.me ?? actual;
        if (!state.settings.listening || (actual?.listening && actual.port === state.settings.port)) bindError = "";
        for (const task of [pendingSave, ...uncertain.values()]) {
          const known = task?.request.confirmed();
          if (known) settle(task, { reply: known });
        }
        fill();
        if (firstSettings) loaded();
      }
      sync();
    },
    unmount() {
      if (!alive) return;
      alive = false;
      listenerRetry.reset();
      if (pendingSave) clearTimeout(pendingSave.timer);
      pendingSave = null;
      queue.length = 0;
      uncertain.clear();
      subscriptions.clear();
      root.replaceChildren();
    },
  };
}

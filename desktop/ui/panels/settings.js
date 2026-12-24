import { KEY_LABELS, isSinglePress, modifierLabels, onTextKey } from "../lib/keyboard.js";
import { captureFailed, captureIssue, WAYLAND_REMOTE_UNAVAILABLE } from "../lib/control.js";
import { EVENTS, waitForRead } from "../lib/ipc.js";
import { listenerRecovery } from "../lib/state.js";
import { element, listenerScope, liveError, liveStatus } from "../lib/dom.js";
import { createSettingsDraft, displayFolder, patchKey } from "../lib/settings.js";
import { supportFor, sessionOs, matrixOs, availableBackends, bluetoothHint, LABEL_UNVERIFIED, LABEL_NOT_IN_BUILD, LABEL_NOT_DONE } from "../lib/support.js";

export { chordValid, validateSettings } from "../lib/settings.js";

const MODS = ["ctrl", "alt", "shift", "meta"];
const INTEGRATIONS = [
  ["drag_native", "Drag files between devices"],
  ["ble", "Bluetooth"],
  ["wayland", "Wayland"],
];

const errText = (e) => e?.message ?? String(e);
const AUTO_UPDATE_KEY = "tetituts.autoUpdate";

export function mount(root, ctx) {
  const doc = root.ownerDocument;
  const el = element.bind(null, doc);
  const subscriptions = listenerScope();
  const { on } = subscriptions;

  let alive = true;
  let pendingSave = null;
  let loadingSettings = false;
  const saving = () => pendingSave !== null;
  let actual = ctx.state?.get?.()?.me;
  let bindError = "";
  const listenerRetry = listenerRecovery(ctx, showListener);
  let picking = false;
  let installing = false;
  let relaunching = false;
  const restartPending = () => installing || relaunching;
  let support = ctx.state?.get?.()?.support;
  let backends = ctx.state?.get?.()?.backends;

  // ---- DOM ----
  const form = el("div", { class: "settings-form" });
  const group = (icon, title, parent = form) => {
    const id = `settings-group-${icon}`;
    const section = el("section", { class: "panel-group", "aria-labelledby": id });
    section.append(el("h2", { id, class: "group-title", "data-icon": icon }, title));
    parent.append(section);
    return section;
  };
  const errs = {};
  const controls = {};
  const supports = {};
  const featureNames = {};
  const hardware = el("details", { class: "settings-hardware", "data-role": "hardware-checks" });
  const pendingFeatures = el("p", { class: "settings-hint" });
  hardware.append(el("summary", {}, "Hardware checks pending"), pendingFeatures);
  const row = (section, key, label, control, withSupport, forId) => {
    const r = el("div", { class: "settings-row" });
    const l = forId ? el("label", { for: forId }, label) : el("span", { class: "settings-label" }, label);
    r.append(l, control);
    if (withSupport) {
      const id = `settings-support-${key}`;
      featureNames[key] = label;
      supports[key] = el("span", { id, class: "settings-support", "data-support": key });
      control.setAttribute("aria-describedby", id);
      r.append(supports[key]);
    }
    errs[key] = el("p", { id: `settings-error-${key}`, class: "settings-error", "data-error": key, ...liveError });
    r.append(errs[key]);
    section.append(r);
    return r;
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
  const device = group("computer", "This computer");
  line(device, "name", "Device name", "text");
  const network = el("details", { class: "settings-network" });
  network.append(el("summary", {}, "Change connection port"));
  const port = line(network, "port", "Connection port", "number");
  const portNote = el("p", { class: "settings-hint", "data-role": "port-note", id: "settings-port-note" },
    "After you change the port, other devices must reconnect using the new port.");
  portNote.hidden = true;
  port.append(portNote);
  controls.port.setAttribute("min", "1");
  controls.port.setAttribute("max", "65535");
  const incoming = line(device, "listening", "Accept incoming connections", "checkbox");
  const listener = el("p", { id: "settings-listener", class: "settings-hint", "data-role": "listener", ...liveStatus });
  controls.listening.setAttribute("aria-describedby", "settings-listener");
  const retry = el("button", { type: "button", "data-action": "retry-listener" }, "Retry listening");
  retry.hidden = true;
  incoming.append(listener, retry, network);
  const startup = line(device, "autostart", "Launch Tetituts at sign-in", "checkbox");
  startup.append(el("p", { class: "settings-hint", id: "settings-startup-note" },
    os === "linux"
      ? "Closing the window keeps Tetituts in the system tray when available. Without a tray, closing the window quits Tetituts."
      : `Closing the window keeps Tetituts in the ${os === "macos" ? "menu bar" : "system tray"}.`));
  const loginHint = el("p", { class: "settings-hint", id: "settings-login-status", ...liveStatus, "data-state": "error" });
  const retryLogin = el("button", { type: "button", "data-action": "retry-autostart",
    "aria-describedby": "settings-login-status" }, "Retry launch at sign-in");
  loginHint.hidden = retryLogin.hidden = true;
  startup.append(loginHint, retryLogin);
  controls.autostart.setAttribute("aria-describedby", "settings-startup-note settings-login-status");
  let loginError = "";
  let retryingLogin = false;
  function showLogin() {
    const edited = draft.touched("autostart") && !draft.same("autostart");
    const pending = loginError && edited ? "Save or discard your sign-in change before retrying." : loginError;
    const focused = doc.activeElement === retryLogin;
    if (loginHint.textContent !== pending) loginHint.textContent = pending;
    loginHint.hidden = retryLogin.hidden = !loginError || startup.hidden;
    retryLogin.disabled = saving() || edited || restartPending() || !draft.latest;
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

  const control = group("input", "Mouse and keyboard");
  line(control, "controller", "Control other devices", "checkbox", true);
  const captureHint = el("span", { id: "settings-capture", ...liveStatus });
  const retryCapture = el("button", { type: "button", "data-action": "retry-capture",
    "aria-describedby": "settings-capture" }, "Retry input capture");
  const captureRow = el("div", { class: "settings-capture", hidden: "" });
  captureRow.append(captureHint, retryCapture);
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
  const pointer = line(control, "shared_pointer", "Share one pointer across devices", "checkbox", true);
  const pointerNote = el("p", { class: "settings-hint", "data-role": "shared-pointer-note", id: "settings-shared_pointer-note" });
  const pointerHelp = el("details", { class: "settings-learn" });
  pointerHelp.append(el("summary", { "aria-label": "Learn more about sharing one pointer" }, "Learn more"));
  pointer.append(pointerHelp);
  let sharedOff;
  function showPointerAvailability() {
    const disabled = sessionOs(backends, os) === "linux";
    if (disabled !== sharedOff) {
      sharedOff = disabled;
      pointerHelp.hidden = disabled;
      pointerNote.textContent = disabled ? "Use Mouse & keyboard on Linux. Shared pointer requires macOS or Windows on both computers."
        : "Only one cursor stays visible. Any connected mouse or keyboard can control it. Turn this on for every device, pair every device with every other, and allow control in both directions. Use Broadcast separately to send input to several computers at once.";
      (disabled ? pointer : pointerHelp).append(pointerNote);
      controls.shared_pointer.setAttribute("aria-describedby", disabled
        ? "settings-shared_pointer-note" : "settings-support-shared_pointer settings-shared_pointer-note");
    }
    // Allow a profile copied from another OS to turn the option off.
    const lock = restartPending() || (disabled && !controls.shared_pointer.checked);
    controls.shared_pointer.disabled = lock;
    if (lock) controls.shared_pointer.setAttribute("disabled", "");
    else controls.shared_pointer.removeAttribute("disabled");
  }
  showPointerAvailability();
  const modLabels = modifierLabels(os);
  const shortcut = el("details", { class: "settings-shortcut" });
  const shortcutSummary = el("summary");
  const keycaps = el("span", { class: "settings-keycaps", "aria-hidden": "true" });
  shortcutSummary.append(keycaps, el("span", { class: "settings-edit-key" }, " Edit"));
  const chordBox = el("span", { class: "settings-chord", role: "group", "aria-label": "Shortcut to return to this computer" });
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
    controls.autostart.disabled = startup.hidden || restartPending();
  }
  updateSessionControls();
  chordBox.append(controls.chord_key);
  shortcut.append(shortcutSummary, chordBox);
  row(control, "chord", "Shortcut to return to this computer", shortcut).append(shortcutNote);
  function showShortcut() {
    const keys = MODS.filter(m => controls["chord_" + m].checked).map(m => modLabels[m]);
    keys.push(KEY_LABELS.get(controls.chord_key.value) ?? "Choose a key");
    const label = keys.join(" + ") + " Edit return shortcut";
    if (shortcutSummary.getAttribute("aria-label") === label) return;
    shortcutSummary.setAttribute("aria-label", label);
    keycaps.replaceChildren(...keys.map((key, i) => {
      const cap = el("kbd", {}, key);
      if (i === 0) return cap;
      const pair = el("span");
      pair.append(el("span", {}, " + "), cap);
      return pair;
    }));
  }
  on(shortcut, "keydown", e => {
    if (!isSinglePress(e, "Escape") || !shortcut.open) return;
    e.stopPropagation();
    shortcut.open = false;
    shortcutSummary.focus();
  });

  const files = group("folder", "Incoming files");
  const dirVal = el("output", { class: "settings-dir", "data-field": "receive_dir", id: "settings-receive_dir", tabindex: "0", dir: "ltr" });
  const pick = el("button", { type: "button", "data-action": "pick-dir" }, "Choose folder");
  const dirBox = el("span", { class: "settings-folder" });
  dirBox.append(dirVal, pick);
  row(files, "receive_dir", "Destination folder", dirBox, false, "settings-receive_dir");
  const accept = line(files, "auto_accept_files", "Accept files automatically", "checkbox", true);
  accept.append(el("p", { class: "settings-hint", id: "accept-risk", "data-role": "accept-warning" },
    "Paired devices with permission can save files here without asking first."));
  controls.auto_accept_files.setAttribute("aria-describedby", "accept-risk settings-support-auto_accept_files");

  const extras = el("div", { class: "settings-extras" });
  form.append(extras);
  const diagnostics = group("info", "Diagnostics", extras);
  line(diagnostics, "diagnostics", "Keep a local diagnostics log", "checkbox");
  diagnostics.append(el("p", { class: "settings-hint" },
    "Event codes stay on this computer. The log uses up to 2 MiB and excludes input, names and addresses."));
  const diagnosticStatus = el("p", { class: "settings-hint", ...liveStatus, "data-role": "diagnostics-status" });
  const actions = el("div", { class: "settings-folder settings-log-actions" });
  // Both commands can be pending. Only the latest request owns the shared status.
  let latestDiagnostic = 0;
  for (const [cmd, label, pending, success, failure] of [
    ["copy_diagnostics", "Copy diagnostics", "Copying diagnostics…",
      "Diagnostics copied to the clipboard.", "Could not copy diagnostics. Try again."],
    ["open_log_folder", "Open log folder", "Opening log folder…",
      "Log folder opened.", "Could not open the log folder."],
  ]) {
    const button = el("button", { type: "button", "data-action": cmd }, label);
    on(button, "click", async e => {
      if (!alive || e.detail > 1 || button.hasAttribute("aria-busy")) return;
      const request = ++latestDiagnostic;
      button.setAttribute("aria-busy", "true");
      button.setAttribute("aria-disabled", "true");
      diagnosticStatus.textContent = pending;
      try {
        await ctx.ipc.invoke(cmd, {});
        if (alive && request === latestDiagnostic) diagnosticStatus.textContent = success;
      } catch {
        if (alive && request === latestDiagnostic) diagnosticStatus.textContent = failure;
      } finally {
        button.removeAttribute("aria-busy");
        button.removeAttribute("aria-disabled");
      }
    });
    actions.append(button);
  }
  diagnostics.append(actions, diagnosticStatus);
  const updates = group("update", "App updates", extras);
  updates.setAttribute("data-app-updates", "");
  updates.setAttribute("tabindex", "-1");
  updates.hidden = true;
  const appVersion = el("p", { class: "settings-hint", "data-role": "app-version" });
  let autoUpdateKey = AUTO_UPDATE_KEY;
  const autoUpdate = el("input", { type: "checkbox", role: "switch", class: "ui-switch", id: "settings-auto-update", disabled: "", "aria-describedby": "settings-auto-update-help" });
  const autoUpdateRow = el("div", { class: "settings-row" });
  autoUpdateRow.append(el("label", { for: "settings-auto-update" }, "Install updates automatically on launch"), autoUpdate,
    el("p", { class: "settings-hint", id: "settings-auto-update-help" }, "This preference saves immediately. If you start working before the check finishes, you can install the update later."));
  autoUpdateRow.hidden = os === "macos";
  const updateButton = el("button", { type: "button", "data-action": "app-update" }, "Check for updates");
  const updateStatus = el("p", { class: "settings-update-status", "data-role": "app-update-status", ...liveStatus });
  const progress = el("progress", { max: "100", "aria-label": "Update download progress" });
  const percent = el("span", { "aria-hidden": "true" });
  const updateProgress = el("div", { class: "settings-update-progress" });
  updateProgress.hidden = true;
  updateProgress.append(progress, percent);
  updates.append(appVersion, autoUpdateRow, updateButton, updateStatus, updateProgress);

  const integrations = group("integrations", "Device integrations", extras);
  const restart = el("p", { class: "settings-hint", "data-role": "integration-restart" }, "Save and restart the app to apply these changes.");
  const restartButton = el("button", { type: "button", "data-action": "restart-backends" }, "Restart Tetituts");
  restartButton.hidden = true;
  const availableRows = el("div", { class: "settings-integrations" });
  const unavailable = el("details", { class: "settings-unavailable" });
  const unavailableSummary = el("summary");
  const unavailableRows = el("div");
  unavailable.append(unavailableSummary, unavailableRows);
  integrations.append(restart, restartButton, availableRows, unavailable);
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

  const openBluetooth = el("button", { type: "button", "data-action": "open-bluetooth" }, "Open Bluetooth in Network");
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
    showBackendState(hasChanges());
    try {
      await ctx.ipc.invoke("retry_remote_input");
    } catch (e) {
      if (alive && !remoteRetry.hidden) remoteError = `Could not request access. ${errText(e)}`;
    } finally {
      requestingRemote = false;
      remoteRetry.removeAttribute("aria-busy");
      if (alive) showBackendState(hasChanges());
    }
  });
  extras.append(hardware);

  const formErr = el("div", { class: "settings-error", "data-error": "form", ...liveError });
  const dirtyNote = el("span", { class: "settings-hint", "data-role": "dirty-note", id: "settings-dirty-note" }, "You have unsaved changes.");
  dirtyNote.hidden = true;
  const save = el("button", { type: "button", "data-action": "save", "aria-disabled": "true" }, "Save");
  const discard = el("button", { type: "button", "data-action": "discard", "data-tooltip": "Restore the last saved settings" }, "Discard changes");
  discard.hidden = true;
  const footer = el("div", { class: "settings-footer" });
  const checkStatus = el("span", { class: "settings-hint", ...liveStatus,
    "data-role": "settings-check-status", id: "settings-check-status" });
  const check = el("button", { type: "button", "data-action": "check-settings",
    "aria-describedby": "settings-check-status" }, "Check saved settings");
  check.hidden = true;
  const keep = el("button", { type: "button", "data-action": "keep-settings",
    "aria-describedby": "settings-check-status" }, "Keep editing");
  keep.hidden = true;
  const saved = el("span", { ...liveStatus, "data-role": "saved" });
  footer.append(formErr, saved, checkStatus, dirtyNote, discard, keep, check, save);
  form.append(footer);
  root.replaceChildren(form);

  let dismissSuccess;
  function clearSuccess() {
    dismissSuccess?.();
    dismissSuccess = null;
    saved.textContent = "";
  }
  function success(message, detail = message) {
    clearSuccess();
    if (ctx.toast) dismissSuccess = ctx.toast(message);
    else {
      saved.textContent = detail;
      const timer = doc.defaultView?.setTimeout?.(clearSuccess, 3600);
      dismissSuccess = () => doc.defaultView?.clearTimeout?.(timer);
    }
  }

  // ---- model <-> kontrol ----
  let draftDir = ""; // path + label terpilih
  let draftDirLabel = "";
  const draft = createSettingsDraft(draftValue,
    field => field === "autostart" ? !backends?.named_profile : !field.startsWith("exp_") || !controls[field].hasAttribute("disabled"));
  const { effective, hasChanges } = draft;
  const canSave = (dirty = hasChanges()) => !!draft.latest && dirty && !saving() && !picking && !restartPending();
  const syncDirty = () => {
    const dirty = hasChanges();
    if (dirty) {
      save.setAttribute("data-dirty", "true");
      save.setAttribute("aria-describedby", "settings-dirty-note");
    } else {
      save.removeAttribute("data-dirty");
      save.removeAttribute("aria-describedby");
    }
    dirtyNote.hidden = !dirty || !draft.latest || !!pendingSave?.delayed;
    if (!dirty && doc.activeElement === discard) save.focus?.({ preventScroll: true });
    discard.hidden = !dirty || !draft.latest || !!pendingSave?.delayed;
    discard.disabled = !draft.latest || saving() || picking || restartPending();
    // Keep the footer's focus target when Discard disappears or a save completes.
    if (canSave(dirty)) save.removeAttribute("aria-disabled");
    else save.setAttribute("aria-disabled", "true");
    if (waitingForEdits) showUpdateBlock();
    const general = doc.querySelector('[data-view="settings"]');
    if (dirty) {
      general?.setAttribute("data-draft", "");
      general?.setAttribute("aria-label", "General, unsaved changes");
    } else {
      general?.removeAttribute("data-draft");
      general?.removeAttribute("aria-label");
    }
    showListener();
    showLogin();
    showBackendState(dirty);
    const portChanged = draft.touched("port") && !!draft.latest && !draft.same("port");
    portNote.hidden = !portChanged;
    if (portChanged) controls.port.setAttribute("aria-describedby", "settings-port-note");
    else controls.port.removeAttribute("aria-describedby");
  };
  function showListener() {
    if (!actual || !draft.latest) return;
    const s = effective();
    const mismatch = s.listening && (!actual.listening || actual.port !== s.port);
    const focused = doc.activeElement === retry;
    const note = listenerRetry.observe(retry, mismatch ? s.port : null);
    const endpoint = actual.listening ? `Listening on port ${actual.port}.` : "Not listening.";
    const status = mismatch ? `${endpoint} Saved port ${s.port} is unavailable. ${note || bindError}`.trim() : endpoint;
    if (mismatch && listener.getAttribute("data-state") !== "error") network.open = true;
    if (listener.textContent !== status) listener.textContent = status;
    listener.setAttribute("data-state", mismatch ? "error" : actual.listening ? "listening" : "off");
    retry.hidden = !mismatch;
    retry.disabled = saving() || restartPending() || hasChanges();
    if (focused && retry.hidden && !root.hidden) controls.listening.focus?.({ preventScroll: true });
  }
  on(retry, "click", () => {
    if (!alive || retry.hidden || retry.disabled) return;
    void listenerRetry.start();
  });
  const mine = (f) => !draft.touched(f);
  /** Isi ulang kontrol yang belum disunting dari `draft.latest`. */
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
  function showBackendState(dirty) {
    if (!backends || !draft.latest) {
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
    const message = pending
      ? "Restart Tetituts to apply your Wayland changes."
      : retryPortal ? "After changing desktop permissions, restart Tetituts to request access again."
      : available.wayland ? "Wayland changes require a restart. Other changes apply when saved." : "Changes apply when saved.";
    if (restart.textContent !== message) restart.textContent = message;
    restart.hidden = !available.ble && !available.drag && !available.wayland;
    restartButton.hidden = !pending && !retryPortal;
    restartButton.disabled = dirty || picking || saving() || restartPending();
    openBluetooth.hidden = !available.ble || !enabled.ble || !controls.exp_ble.checked;
    openBluetooth.disabled = saving() || restartPending();
    const hint = (key, text) => {
      const note = hints[key];
      if (note.textContent !== text) note.textContent = text;
      note.hidden = !text;
    };
    const radio = backends.radio;
    hint("drag_native", !available.drag ? "" :
      "Drop files on a device on Home, or drag a saved item from Sharing into a folder to copy it. You can always drop files on a recipient in Sharing." +
      (["windows", "macos"].includes(backends.session) ? " For cross-screen dragging, open Workspace → Devices → Permissions and settings." : ""));
    hint("ble", !available.ble ? "" : enabled.ble && !controls.exp_ble.checked
      ? "Saving will disconnect Bluetooth sessions and stop discovery."
      : !enabled.ble
      ? controls.exp_ble.checked
        ? "Save to start Bluetooth. Your system may ask for access. Then open Network to find devices."
        : "Find nearby computers without Wi-Fi. Your system may ask for Bluetooth access."
      : bluetoothHint(radio));
    // A compositor can support the protocol even when this session
    // has been declined or closed. Keep the two directions independent.
    const capture = captureState?.capture;
    const input = ({
      starting: "Waiting for input capture",
      running: "Input capture ready",
      permission_denied: "Input capture needs permission",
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
      : "Approve the system prompt to let allowed devices control this computer.";
    const advice = canRequest
      ? ` ${remoteError || recovery} File transfers are still available.`
      : remote === "unsupported" ? ` ${WAYLAND_REMOTE_UNAVAILABLE} File transfers are still available.`
      : remote === "starting" || capture === "starting" ? " Check the desktop permission prompt. File transfers are still available."
      : missing.length ? ` Check ${missing.join(", ")} access in your desktop portals. File transfers are still available.` : "";
    hint("wayland", !available.wayland ? "" : backends.wayland && !controls.exp_wayland.checked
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
    const locked = [...Object.values(controls), pick, save].filter(node => !node.hasAttribute("disabled"));
    for (const node of locked) node.setAttribute("disabled", "");
    updateButton.disabled = relaunching;
    syncDirty();
    return () => {
      if (!alive) return;
      for (const node of locked) node.removeAttribute("disabled");
      updateButton.disabled = false;
      updateSessionControls();
      showLogin();
      showSupport();
      fill();
      syncDirty();
    };
  }
  on(restartButton, "click", async () => {
    if (restartButton.hidden || restartButton.disabled || hasChanges() || restartPending()) return;
    relaunching = true;
    const unlock = lockForRestart();
    restartButton.setAttribute("aria-busy", "true");
    formErr.textContent = "";
    try {
      await ctx.ipc.invoke("app_relaunch", {});
    } catch (e) {
      if (alive) formErr.textContent = `Could not restart Tetituts. ${errText(e)}`;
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
      // An explicitly referenced description is available to assistive
      // technology even when hidden. Avoid six duplicate focus stops.
      if (pending) unverified.push(featureNames[k]);
      const text = labels[k] ?? "";
      if (node.textContent !== text) node.textContent = text;
      node.hidden = !text || pending;
    }
    hardware.hidden = !unverified.length;
    const summary = `Unverified on physical devices — ${unverified.join(", ")}. Check these features on both computers before relying on them.`;
    if (pendingFeatures.textContent !== summary) pendingFeatures.textContent = summary;
    if (restartPending()) return;
    // Keep settings from other devices/builds intact until their backend is available.
    const inert = {
      drag_native: !available.drag,
      ble: !available.ble,
      wayland: !available.wayland,
    };
    const unavailableKeys = Object.keys(inert).filter(k => inert[k]);
    if (lastUnavailable !== unavailableKeys.join(",")) {
      lastUnavailable = unavailableKeys.join(",");
      const focus = doc.activeElement;
      const wasEditing = focus && availableRows.contains(focus);
      const active = [...integrationRows].filter(([k]) => !inert[k]).map(([, row]) => row);
      availableRows.replaceChildren(...active);
      unavailableRows.replaceChildren(...unavailableKeys.map(k => integrationRows.get(k)));
      availableRows.hidden = restart.hidden = !active.length;
      unavailable.hidden = !unavailableKeys.length;
      unavailableSummary.textContent = `Unavailable features (${unavailableKeys.length})`;
      if (wasEditing) (availableRows.contains(focus) ? focus : unavailableSummary).focus?.({ preventScroll: true });
    }
    for (const [k, off] of Object.entries(inert)) {
      const c = controls[`exp_${k}`];
      if (off) { c.setAttribute("disabled", ""); c.setAttribute("aria-disabled", "true"); }
      else { c.removeAttribute("disabled"); c.removeAttribute("aria-disabled"); }
    }
  }

  const invalid = { name: () => controls.name, port: () => controls.port, chord: () => controls.chord_key };
  for (const [key, field] of Object.entries(invalid)) field().setAttribute("aria-errormessage", errs[key].getAttribute("id"));
  const clearErrors = () => {
    for (const n of Object.values(errs)) n.textContent = "";
    for (const c of Object.values(invalid)) c()?.removeAttribute("aria-invalid");
    formErr.textContent = "";
  };

  function markEdited(f) {
    clearSuccess();
    const key = patchKey(f);
    if (key === "chord") showShortcut();
    if (invalid[key] && errs[key].textContent) {
      errs[key].textContent = "";
      invalid[key]().removeAttribute("aria-invalid");
    }
    draft.edit(f, saving());
    syncDirty();
  }

  // ---- aksi ----
  on(discard, "click", () => {
    if (discard.hidden || discard.disabled) return;
    draft.discard();
    clearErrors();
    fill();
    syncDirty();
    success("Changes discarded.");
  });

  function showCheck(message, reading) {
    checkStatus.textContent = message;
    if (reading) {
      check.setAttribute("aria-disabled", "true");
      check.setAttribute("aria-busy", "true");
    } else {
      check.removeAttribute("aria-disabled");
      check.removeAttribute("aria-busy");
      check.hidden = false;
    }
  }

  function clearCheck(message = "") {
    const restoreFocus = doc.activeElement === check || doc.activeElement === keep;
    keep.hidden = true;
    check.hidden = true;
    check.textContent = "Check saved settings";
    check.removeAttribute("aria-disabled");
    check.removeAttribute("aria-busy");
    checkStatus.textContent = message;
    if (restoreFocus && !root.hidden) save.focus?.();
  }

  function endWait(task) {
    clearTimeout(task.timer);
    pendingSave = null;
    save.removeAttribute("aria-busy");
    save.textContent = "Save";
  }

  function finishSave(task, reply, failure) {
    if (!alive || pendingSave !== task) return;
    endWait(task);
    if (failure !== undefined) {
      if (failure.code === "settings_conflict") draft.rebase();
      formErr.textContent = `Could not save settings. ${errText(failure)}`;
    } else {
      const appliedRev = task.request.accept(reply);
      fill();
      const pending = hasChanges() ? " You still have unsaved changes." : "";
      if (reply?.matched) success("Saved settings match your changes." + pending);
      else success("Settings saved." + pending, `Settings saved${appliedRev === null ? "" : ` (revision ${appliedRev})`}.${pending}`);
    }
    syncDirty();
    clearCheck();
  }

  function confirmSave(task, checked) {
    const confirmed = task.request.confirmed(checked);
    if (!confirmed) return false;
    finishSave(task, confirmed);
    return true;
  }

  async function checkSave(task) {
    if (!alive || !task || pendingSave !== task || task.checking || confirmSave(task)) return;
    task.delayed = true;
    task.checking = true;
    keep.hidden = false;
    showCheck("Saving is taking longer. Checking saved settings…", true);
    syncDirty();
    // Refresh only reads state. Never replay the write, even on timeout.
    const previous = draft.latest;
    let checked;
    try {
      await ctx.state.refresh();
      if (draft.latest !== previous) checked = draft.latest;
    } catch { /* A subsequent state event or reply can still confirm the save. */ }
    if (!alive || pendingSave !== task || confirmSave(task, checked)) return;
    task.checking = false;
    showCheck("Could not confirm the save. Your edits are still here.", false);
  }

  on(keep, "click", () => {
    if (!alive || keep.hidden || !pendingSave?.delayed) return;
    // Stop waiting without claiming cancellation. The next explicit Save
    // still checks the original field values. Late replies belong to the
    // detached task, while fresh state events continue to update the draft.
    endWait(pendingSave);
    syncDirty();
    clearCheck("The earlier save may still finish. Review your changes before saving again.");
  });
  on(check, "click", () => {
    if (check.hidden) return;
    if (pendingSave) void checkSave(pendingSave);
    else void loadSettings();
  });

  async function doSave() {
    if (!canSave()) return;
    clearCheck();
    clearSuccess();
    clearErrors();
    const request = draft.prepare();
    if (!request.ok) {
      for (const [k, msg] of Object.entries(request.errors)) errs[k].textContent = msg;
      // Bawa pengguna ke kolom yang salah: di jendela kecil pesannya bisa berada di luar layar.
      const bad = Object.keys(invalid).filter((k) => request.errors[k]);
      for (const k of bad) invalid[k]()?.setAttribute("aria-invalid", "true");
      if (request.errors.chord) shortcut.open = true;
      if (request.errors.port) network.open = true;
      invalid[bad[0]]?.()?.focus?.();
      errs[bad[0]]?.scrollIntoView?.({ block: "center" }); // keluar dari bawah bilah Save yang menempel
      return;
    }
    const task = { request };
    pendingSave = task;
    task.timer = setTimeout(() => void checkSave(task), 5000);
    task.timer.unref?.();
    syncDirty();
    save.setAttribute("aria-busy", "true");
    save.textContent = "Saving…";
    let reply;
    try {
      reply = await ctx.ipc.invoke("settings_set", { patch: request.patch });
    } catch (e) {
      finishSave(task, null, e ?? new Error("No confirmation received."));
      return;
    }
    finishSave(task, reply);
  }

  async function doPick() {
    if (picking || restartPending()) return;
    picking = true;
    syncDirty();
    pick.setAttribute("aria-disabled", "true");
    pick.setAttribute("aria-busy", "true");
    clearErrors();
    let r;
    try {
      r = await ctx.ipc.invoke("pick_receive_dir");
    } catch (e) {
      if (alive) formErr.textContent = `Could not choose a folder. ${errText(e)}`;
      return;
    } finally {
      picking = false;
      pick.removeAttribute("aria-disabled");
      pick.removeAttribute("aria-busy");
      if (alive) syncDirty();
    }
    if (!alive || !r || typeof r.path !== "string" || !r.path) return; // batal = tidak berubah
    draftDir = r.path;
    draftDirLabel = r.label ?? "";
    showDir();
    // Sama dengan kontrol lain: memilih kembali folder tersimpan bukan suntingan.
    markEdited("receive_dir");
  }

  let availableVersion = null, downloadPage = null;
  let loadingInfo = false, retryInfo = false;
  let checkingOrInstalling = false;
  let updateNotice = 0;
  let waitingForEdits = false;
  const versionReady = () => `Version ${availableVersion} is available. Tetituts will restart after installation.`;
  function showUpdateBlock() {
    waitingForEdits = picking || saving() || hasChanges();
    const text = picking ? "Finish choosing a folder before installing the update."
      : saving() ? "Wait for your settings to finish saving."
      : waitingForEdits ? "Save or discard your changes before installing the update."
      : versionReady();
    if (updateStatus.textContent !== text) updateStatus.textContent = text;
  }
  const announceUpdate = (message) => {
    if (root.hidden) {
      updateNotice = ctx.notify?.(message, {
        panel: "settings", label: "View update", update: true, ifIdle: true,
      });
    }
  };

  const stopProgress = ctx.ipc.listen?.(EVENTS.app_update_progress, (event) => {
    if (!alive || !installing) return;
    if (event?.phase === "installing") {
      updateStatus.textContent = `Installing version ${availableVersion}…`;
      updateProgress.hidden = true;
      return;
    }
    if (event?.phase !== "downloading") return;
    if (updateProgress.hidden) {
      updateStatus.textContent = `Downloading version ${availableVersion}…`;
      updateProgress.hidden = false;
    }
    const { downloaded, total } = event;
    if (Number.isFinite(total) && total > 0 && Number.isFinite(downloaded) && downloaded >= 0) {
      const value = Math.min(100, Math.floor(downloaded / total * 100));
      progress.setAttribute("value", String(value));
      percent.textContent = `${value}%`;
    }
  });
  subscriptions.add(stopProgress);

  async function doUpdate(onLaunch = false) {
    if (checkingOrInstalling || loadingInfo || (relaunching && !onLaunch)) return;
    if (retryInfo) return loadUpdateInfo(false);
    if (updateButton.hidden) return;
    if (downloadPage) {
      if (onLaunch) return;
      checkingOrInstalling = true;
      updateButton.setAttribute("aria-disabled", "true");
      updateButton.setAttribute("aria-busy", "true");
      updateStatus.textContent = "Opening GitHub Releases…";
      try {
        // The native command owns the address and accepts no URL from the page.
        await ctx.ipc.invoke("app_open_downloads");
        if (alive) updateStatus.textContent = "Check your browser for the Tetituts release page.";
      } catch {
        if (alive) updateStatus.textContent = `Could not open your browser. Go to ${downloadPage}`;
      } finally {
        checkingOrInstalling = false;
        updateButton.removeAttribute("aria-busy");
        updateButton.removeAttribute("aria-disabled");
      }
      return;
    }
    checkingOrInstalling = true;
    let restarting = false;
    let unlock;
    updateButton.setAttribute("aria-disabled", "true");
    updateButton.setAttribute("aria-busy", "true");
    try {
      if (!availableVersion) {
        updateStatus.textContent = "Checking for updates…";
        // Only read-only operations can be retried after a timeout. An
        // installer may still be running even if its reply is delayed.
        availableVersion = await waitForRead(ctx.ipc.invoke("app_update_check"), 25000);
        if (!alive) return;
        updateStatus.textContent = availableVersion ? versionReady() : "Tetituts is up to date.";
        ctx.update_available?.(availableVersion);
        if (!availableVersion || !onLaunch || relaunching || os === "macos" || !autoUpdate.checked || ctx.idleOnLaunch?.() === false) {
          if (availableVersion && onLaunch) announceUpdate(`Tetituts ${availableVersion} is available.`);
          return;
        }
      }
      if (picking || saving() || hasChanges()) {
        showUpdateBlock();
        if (onLaunch) announceUpdate(`Tetituts ${availableVersion} is available.`);
        return;
      }
      installing = true;
      unlock = lockForRestart();
      ctx.dismiss_notice?.(updateNotice);
      updateStatus.textContent = "Checking whether Tetituts can restart…";
      progress.removeAttribute("value");
      percent.textContent = "";
      updateProgress.hidden = true;
      await ctx.ipc.invoke("app_update_install", { version: availableVersion });
      restarting = true;
      if (!alive) return;
      ctx.update_available?.(null);
      updateStatus.textContent = "Restarting Tetituts…";
    } catch (e) {
      if (!alive) return;
      if (e?.code === "versi_berubah") {
        availableVersion = null;
        ctx.update_available?.(null);
      }
      if (!onLaunch || autoUpdate.checked || installing) {
        const message = e?.code === "sesi_aktif"
          ? errText(e)
          : `${installing ? "Could not install the update." : "Could not check for updates."} ${errText(e)}`;
        updateStatus.textContent = message;
        if (onLaunch && installing) announceUpdate(message);
      } else {
        updateStatus.textContent = "";
      }
    } finally {
      updateProgress.hidden = true;
      updateButton.textContent = restarting
        ? "Restarting…"
        : availableVersion ? `Install version ${availableVersion}` : "Check for updates";
      if (!restarting) {
        checkingOrInstalling = false;
        installing = false;
        unlock?.();
        updateButton.removeAttribute("aria-disabled");
        updateButton.removeAttribute("aria-busy");
      }
    }
  }

  for (const [f, c] of Object.entries(controls)) {
    const mark = () => markEdited(f);
    on(c, "input", mark);
    on(c, "change", mark);
  }
  const onEnter = (e) => {
    if (!canSave()) return;
    e.preventDefault?.();
    void doSave();
  };
  onTextKey(controls.name, "Enter", onEnter, on);
  onTextKey(controls.port, "Enter", onEnter, on);
  on(save, "click", e => { if (e.detail > 1) return; void doSave(); });
  on(pick, "click", () => { void doPick(); });
  on(updateButton, "click", () => { void doUpdate(); });
  on(autoUpdate, "change", () => {
    try {
      doc.defaultView.localStorage.setItem(autoUpdateKey, String(autoUpdate.checked));
    } catch {
      autoUpdate.checked = !autoUpdate.checked;
      ctx.notify("Could not save the automatic update setting.");
    }
  });
  async function loadUpdateInfo(onLaunch) {
    if (!alive || loadingInfo) return;
    loadingInfo = true;
    updateButton.setAttribute("aria-busy", "true");
    updateButton.setAttribute("aria-disabled", "true");
    updateStatus.textContent = "Loading update information…";
    try {
      const info = await waitForRead(ctx.ipc.invoke("app_update_info"));
      if (!alive) return;
      if (!info?.version) throw new Error("No app version available.");
      if (info.profile) autoUpdateKey = AUTO_UPDATE_KEY + "." + info.profile;
      updates.hidden = false;
      appVersion.textContent = `Version ${info.version}`;
      downloadPage = info.enabled ? null : info.download_page || null;
      updateButton.hidden = !info.enabled && !downloadPage;
      autoUpdateRow.hidden = !info.enabled || os === "macos";
      if (!info.enabled) {
        retryInfo = false;
        if (downloadPage) {
          updateButton.setAttribute("data-manual", "");
          updateButton.textContent = "Open GitHub Releases";
        }
        appVersion.textContent += ` · ${info.reason || "Updates are unavailable in this build."}`;
        updateStatus.textContent = "";
        return;
      }
      // A delayed progress listener must not prevent a manual check.
      await Promise.all([
        waitForRead(stopProgress?.ready, 2000).catch(() => {}),
        waitForRead(ctx.firstState, 20000),
      ]);
      if (!alive) return;
      if (os !== "macos") {
        try {
          autoUpdate.checked = doc.defaultView.localStorage.getItem(autoUpdateKey) === "true";
          autoUpdate.removeAttribute("disabled");
        } catch {
          autoUpdate.checked = false;
          autoUpdateRow.hidden = true;
        }
      }
      retryInfo = false;
    } catch {
      if (!alive) return;
      updates.hidden = false;
      autoUpdateRow.hidden = true;
      updateButton.hidden = false;
      retryInfo = true;
      updateButton.textContent = "Retry update check";
      updateStatus.textContent = "Could not load update information. Try again when Tetituts is ready.";
      return;
    } finally {
      loadingInfo = false;
      updateButton.removeAttribute("aria-busy");
      updateButton.removeAttribute("aria-disabled");
    }
    void doUpdate(onLaunch);
  }
  void loadUpdateInfo(true);

  async function loadSettings() {
    if (!alive || draft.latest || loadingSettings) return;
    loadingSettings = true;
    if (!check.hidden) showCheck("Loading settings…", true);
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
      syncDirty();
      clearCheck();
    } else {
      check.textContent = "Reload settings";
      showCheck("Could not load settings. Reload to review the saved values.", false);
    }
  }
  showSupport();
  void loadSettings();

  return {
    restartBlock: () => picking ? "Finish choosing the receiving folder before restarting."
      : saving() ? "Wait for your settings to finish saving."
      : hasChanges() ? "Save or discard your settings before restarting." : null,
    listenFailed(message) { bindError = message; showListener(); },
    loginIssue(message) { loginError = message; showLogin(); },
    update(state) {
      if (!alive) return;
      support = state?.support;
      backends = state?.backends;
      showCapture(state);
      showPointerAvailability();
      updateSessionControls();
      showLogin();
      showSupport();
      // Pengaturan berubah dari luar panel: ikuti, kecuali kontrol yang sedang disunting.
      const firstSettings = !draft.latest;
      if (draft.observe(state?.settings, state?.settings_rev, saving())) {
        actual = state.me ?? actual;
        if (!state.settings.listening || (actual?.listening && actual.port === state.settings.port)) bindError = "";
        if (pendingSave && confirmSave(pendingSave)) return;
        fill();
        syncDirty();
        if (firstSettings) clearCheck();
      }
    },
    unmount() {
      if (!alive) return;
      alive = false;
      listenerRetry.reset();
      if (pendingSave) clearTimeout(pendingSave.timer);
      pendingSave = null;
      clearSuccess();
      subscriptions.clear();
      root.replaceChildren();
    },
  };
}

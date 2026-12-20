import { KEY_LABELS, modifierLabels } from "../lib/keyboard.js";
import { EVENTS } from "../lib/ipc.js";
import { element, listenerScope } from "../lib/dom.js";
import { createSettingsDraft, displayFolder, patchKey } from "../lib/settings.js";
import { supportFor, localOs, matrixOs, availableBackends, renderSupportLabel, bluetoothHint, LABEL_UNVERIFIED, LABEL_NOT_IN_BUILD, LABEL_NOT_DONE } from "../lib/support.js";

export { chordValid, validateSettings } from "../lib/settings.js";

const MODS = ["ctrl", "alt", "shift", "meta"];
const EXPERIMENTAL = [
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
  let saving = false;
  let actual = ctx.state?.get?.()?.me;
  let bindError = "";
  let retrying = false;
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
    section.append(el("h3", { id, class: "group-title", "data-icon": icon }, title));
    parent.append(section);
    return section;
  };
  const errs = {};
  const controls = {};
  const supports = {};
  const row = (section, key, label, control, withSupport, forId) => {
    const r = el("div", { class: "settings-row" });
    const l = forId ? el("label", { for: forId }, label) : el("span", { class: "settings-label" }, label);
    r.append(l, control);
    if (withSupport) {
      const id = `settings-support-${key}`;
      supports[key] = el("span", { id, class: "settings-support", "data-support": key });
      control.setAttribute("aria-describedby", id);
      r.append(supports[key]);
    }
    errs[key] = el("span", { id: `settings-error-${key}`, class: "settings-error", "data-error": key, role: "alert" });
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

  const os = ctx.os ?? localOs();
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
  const listener = el("p", { id: "settings-listener", class: "settings-hint", "data-role": "listener", role: "status" });
  controls.listening.setAttribute("aria-describedby", "settings-listener");
  const retry = el("button", { type: "button", "data-action": "retry-listener" }, "Retry listening");
  retry.hidden = true;
  incoming.append(listener, retry, network);
  const startup = line(device, "autostart", "Launch Tetituts at sign-in", "checkbox");
  startup.append(el("p", { class: "settings-hint", id: "settings-startup-note" },
    os === "linux"
      ? "Closing the window keeps Tetituts in the system tray when available. Without a tray, closing the window quits Tetituts."
      : `Closing the window keeps Tetituts in the ${os === "macos" ? "menu bar" : "system tray"}.`));
  controls.autostart.setAttribute("aria-describedby", "settings-startup-note");

  const control = group("input", "Mouse and keyboard");
  line(control, "controller", "Control other devices", "checkbox", true);
  const pointer = line(control, "shared_pointer", "Share one pointer across devices", "checkbox", os !== "linux");
  // Linux belum mengiklankan cap pointer bersama (engine mengabaikan setelannya di sana).
  const sharedOff = os === "linux";
  const pointerNote = el("p", { class: "settings-hint", "data-role": "shared-pointer-note", id: "settings-shared_pointer-note" },
    sharedOff ? "Not supported on Linux yet."
      : "Only one cursor stays visible. Any connected mouse or keyboard can control it. Turn this on for every device, pair every device with every other, and allow control in both directions. Use Broadcast separately to send input to several computers at once.");
  if (sharedOff) pointer.append(pointerNote);
  else {
    const help = el("details", { class: "settings-learn" });
    help.append(el("summary", { "aria-label": "Learn more about sharing one pointer" }, "Learn more"), pointerNote);
    pointer.append(help);
  }
  controls.shared_pointer.setAttribute("aria-describedby", sharedOff
    ? "settings-shared_pointer-note"
    : "settings-support-shared_pointer settings-shared_pointer-note");
  const modLabels = modifierLabels(os);
  const shortcut = el("details", { class: "settings-shortcut" });
  const shortcutSummary = el("summary");
  const keycaps = el("span", { class: "settings-keycaps", "aria-hidden": "true" });
  shortcutSummary.append(keycaps, el("span", { class: "settings-edit-key" }, "Edit"));
  const chordBox = el("span", { class: "settings-chord", role: "group", "aria-label": "Shortcut to return to this computer" });
  for (const m of MODS) {
    const lab = el("label");
    const cb = (controls[`chord_${m}`] = el("input", { type: "checkbox", "data-field": `chord_${m}`, id: `settings-chord_${m}` }));
    lab.append(cb, el("span", {}, modLabels[m]));
    chordBox.append(lab);
  }
  controls.chord_key = el("select", { "data-field": "chord_key", id: "settings-chord_key", "aria-label": "Main key for the return shortcut" });
  let shortcutOptions;
  function updateSessionControls() {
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
  row(control, "chord", "Shortcut to return to this computer", shortcut);
  function showShortcut() {
    const keys = MODS.filter(m => controls["chord_" + m].checked).map(m => modLabels[m]);
    keys.push(KEY_LABELS.get(controls.chord_key.value) ?? "Choose a key");
    const label = "Edit return shortcut, " + keys.join(" + ");
    if (shortcutSummary.getAttribute("aria-label") === label) return;
    shortcutSummary.setAttribute("aria-label", label);
    keycaps.replaceChildren(...keys.map(key => el("kbd", {}, key)));
  }
  on(shortcut, "keydown", e => {
    if (e.key !== "Escape" || !shortcut.open) return;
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
  const diagnosticStatus = el("p", { class: "settings-hint", role: "status", "data-role": "diagnostics-status" });
  const actions = el("div", { class: "settings-folder settings-log-actions" });
  for (const [cmd, label, success, failure] of [
    ["copy_diagnostics", "Copy diagnostics", "Diagnostics copied to the clipboard.", "Could not copy diagnostics. Try again."],
    ["open_log_folder", "Open log folder", "", "Could not open the log folder."],
  ]) {
    const button = el("button", { type: "button", "data-action": cmd }, label);
    button.addEventListener("click", async () => {
      button.disabled = true;
      diagnosticStatus.textContent = "";
      try {
        await ctx.ipc.invoke(cmd, {});
        diagnosticStatus.textContent = success;
      } catch {
        diagnosticStatus.textContent = failure;
      } finally {
        button.disabled = false;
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
    el("p", { class: "settings-hint", id: "settings-auto-update-help" }, "This preference saves immediately."));
  autoUpdateRow.hidden = os === "macos";
  const updateButton = el("button", { type: "button", "data-action": "app-update" }, "Check for updates");
  const updateStatus = el("p", { class: "settings-update-status", "data-role": "app-update-status", role: "status" });
  const progress = el("progress", { max: "100", "aria-label": "Update download progress" });
  const percent = el("span", { "aria-hidden": "true" });
  const updateProgress = el("div", { class: "settings-update-progress" });
  updateProgress.hidden = true;
  updateProgress.append(progress, percent);
  updates.append(appVersion, autoUpdateRow, updateButton, updateStatus, updateProgress);

  const experiments = group("experiment", "Experimental features", extras);
  const restart = el("p", { class: "settings-hint", "data-role": "experimental_restart" }, "Save and restart the app to apply these changes.");
  const restartButton = el("button", { type: "button", "data-action": "restart-backends" }, "Restart Tetituts");
  restartButton.hidden = true;
  const availableRows = el("div", { class: "settings-experimental" });
  const unavailable = el("details", { class: "settings-unavailable" });
  const unavailableSummary = el("summary");
  const unavailableRows = el("div");
  unavailable.append(unavailableSummary, unavailableRows);
  experiments.append(restart, restartButton, availableRows, unavailable);
  const expRows = new Map();
  const hints = {};
  for (const [k, label] of EXPERIMENTAL) {
    const id = "settings-experimental-" + k;
    expRows.set(k, row(availableRows, k, label, checkbox("exp_" + k, id), true, id));
    hints[k] = el("p", { class: "settings-hint", id: id + "-hint", "data-role": k + "-hint" });
    hints[k].hidden = true;
    expRows.get(k).append(hints[k]);
    controls["exp_" + k].setAttribute("aria-describedby", "settings-support-" + k + " " + id + "-hint");
  }

  const formErr = el("div", { class: "settings-error", "data-error": "form", role: "alert" });
  const dirtyNote = el("span", { class: "settings-hint", "data-role": "dirty-note", id: "settings-dirty-note" }, "You have unsaved changes.");
  dirtyNote.hidden = true;
  const save = el("button", { type: "button", "data-action": "save", "aria-disabled": "true" }, "Save");
  const discard = el("button", { type: "button", "data-action": "discard", "data-tooltip": "Restore the last saved settings" }, "Discard changes");
  discard.hidden = true;
  const footer = el("div", { class: "settings-footer" });
  const saved = el("span", { role: "status", "data-role": "saved" });
  footer.append(formErr, saved, dirtyNote, discard, save);
  form.append(footer);
  root.replaceChildren(el("h2", {}, "Settings"), form);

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
  const canSave = (dirty = hasChanges()) => !!draft.latest && dirty && !saving && !picking && !restartPending();
  const syncDirty = () => {
    const dirty = hasChanges();
    if (dirty) {
      save.setAttribute("data-dirty", "true");
      save.setAttribute("aria-describedby", "settings-dirty-note");
    } else {
      save.removeAttribute("data-dirty");
      save.removeAttribute("aria-describedby");
    }
    dirtyNote.hidden = !dirty;
    if (!dirty && doc.activeElement === discard) save.focus?.({ preventScroll: true });
    discard.hidden = !dirty;
    discard.disabled = !draft.latest || saving || picking || restartPending();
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
    const endpoint = actual.listening ? `Listening on port ${actual.port}.` : "Not listening.";
    const status = mismatch ? `${endpoint} Saved port ${s.port} is unavailable. ${bindError}`.trim() : endpoint;
    if (mismatch && listener.getAttribute("data-state") !== "error") network.open = true;
    if (listener.textContent !== status) listener.textContent = status;
    listener.setAttribute("data-state", mismatch ? "error" : actual.listening ? "listening" : "off");
    retry.hidden = !mismatch;
    retry.disabled = retrying || saving || restartPending() || hasChanges();
  }
  on(retry, "click", async () => {
    if (retry.hidden || retry.disabled) return;
    retrying = true;
    showListener();
    try { await ctx.ipc.invoke("set_listening", { on: true }); }
    catch (e) { bindError = errText(e); }
    finally { retrying = false; if (alive) showListener(); }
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
    // Setelan yang sudah menyala (mis. berkas dari OS lain) tetap bisa dimatikan.
    const lock = restartPending() || (sharedOff && !controls.shared_pointer.checked);
    controls.shared_pointer.disabled = lock;
    if (lock) controls.shared_pointer.setAttribute("disabled", "");
    else controls.shared_pointer.removeAttribute("disabled");
    if (mine("receive_dir")) { draftDir = s.receive_dir ?? ""; draftDirLabel = ""; showDir(); }
    for (const m of MODS) if (mine(`chord_${m}`)) controls[`chord_${m}`].checked = !!s.chord?.[m];
    if (mine("chord_key")) controls.chord_key.value = s.chord?.key ?? "";
    showShortcut();
    if (mine("diagnostics")) controls.diagnostics.checked = s.diagnostics !== false;
    if (mine("auto_accept_files")) controls.auto_accept_files.checked = !!s.auto_accept_files;
    if (mine("autostart")) controls.autostart.checked = !!s.autostart;
    for (const [k] of EXPERIMENTAL) if (mine(`exp_${k}`)) controls[`exp_${k}`].checked = !!s.experimental?.[k];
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
      restartButton.hidden = true;
      return;
    }
    const enabled = effective().experimental;
    const available = availableBackends(support, os, backends);
    const caps = backends.caps ?? [];
    // RemoteDesktop and its clipboard grant share a session. Offer an
    // explicit retry after revocation without repeatedly prompting the user.
    const retryPortal = available.wayland && enabled.wayland && backends.wayland &&
      (!caps.includes("control_target") || !caps.includes("clip_text"));
    const pending = [];
    if (available.ble && !!draft.latest.experimental.ble !== backends.ble) pending.push("Bluetooth");
    if (available.wayland && !!enabled.wayland !== backends.wayland) pending.push("Wayland");
    const message = pending.length
      ? `Restart Tetituts to apply your ${pending.join(" and ")} changes.`
      : retryPortal ? "After changing desktop permissions, restart Tetituts to request access again."
      : available.wayland ? "Wayland changes require a restart. Other changes apply when saved." : "Changes apply when saved.";
    if (restart.textContent !== message) restart.textContent = message;
    restart.hidden = !message;
    restartButton.hidden = !pending.length && !retryPortal;
    restartButton.disabled = dirty || picking || saving || restartPending();
    const hint = (key, text) => {
      const note = hints[key];
      if (note.textContent !== text) note.textContent = text;
      note.hidden = !text;
    };
    const radio = backends.radio;
    hint("drag_native", !available.drag ? "" :
      "Drop files on a device in Home or Sharing, then review and send. On the receiving computer, drag a saved item from Sharing to a folder to copy it." +
      (["windows", "macos"].includes(backends.session) ? " For cross-screen dragging, open Workspace → Devices → Permissions and settings." : ""));
    hint("ble", !available.ble ? "" : backends.ble && !enabled.ble
      ? "Saving will disconnect Bluetooth sessions and stop discovery."
      : !backends.ble
      ? "Find nearby computers without Wi-Fi. Your system may ask for Bluetooth access."
      : bluetoothHint(radio));
    const input = caps.includes("control_source") ? "Input capture available" : "Input capture unavailable";
    const target = caps.includes("control_target") ? "remote input ready" : "remote input not ready";
    const clipboard = caps.includes("clip_text") ? "text clipboard available" : "text clipboard unavailable";
    hint("wayland", !available.wayland ? "" : !backends.wayland
      ? "Use the desktop portals to share input. Approve the system prompts after restart. File transfers also work without input access."
      : `${input}, ${target}, ${clipboard}. Check your desktop portal permissions if a feature is missing.`);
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
      shared_pointer: LABEL_UNVERIFIED,
      controller: supportFor(support, { os: local, role: "controller", feature: "capture", route: "lan" }),
      auto_accept_files: supportFor(support, { os: local, feature: "file_transfer", route: "lan" }),
      drag_native: available.drag ? supportFor(support, { os: local, feature: "drop_zone", route: "lan" }) : LABEL_NOT_DONE,
      ble: available.ble ? supportFor(support, { os: local, route: "ble" }) : LABEL_NOT_IN_BUILD,
      wayland: !["linux", "linux_wayland"].includes(local) ? "Only available on Linux" :
        backends && backends.session !== "wayland" ? "Sign in to a Wayland session to use this feature." :
        available.wayland ? supportFor(support, { os: "linux_wayland", route: "lan" }) : LABEL_NOT_IN_BUILD,
    };
    for (const [k, node] of Object.entries(supports)) renderSupportLabel(node, labels[k]);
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
      const active = [...expRows].filter(([k]) => !inert[k]).map(([, row]) => row);
      availableRows.replaceChildren(...active);
      unavailableRows.replaceChildren(...unavailableKeys.map(k => expRows.get(k)));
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
    draft.edit(f, saving);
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

  async function doSave() {
    if (!canSave()) return;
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
    saving = true;
    syncDirty();
    save.setAttribute("aria-busy", "true");
    save.textContent = "Saving…";
    try {
      const res = await ctx.ipc.invoke("settings_set", { patch: request.patch });
      if (!alive) return;
      const appliedRev = request.accept(res);
      syncDirty();
      fill();
      const pending = hasChanges() ? " You still have unsaved changes." : "";
      success("Settings saved." + pending, `Settings saved${appliedRev === null ? "" : ` (revision ${appliedRev})`}.${pending}`);
    } catch (e) {
      if (e?.code === "settings_conflict") draft.rebase();
      if (alive) formErr.textContent = `Could not save settings. ${errText(e)}`;
    } finally {
      saving = false;
      save.removeAttribute("aria-busy");
      save.textContent = "Save";
      if (alive) syncDirty();
    }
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

  let availableVersion = null;
  let checkingOrInstalling = false;
  let updateNotice = 0;
  let waitingForEdits = false;
  const versionReady = () => `Version ${availableVersion} is available. Tetituts will restart after installation.`;
  function showUpdateBlock() {
    waitingForEdits = picking || saving || hasChanges();
    const text = picking ? "Finish choosing a folder before installing the update."
      : saving ? "Wait for your settings to finish saving."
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
    if (checkingOrInstalling || (relaunching && !onLaunch)) return;
    checkingOrInstalling = true;
    let restarting = false;
    let unlock;
    updateButton.setAttribute("aria-disabled", "true");
    updateButton.setAttribute("aria-busy", "true");
    try {
      if (!availableVersion) {
        updateStatus.textContent = "Checking for updates…";
        availableVersion = await ctx.ipc.invoke("app_update_check");
        if (!alive) return;
        updateStatus.textContent = availableVersion ? versionReady() : "Tetituts is up to date.";
        ctx.update_available?.(availableVersion);
        if (!availableVersion || !onLaunch || relaunching || os === "macos" || !autoUpdate.checked) {
          if (availableVersion && onLaunch) announceUpdate(`Tetituts ${availableVersion} is available.`);
          return;
        }
      }
      if (picking || saving || hasChanges()) {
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
    if (e.key !== "Enter" || e.isComposing || e.keyCode === 229 || e.repeat || !canSave()) return;
    e.preventDefault?.();
    void doSave();
  };
  on(controls.name, "keydown", onEnter);
  on(controls.port, "keydown", onEnter);
  on(save, "click", () => { void doSave(); });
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
  ctx.ipc.invoke("app_update_info").then(async (info) => {
    if (info.profile) autoUpdateKey = AUTO_UPDATE_KEY + "." + info.profile;
    if (info.enabled) await Promise.all([stopProgress?.ready, ctx.firstState]);
    if (!alive) return;
    updates.hidden = false;
    appVersion.textContent = `Version ${info.version}`;
    updateButton.hidden = !info.enabled;
    if (!info.enabled) {
      autoUpdateRow.hidden = true;
      const reason = info.reason || "Updates are unavailable in this build.";
      appVersion.textContent += ` · ${reason}`;
      return;
    }
    if (os === "macos") { void doUpdate(true); return; }
    try {
      autoUpdate.checked = doc.defaultView.localStorage.getItem(autoUpdateKey) === "true";
      autoUpdate.removeAttribute("disabled");
    } catch {
      updateStatus.textContent = "Could not load the automatic update setting.";
    }
    void doUpdate(true);
  }).catch(() => {});

  // ---- muat awal: settings_get, cadangan state.settings ----
  showSupport();
  (async () => {
    let s;
    try { s = await ctx.ipc.invoke("settings_get"); } catch (e) {
      s = ctx.state?.get?.()?.settings;
      if (!s && alive) formErr.textContent = `Could not load settings. ${errText(e)}`;
    }
    if (alive && !draft.latest && draft.observe(s)) { fill(); syncDirty(); }
  })();

  return {
    listenFailed(message) { bindError = message; showListener(); },
    update(state) {
      if (!alive) return;
      support = state?.support;
      backends = state?.backends;
      updateSessionControls();
      showSupport();
      // Pengaturan berubah dari luar panel: ikuti, kecuali kontrol yang sedang disunting.
      if (draft.observe(state?.settings, state?.settings_rev, saving)) {
        actual = state.me ?? actual;
        if (!state.settings.listening || (actual?.listening && actual.port === state.settings.port)) bindError = "";
        fill();
        syncDirty();
      }
    },
    unmount() {
      if (!alive) return;
      alive = false;
      clearSuccess();
      subscriptions.clear();
      root.replaceChildren();
    },
  };
}

import { element, listenerScope, liveError, liveStatus } from "../lib/dom.js";
import { helpButton } from "../lib/help.js";
import { onTextKey } from "../lib/keyboard.js";
import { deviceCode, deviceLabel } from "../lib/device-label.js";
import { listenerRecovery, resultListener } from "../lib/state.js";
import { pairingProblem, pairingRequests, pairingRetryHint, pairingWindow } from "../lib/pairing.js";
import { LABEL_NOT_IN_BUILD, LABEL_UNVERIFIED, availableBackends, bleProblem, bluetoothHint, localOs, matrixOs, renderSupportLabel, supportFor, supportNotice } from "../lib/support.js";
import { DEFAULT_PORT, isIpLiteral, parseManual, sortAddresses, validBleId } from "../lib/addresses.js";
import { candidatePages, createAddressPicker, lanDiscovery, localAddressList } from "../lib/discovery.js";

export { DEFAULT_PORT, parseManual, preferredAddress, sortAddresses, validHost } from "../lib/addresses.js";
export { lanDiscovery, localAddressList } from "../lib/discovery.js";
export { PAIR_EXPIRED } from "../lib/pairing.js";

export const LIMIT_MESSAGE =
  "That computer already has 8 manual addresses. Remove one before adding another.";

// ---- Galat invoke ----
const ERROR_TEXT = {
  alamat_manual_penuh: LIMIT_MESSAGE,
  belum_tersedia: "This feature is unavailable in this version.",
};
export function errorText(e) {
  if (typeof e?.code === "string" && Object.hasOwn(ERROR_TEXT, e.code)) return ERROR_TEXT[e.code];
  const message = typeof e === "string" ? e : e?.message;
  return typeof message === "string" && message.trim() ? message : "Could not complete the request. Try again.";
}

// ---- Tailscale ----
const TS_TEXT = {
  running: "Tailscale is running",
  stopped: "Tailscale is stopped or signed out",
  absent: "Tailscale was not found",
  unknown: "Tailscale status is unknown",
};
const TS_ABSENT_ADVICE = "Install Tailscale from tailscale.com/download, then sign in to your Tailscale network.";
const TS_EXPLAIN = "Tailscale is optional. Tetituts can connect directly over your local network. To use Tailscale, connect both computers to the same tailnet.";
const STEP_LABEL = { resolve: "Address lookup", tcp: "TCP connection", tls: "Secure connection (TLS)", trust: "Computer identity" };
const STATUS_TEXT = { ok: "Succeeded", failed: "Failed", skipped: "Skipped" };
const OWN_ADDRESS = "That is this computer’s own address. Enter the other computer’s address.";
const PAIR_SENT = "Pairing request sent. If no code appears, select Connect a computer on the other computer and try again.";
// Allow for name resolution, up to four TCP attempts and the handshake.
const DIAGNOSIS_TIMEOUT_MS = 25000;
// Retain a distinct ID across remounts and repeated clicks in the same tick.
let lastDiagnosisId = 0;
// Written so that both computers can show exactly the same steps.
const STEPS = [
  "On the other computer, open Tetituts and select Connect a computer.",
  "When a computer appears, select Connect next to its name. Doing this on one side is enough.",
  "Check that both screens show the same six digits. Then choose what to share.",
];

export function mount(root, ctx) {
  const doc = root.ownerDocument;
  const { ipc } = ctx;
  const { on, clear } = listenerScope();
  let alive = true;
  let current = null; // AppState terakhir
  const pairing = pairingRequests(ctx, root, { onWindowChange: renderMe });
  let diagnosis = null;
  let addressRevision = 0;
  let pairedSig = null;
  const connectionRequests = new Map();
  let lanSig = null;
  let tsSig = null;
  let bleSig = null;

  const h = element.bind(null, doc);
  function setText(el, text) {
    el.textContent = text ?? "";
    el.hidden = !text;
    // An error always comes with a way to look it up.
    const help = helpFor.get(el);
    if (help) help.hidden = !text;
  }
  const helpFor = new Map();
  function withHelp(el, topic, about) {
    const help = helpButton(doc, ctx, topic, about);
    help.hidden = true;
    helpFor.set(el, help);
    return help;
  }

  function rowButton(action, label, fn) {
    const b = h("button", { type: "button", "data-action": action }, label);
    b.addEventListener("click", (e) => { if (alive) fn(e); });
    return b;
  }

  function button(action, label, fn) {
    const b = h("button", { type: "button", "data-action": action }, label);
    on(b, "click", fn);
    return b;
  }

  // ---- fixed frame (inputs are never rebuilt) ----
  const errorEl = h("p", { "data-role": "error", ...liveError });
  const statusEl = h("p", { "data-role": "status", ...liveStatus });
  const commonSupport = h("p", { class: "ui-badge", "data-role": "common-support" });
  const errorHelp = withHelp(errorEl, "connect", "connecting computers");
  errorEl.hidden = true;
  statusEl.hidden = true;

  function supportLabel() {
    const support = h("p", { class: "ui-badge", "data-role": "support" });
    support.hidden = true;
    return support;
  }
  // The usual way in stays visible. Every other route folds under its name.
  function route(name, title) {
    const s = h("div", { class: "connect-route", "data-section": name });
    const box = h("details");
    const summary = h("summary");
    const note = h("span", { "data-role": "route-note" });
    summary.append(h("span", {}, title), note);
    const support = supportLabel();
    box.append(summary, support);
    s.append(box);
    return { s, box, note, support };
  }
  const lan = { s: h("section", { class: "panel-group", "data-section": "lan" }), support: supportLabel() };
  lan.s.append(h("h3", { class: "group-title", "data-icon": "network", tabindex: "-1" }, "Computers on this network"), lan.support);
  const discovery = lanDiscovery(ctx);
  const addresses = localAddressList(doc, ctx.notify, ctx.toast);
  const lanError = h("p", { "data-role": "lan-error", ...liveError });
  lanError.hidden = true;
  const lanRetry = button("lan-retry", "Try again", () => startLan(true));
  lanRetry.hidden = true;
  const lanErrBox = h("div", { class: "connect-lan-err" });
  lanErrBox.append(lanError, lanRetry);
  lanErrBox.hidden = true;
  const lanList = h("ul", { class: "ui-rows", "data-role": "lan-list" });
  const lanEmpty = h("div", { class: "ui-empty" });
  const lanSearch = button("lan-search", "Search again", () => startLan(true));
  const lanPermission = button("network-permission", "Check Local Network access", () => ctx.show("onboarding"));
  lanPermission.hidden = true;
  const lanEmptyActions = h("div", { class: "connect-actions" });
  lanEmptyActions.append(lanPermission, lanSearch);
  lanEmpty.append(h("p", { "data-role": "lan-empty" },
    "Looking for computers… Open Connect a computer on the other one. Both need the same Wi-Fi or wired network."), lanEmptyActions);
  const showLanEmpty = show => { lanEmpty.hidden = !show; };
  const lanPages = createPages("lan", "local computers", lanList, c => candidateRow(c, false));
  lan.s.append(lanErrBox, lanEmpty, lanPages.tools, lanList);

  // Saved computers that are offline reconnect without a new code.
  const paired = h("section", { class: "panel-group", "data-section": "paired" });
  const pairedList = h("ul", { class: "ui-rows", "data-role": "paired-list" });
  paired.append(h("h3", { class: "group-title", "data-icon": "devices", tabindex: "-1" }, "Already paired, offline"), pairedList);
  paired.hidden = true;

  // The receiving side of the same task, with its time limit always visible.
  const me = h("section", { class: "panel-group connect-ready", "data-section": "me", "aria-labelledby": "connect-ready-title" });
  const meText = h("div");
  const meHint = h("p", { "data-role": "pairing-hint" },
    "This computer isn’t accepting requests. You can still connect to a computer in the list.");
  const meOpen = h("p", { "data-role": "pairing-open", ...liveStatus });
  const meLeft = h("p", { "data-role": "countdown", role: "timer" });
  const meOff = h("p", { "data-role": "listening-off" },
    "Incoming connections are off. Turn them on in Settings to receive requests. You can still connect to a computer in the list.");
  const retryBtn = pairing.retryButton();
  const allowBtn = button("pairing-open", "Accept requests for 60 seconds", () => { if (!allowBtn.hidden) act(() => pairing.setWindow(true)); });
  const stopBtn = button("pairing-close", "Stop", () => { if (!stopBtn.hidden) act(() => pairing.setWindow(false)); });
  stopBtn.setAttribute("aria-label", "Stop accepting requests");
  const settingsBtn = button("settings", "Open Settings", () => ctx.show("settings", { listening: true }));
  const meActions = h("div", { class: "connect-actions" });
  meActions.append(allowBtn, retryBtn, stopBtn, settingsBtn);
  meText.append(h("h3", { id: "connect-ready-title", class: "group-title", "data-icon": "computer" }, "This computer"), meHint, meOpen, meLeft, meOff);
  const firewallHelp = h("details", { "data-role": "firewall-help" });
  const firewallText = h("p");
  firewallHelp.append(h("summary", {}, "Can’t connect over the local network?"), firewallText);
  const meDetails = h("details", { "data-role": "local-details" });
  const meSummary = h("summary");
  const meId = h("code", { "data-role": "local-id" });
  meDetails.append(meSummary, meId, addresses.root,
    button("network-settings", "Port and incoming connections", () => ctx.show("settings", { network: true })));
  me.append(meText, meActions);

  const manual = route("manual", "By address");
  const manualBox = manual.box;
  const showManual = () => manualBox.setAttribute("open", "");
  const hostInput = h("input", {
    type: "text", "data-field": "host", placeholder: "192.168.1.20", spellcheck: "false", autocapitalize: "none",
    "aria-describedby": "connect-host-hint",
  });
  hostInput.value = "";
  onTextKey(hostInput, "Enter", e => {
    if (pairing.pending()) return;
    e.preventDefault?.();
    act(pairManual, manualBox);
  }, on);
  function addressChanged() {
    addressRevision++;
    hostInput.removeAttribute("aria-invalid");
    clearDiagnosis();
    if (manualBox.contains(errorEl)) {
      showError("");
      setText(statusEl, "");
    }
  }
  on(hostInput, "input", addressChanged);
  const hostLabel = h("label", {}, "Address of the other computer");
  hostLabel.append(hostInput);
  const fields = h("div", { class: "connect-fields" });
  fields.append(hostLabel);
  const hostHint = h("p", { "data-role": "host-hint", id: "connect-host-hint" });
  const actions = h("div", { class: "connect-actions" });
  actions.append(
    button("pair", "Connect", () => { if (!pairing.pending()) act(pairManual, manualBox); }),
    button("check", "Check connection", () => act(checkManual, manualBox)),
  );
  manualBox.append(fields, hostHint, actions);

  const ts = route("tailscale", "Tailscale");
  const tsStatus = h("p", { "data-role": "ts-status" });
  const tsDetail = h("p", { "data-role": "ts-detail" });
  const tsDetails = h("details");
  tsDetails.append(h("summary", {}, "Check details"), tsDetail);
  const tsAdvice = h("p", { "data-role": "ts-advice" });
  const tsExplain = h("p", { "data-role": "ts-explain" }, TS_EXPLAIN);
  const tsIps = h("p", { "data-role": "ts-ips" });
  const tsName = h("p", { "data-role": "ts-name" });
  const tsList = h("ul", { class: "ui-rows", "data-role": "ts-list" });
  const tsCheck = button("ts-probe", "Check Tailscale", checkTailscale);
  const tsResult = h("p", { "data-role": "ts-result", ...liveStatus });
  tsResult.hidden = true;
  let tsRequest = null;
  for (const e of [tsDetail, tsAdvice, tsIps, tsName]) e.hidden = true;
  const tsPages = createPages("tailscale", "Tailscale computers", tsList, c => candidateRow(c, true));
  ts.box.append(
    tsStatus, tsAdvice, tsIps, tsName, tsDetails,
    tsExplain,
    tsCheck, tsResult, tsPages.tools, tsList,
  );

  const ble = route("ble", "Bluetooth");
  const enableBle = button("bluetooth-settings", "Set up Bluetooth", () => {
    if (!enableBle.hidden) ctx.show("settings", { bluetooth: true });
  });
  enableBle.hidden = true;
  const bleStatus = h("p", { "data-role": "ble-status", ...liveStatus });
  const bleError = h("p", { "data-role": "ble-error", ...liveError });
  const bleHelp = withHelp(bleError, "experimental", "Bluetooth");
  const bleList = h("ul", { class: "ui-rows", "data-role": "ble-list" });
  bleStatus.hidden = true;
  bleError.hidden = true;
  const bleScan = button("ble-scan", "Find computers", () => toggleBle());
  const bleIncoming = h("p", { "data-role": "ble-incoming", ...liveStatus });
  const incomingRetry = listenerRecovery(ctx, renderRadio);
  const bleRetry = button("ble-retry", "Retry incoming connections", () => {
    if (bleRetry.hidden || !visible() || !bleEnabled()) return;
    void incomingRetry.start();
  });
  const blePages = createPages("ble", "Computers found over Bluetooth", bleList, bleRow);
  ble.box.append(
    h("p", { "data-role": "ble-help" }, "Turn on Bluetooth in Tetituts on both computers. Open Connect a computer on each, then find the other one here."),
    bleIncoming, bleRetry, bleScan, bleStatus, bleError, bleHelp, blePages.tools, bleList,
  );
  ble.s.hidden = true;

  const diagEl = h("div", { class: "panel-group", "data-role": "diagnosis", "aria-live": "polite" });
  diagEl.hidden = true;

  const head = h("div", { class: "connect-head" });
  head.append(h("h2", {}, "Connect a computer"), commonSupport);
  const steps = h("ol", { "data-role": "steps" });
  steps.append(...STEPS.map((t) => h("li", {}, t)));
  const others = h("section", { class: "panel-group", "data-section": "other" });
  others.append(h("h3", { class: "group-title", "data-icon": "devices" }, "Other ways to connect"),
    manual.s, ts.s, ble.s, enableBle, meDetails, firewallHelp);
  const leftCol = h("div", { class: "connect-col" });
  leftCol.append(lan.s, diagEl, paired);
  const rightCol = h("div", { class: "connect-col" });
  rightCol.append(others);
  const grid = h("div", { class: "connect-grid" });
  grid.append(leftCol, rightCol);
  const messages = h("div", { class: "connect-messages" });
  messages.append(errorEl, errorHelp, statusEl);
  root.append(head, steps, me, messages, pairing.statusCheck(), grid);

  // ---- aksi ----
  function showError(msg) { setText(errorEl, msg); }
  // Galat dan status tampil di atas kisi; aksi formulir manual (di dasar kolom) menampilkannya
  // di bawah tombolnya sendiri (`where`).
  async function act(fn, where = messages) {
    const revision = addressRevision;
    where.append(errorEl, errorHelp, statusEl);
    showError("");
    setText(statusEl, "");
    try {
      await fn();
    } catch (e) {
      if (alive && (where !== manualBox || revision === addressRevision)) showError(errorText(e));
    }
  }

  /** Alamat kanonis dari kolom manual, atau null setelah menampilkan galat (tanpa invoke). */
  function manualTarget() {
    const self = current?.me;
    let p = parseManual(hostInput.value, self?.port || DEFAULT_PORT);
    const own = [...(self?.addresses ?? []), ...(self?.tailscale?.addresses ?? [])];
    if (p.ok && own.some((a) => parseManual(a, self.port || DEFAULT_PORT).canonical === p.canonical)) p = { ok: false, message: OWN_ADDRESS };
    if (p.ok) { hostInput.removeAttribute("aria-invalid"); return p.canonical; }
    hostInput.setAttribute("aria-invalid", "true");
    showError(p.message);
    return null;
  }

  function clearDiagnosis() {
    clearTimeout(diagnosis?.timer);
    diagnosis = null;
    diagEl.hidden = true;
    diagEl.replaceChildren();
  }
  async function diagnose(canonical, refocus = false) {
    if (diagnosis?.endpoint === canonical && diagnosis.timer != null) return;
    clearTimeout(diagnosis?.timer);
    lastDiagnosisId = Math.max(Date.now(), lastDiagnosisId + 1);
    const request = diagnosis = { endpoint: canonical, id: lastDiagnosisId, refocus };
    request.timer = setTimeout(() => {
      if (alive && diagnosis === request) renderDiagnosis([]);
    }, DIAGNOSIS_TIMEOUT_MS);
    request.timer.unref?.();
    diagEl.replaceChildren(h("p", { "data-role": "diag-pending" }, `Checking ${canonical}…`));
    diagEl.hidden = false;
    showManual();
    try {
      const ready = checks.active || await checks.ready();
      if (!alive || diagnosis !== request || request.timer == null) return;
      if (!ready) {
        throw new Error("Connection checks are unavailable. Select Check connection to try again.");
      }
      await ipc.invoke("diagnose", { endpoint: canonical, request_id: request.id });
    } catch (e) {
      if (diagnosis !== request || request.timer == null) return;
      clearDiagnosis();
      throw e;
    }
  }

  function pairEndpoint(endpoint, name, statusTarget = statusEl, errorTarget = errorEl) {
    const address = endpoint.type === "ip" ? endpoint.value : null;
    const revision = addressRevision;
    const manual = manualBox.contains(statusTarget);
    const valid = () => !manual || revision === addressRevision;
    if (address) clearDiagnosis();
    setText(statusTarget, "Sending pairing request…");
    return pairing.start(endpoint, () => {
      if (valid()) setText(statusTarget, PAIR_SENT);
    }, (ev, earlier) => {
      if (earlier && ev.why === "unconfirmed") pairing.reportEarlier(name, pairingProblem(ev.why).message);
      if (!valid()) return;
      if (manual) showManual();
      setText(errorTarget, "");
      setText(statusTarget, ev.ok ? "Paired." : "");
      if (ev.ok) {
        // This side chose the computer, so it no longer needs to accept requests.
        const { open, reviewing } = pairingWindow(ctx, current?.pairing);
        if (open && !reviewing) pairing.setWindow(false).catch(() => {});
        if (address && diagnosis?.endpoint === address) clearDiagnosis();
        return;
      }
      const problem = pairingProblem(ev.why, address);
      setText(errorTarget, problem.message);
      if (address && problem.diagnose) diagnose(address).catch(() => {});
      else if (address && diagnosis?.endpoint === address) clearDiagnosis();
    }, name).catch(e => {
      if (!alive || !valid()) return;
      setText(statusTarget, "");
      setText(errorTarget, address ? errorText(e) : bleErrorText(e));
    });
  }
  const pair = (canonical, name) => pairEndpoint({ type: "ip", value: canonical }, name);

  function renderTailscaleCheck() {
    const status = current?.discovery;
    if (tsRequest && status?.tailscale_revision != null && status.tailscale_revision !== tsRequest.revision) {
      finishTailscaleCheck("Check complete.");
    }
    const busy = !!tsRequest || !!status?.tailscale_checking;
    if (busy) tsCheck.setAttribute("aria-disabled", "true");
    else tsCheck.removeAttribute("aria-disabled");
    if (!tsRequest && busy && !tsResult.hidden) setText(tsResult, "");
  }
  function finishTailscaleCheck(text, failed = false) {
    clearTimeout(tsRequest?.timer);
    tsRequest = null;
    tsResult.setAttribute("aria-live", failed ? "assertive" : "polite");
    setText(tsResult, text);
  }
  async function checkTailscale() {
    if (!alive || tsRequest || current?.discovery?.tailscale_checking) return;
    const request = tsRequest = { revision: current?.discovery?.tailscale_revision };
    const finish = (text, failed) => {
      if (!alive || tsRequest !== request) return;
      finishTailscaleCheck(text, failed);
      renderTailscaleCheck();
    };
    request.timer = setTimeout(() => finish("No check result received. Check Tailscale and try again.", true), 10000);
    request.timer.unref?.();
    tsResult.setAttribute("aria-live", "polite");
    setText(tsResult, "Checking Tailscale…");
    renderTailscaleCheck();
    try {
      await ipc.invoke("tailscale_probe", {});
      // Older engines acknowledge the request without a completion revision.
      if (request.revision == null) finish("Check requested.");
    } catch (e) {
      finish(errorText(e), true);
    }
  }

  // Search only after a user action, while this panel is visible.
  let bleActive = false;
  let emptyScanTimer;
  let bleRequest = 0;
  let blePending = null;
  let acceptedScan = 0;
  let scanFloor = 0;
  const bleEnabled = () => !!current?.settings?.experimental?.ble &&
    availableBackends(current?.support, ctx.os, current?.backends).ble;
  const bleReady = () => bleEnabled() && (!current?.backends || !!current.backends.radio);
  function bleErrorText(e) {
    if (e?.code !== "belum_tersedia") return errorText(e);
    if (ble.support.textContent === LABEL_NOT_IN_BUILD) return "This build of Tetituts does not include Bluetooth.";
    return "Check Bluetooth in Settings and allow access on this computer, then try Find computers again.";
  }
  const visible = () => alive && !root.hasAttribute("hidden") && doc.visibilityState !== "hidden";
  function renderRadio() {
    const runtime = current?.backends;
    const radio = runtime?.radio;
    const incoming = bleProblem(radio?.advertising, true);
    const bothFailed = incoming && bleProblem(radio?.scan) && (!bleActive || radio.scan_id > scanFloor);
    // An explicit search can reopen a radio that failed during startup.
    bleScan.disabled = !bleEnabled();
    const focused = doc.activeElement === bleRetry;
    bleRetry.hidden = !bleEnabled() || !incoming || !current?.me?.listening || !current?.settings?.listening;
    const progress = incomingRetry.observe(bleRetry, bleRetry.hidden ? null : "bluetooth");
    if (focused && bleRetry.hidden && visible()) (bleScan.disabled ? enableBle : bleScan).focus?.();
    const note = progress || (!runtime ? "" :
      !radio ? bluetoothHint(null) :
      bothFailed ? bluetoothHint(radio) :
      incoming || (radio.advertising === "active" ? "Computers nearby can find this one." :
        radio.advertising === "starting" ? "Making this computer discoverable…" :
        "To let the other computer find this one, enable incoming connections in Settings."));
    if (bleIncoming.textContent !== note) setText(bleIncoming, note);
    else bleIncoming.hidden = !note;
    // A previous scan's error may still be in flight while Retry starts.
    if (!bleActive || !radio || radio.scan_id <= scanFloor) return;
    const error = bleProblem(radio.scan);
    if (error || radio.scan === "idle") {
      bleActive = false;
      ++bleRequest;
      renderBleButton();
      if (error && visible()) setText(bleError, bothFailed && radio.scan === "unsupported"
        ? "This adapter cannot search over Bluetooth." : error);
    }
  }
  function renderBleButton() {
    clearTimeout(emptyScanTimer);
    bleScan.textContent = bleActive ? "Stop searching" : "Find computers";
    bleScan.setAttribute("aria-pressed", String(bleActive));
    setText(bleStatus, bleActive ? "Searching over Bluetooth…" : "");
  }
  function setBle(on) {
    if (on === bleActive || (on && (!bleEnabled() || !visible()))) return;
    const request = ++bleRequest;
    scanFloor = Infinity;
    bleActive = on;
    renderBleButton();
    // Tauri may schedule two async commands out of order. In particular,
    // the final stop must follow a pending start, even after unmount.
    const apply = async () => {
      if (on && (request !== bleRequest || !bleEnabled() || !visible())) return;
      const floor = Math.max(acceptedScan, current?.backends?.radio?.scan_id ?? 0);
      if (on) scanFloor = floor;
      try {
        await ipc.invoke("ble_browse", { on });
        if (on) acceptedScan = floor + 1;
        if (on && request === bleRequest && bleActive) {
          emptyScanTimer = setTimeout(() => {
            // Stopping drops the radio's candidates. Keep the list intact
            // while a user is reviewing results or selecting a device.
            if (request !== bleRequest || !bleActive || !visible() || hasBluetoothResults()) return;
            setBle(false);
            setText(bleStatus, "No computers found over Bluetooth in one minute. Check that Bluetooth and incoming connections are on at the other computer, then select Find computers.");
          }, 60000);
          emptyScanTimer.unref?.();
        }
      } catch (e) {
        if (request !== bleRequest || !alive) return;
        if (on) bleActive = false;
        if (visible() && bleEnabled()) setText(bleError, bleErrorText(e));
        renderBleButton();
      }
    };
    renderNotes();
    const pending = blePending ? blePending.then(apply) : apply();
    blePending = pending;
    return pending.finally(() => { if (blePending === pending) blePending = null; });
  }
  const bluetoothCandidate = c => c.source === "ble" && validBleId(c.ble_id);
  const hasBluetoothResults = () => bleReady() && current?.candidates?.some(bluetoothCandidate);
  function toggleBle() {
    setText(bleError, "");
    return setBle(!bleActive);
  }
  const stopBle = () => (bleActive ? setBle(false) : undefined);

  // ---- LAN: penemuan otomatis sejak panel dipasang, apa pun visibilitasnya; berhenti saat unmount ----
  let lanOn = false;
  let lanRequest = 0;
  let lanInterrupted = false;
  function reportLanError(message) {
    discovery.error = message;
    setText(lanError, message);
    lanRetry.hidden = lanError.hidden;
    lanErrBox.hidden = lanError.hidden;
    showLanEmpty(current && lanList.children.length === 0 && !message);
    if (message) showManual();
    discovery.dispatchEvent(new Event("change"));
  }
  function startLan(refresh = false) {
    lanOn = true;
    const request = ++lanRequest;
    reportLanError("");
    ipc.invoke("lan_browse", refresh ? { on: true, refresh: true } : { on: true }).catch((e) => {
      if (alive && request === lanRequest) reportLanError(`Local network discovery failed. ${errorText(e)}`);
    });
  }
  discovery.retry = () => startLan(true);
  function syncVisibility() {
    if (!visible() || !bleEnabled()) {
      stopBle();
      if (!bleStatus.hidden) setText(bleStatus, "");
      if (!bleError.hidden) setText(bleError, "");
    }
  }
  if (doc.addEventListener) on(doc, "visibilitychange", syncVisibility);

  async function checkManual() {
    const a = manualTarget();
    if (a) await diagnose(a);
  }

  async function pairManual() {
    const a = manualTarget();
    if (a) await pair(a);
  }

  const addressPicker = createAddressPicker(doc, clearDiagnosis);
  function candidateAddr(first) {
    if (!first) { showError("This computer has no address yet."); return null; }
    const p = parseManual(first, current?.me?.port || DEFAULT_PORT);
    if (!p.ok) { showError(`${first}: ${p.message}`); return null; }
    return p.canonical;
  }

  function bleRow(c) {
    const li = h("li", { "data-candidate": c.name, "data-cand-addrs": c.ble_id ?? "" });
    li.append(h("span", { "data-role": "name" }, c.name));
    if (c.rssi != null) li.append(h("span", { "data-role": "rssi" }, ` ${c.rssi} dBm`));
    if (c.paired_hint) li.append(h("span", { "data-role": "paired" }, "Already paired"));
    li.append(rowButton("pair", c.paired_hint ? "Pair again" : "Connect", () => {
      if (pairing.pending() || !bleReady() || !visible() || !Array.from(bleList.children).includes(li)) return;
      setText(bleError, "");
      return pairEndpoint({ type: "ble", value: c.ble_id }, c.name, bleStatus, bleError);
    }));
    labelCandidateButtons(li, c.name);
    return li;
  }

  function labelCandidateButtons(row, name) {
    for (const b of row.querySelectorAll("button")) b.setAttribute("aria-label", `${b.textContent} · ${name}`);
  }

  function createPages(scope, label, list, row) {
    return candidatePages(doc, scope, label, matches => {
      keepFocus(list, () => list.replaceChildren(...matches.map(({ candidate }) => row(candidate))));
      // With a single new computer in the list, connecting to it is the next step.
      if (scope === "lan" && matches.length === 1 && !matches[0].candidate.paired_hint) {
        list.querySelector('[data-action="pair"]')?.classList.add("ui-primary");
      }
      if (pairing.pending()) pairing.refresh();
    });
  }

  // Daftar kandidat dibangun ulang saat discovery berubah: kembalikan fokus ke kontrol yang
  // sama pada kandidat yang sama (nama sama dan masih berbagi alamat/ID BLE, tepat satu);
  // baris peer terpasang dikenali dari data-peer.
  function keepFocus(list, rebuild) {
    const a = doc.activeElement;
    const row = a && list.contains(a) ? Array.from(list.children).find((r) => r.contains(a)) : null;
    const ctl = row && (a.getAttribute("data-action") ? ["data-action", a.getAttribute("data-action")]
      : a.getAttribute("data-field") ? ["data-field", a.getAttribute("data-field")] : null);
    rebuild();
    if (!ctl) return;
    const was = new Set((row.getAttribute("data-cand-addrs") ?? "").split(",").filter(Boolean));
    const peer = row.getAttribute("data-peer");
    const hits = Array.from(list.children).filter((r) => (peer ? r.getAttribute("data-peer") === peer
      : r.getAttribute("data-candidate") === row.getAttribute("data-candidate")
        && (r.getAttribute("data-cand-addrs") ?? "").split(",").some((x) => was.has(x))));
    const hit = hits.length === 1 ? hits[0] : null;
    let next = hit?.querySelector(`[${ctl[0]}="${ctl[1]}"]`);
    // Reconnect and Cancel are the same peer's action at different stages.
    if (!next && peer && ["connect", "disconnect"].includes(ctl[1])) {
      next = hit?.querySelector("[data-connection-action]");
    }
    if (next && !next.hasAttribute("disabled")) return next.focus?.();
    const group = list.closest?.("[data-section]");
    (group?.querySelector("h3") ?? group?.querySelector("summary"))?.focus?.();
  }

  function candidateRow(c, withTry) {
    const addresses = sortAddresses(c.addresses);
    const li = h("li", { "data-candidate": c.name, "data-cand-addrs": addresses.join(",") });
    const { select, current: selectedAddress } = addressPicker(c, addresses, {
      "data-field": "candidate-address", "aria-label": `Address for ${c.name}`,
    });
    li.append(h("span", { "data-role": "name" }, c.name));
    // Pemilih alamat sudah menampilkan semua alamat: jangan cetak dua kali.
    li.append(select ?? h("span", { "data-role": "addr" }, ` ${(c.addresses ?? []).join(", ")}`));
    const addrOf = () => candidateAddr(selectedAddress());
    const listed = () => Array.from((withTry ? tsList : lanList).children).includes(li);
    if (c.paired_hint) li.append(h("span", { "data-role": "paired" }, "Already paired"));
    if (withTry) {
      li.append(rowButton("try", "Check connection", () => {
        if (listed()) act(async () => { const a = addrOf(); if (a) await diagnose(a); });
      }));
    }
    li.append(rowButton("pair", c.paired_hint ? "Pair again" : "Connect", () => {
      if (listed() && !pairing.pending()) act(async () => { const a = addrOf(); if (a) await pair(a, c.name); });
    }));
    labelCandidateButtons(li, c.name);
    return li;
  }

  function markConnectionPending(button, request) {
    request.button = button;
    button.setAttribute("aria-disabled", "true");
    button.setAttribute("aria-busy", "true");
  }

  function pairedRow(p, expanded) {
    const li = h("li", { "data-peer": p.id });
    li.append(
      h("span", { "data-role": "name" }, p.name),
      h("span", { "data-role": "peer-status" }, p.connecting ? "Connecting…" : "Disconnected"),
    );
    // Alamat pertama yang bukan BLE; awalan "last:" (alamat ingatan) dibuang.
    const first = (p.addresses ?? []).map((a) => a.replace(/^last:/, "")).find((a) => !a.startsWith("ble://"));
    const addr = parseManual(first, current?.me?.port || DEFAULT_PORT);
    if (addr.ok) li.append(rowButton("try", "Check connection", () => {
      if (root.contains(li)) act(() => diagnose(addr.canonical));
    }));
    const action = p.connecting ? "disconnect" : "connect";
    const reconnect = rowButton(action, p.connecting ? "Cancel connection attempt" : "Reconnect", () => {
      if (!root.contains(li) || connectionRequests.has(p.id)) return;
      const request = { action };
      connectionRequests.set(p.id, request);
      markConnectionPending(reconnect, request);
      act(async () => {
        try {
          await ipc.invoke(`peer_${action}`, { peer: p.id });
        } catch (err) {
          if (connectionRequests.get(p.id) === request) throw err;
        } finally {
          if (connectionRequests.get(p.id) === request) {
            connectionRequests.delete(p.id);
            request.button.removeAttribute("aria-disabled");
            request.button.removeAttribute("aria-busy");
          }
        }
      });
    });
    reconnect.setAttribute("data-connection-action", "");
    const pending = connectionRequests.get(p.id);
    if (pending?.action === action) markConnectionPending(reconnect, pending);
    else connectionRequests.delete(p.id);
    li.append(reconnect);
    labelCandidateButtons(li, p.name);
    if (p.last_error && !p.connecting) {
      const details = h("details");
      if (expanded) details.setAttribute("open", "");
      details.append(h("summary", { "data-field": "last-error" }, "Last connection error"), h("p", {}, p.last_error),
        helpButton(doc, ctx, "offline", p.name));
      li.append(details);
    }
    return li;
  }

  // ---- diagnosis bertahap ----
  function renderDiagnosis(steps) {
    clearTimeout(diagnosis.timer);
    diagnosis.timer = null;
    // Keep the details of older reachability checks, but a positive identity
    // verdict requires an intact, ordered diagnosis from the engine.
    if (!Array.isArray(steps) || !steps.every(s =>
      typeof s?.name === "string" && s.name.trim() &&
      typeof s.status === "string" && Object.hasOwn(STATUS_TEXT, s.status) &&
      ["detail", "code", "message", "advice"].every(k => s[k] == null || typeof s[k] === "string")
    )) steps = [];
    const expected = ["resolve", "tcp", "tls", "trust"];
    const paired = steps.length === expected.length && steps.every((s, i) =>
      s.name === expected[i] && s.status === "ok" && typeof s.detail === "string"
      && Number.isSafeInteger(s.elapsed_ms) && s.elapsed_ms >= 0
      && s.code == null && s.message == null && s.advice == null
    );
    if (!paired && steps.some(s => s.name === "trust" && s.status === "ok")) steps = [];
    const rows = steps.map((s) => {
      const row = h("div", { "data-step": s.name, "data-status": s.status });
      row.append(
        h("span", { "data-role": "label" }, Object.hasOwn(STEP_LABEL, s.name) ? STEP_LABEL[s.name] : s.name),
        h("span", { "data-role": "result" }, ` ${STATUS_TEXT[s.status] ?? s.status}`),
      );
      if (s.status === "failed") {
        if (s.code) row.setAttribute("data-code", s.code);
        // Hasil lama hanya memiliki detail. Tampilkan utuh karena pesan OS dapat memuat beberapa kalimat.
        row.append(h("p", { "data-role": "message" }, s.message ?? s.detail ?? ""));
        if (s.advice) row.append(h("p", { "data-role": "advice" }, s.advice));
      } else if (s.detail && s.status !== "skipped") { // detail langkah dilewati hanya mengulang "Skipped"
        row.append(h("span", { "data-role": "detail" }, ` ${s.detail}`));
      }
      return row;
    });
    const { endpoint } = diagnosis;
    const failed = steps.find((s) => s.status === "failed");
    const tcp = steps.some(s => s.name === "tcp" && s.status === "ok");
    const secure = steps.some(s => s.name === "tls" && s.status === "ok");
    let verdict;
    if (failed?.name === "trust") verdict = `A computer at ${endpoint} responded. Its identity is unconfirmed.`;
    else if (failed && tcp) verdict = `${endpoint} responded, but the secure connection failed.`;
    else if (failed) verdict = `Could not reach ${endpoint}.`;
    else if (paired) {
      verdict = `A paired computer responded at ${endpoint}.`;
    } else if (secure) verdict = `${endpoint} is reachable. The computer’s identity was not checked.`;
    else if (tcp) verdict = `${endpoint} is reachable. The secure connection was not confirmed.`;
    else verdict = `Connection to ${endpoint} was not confirmed. Check the address and try again.`;
    const kids = [h("p", { "data-role": "verdict", "data-state": failed ? "failed" : secure ? "ok" : "unknown" }, verdict)];
    const advice = failed?.advice ?? failed?.message ?? failed?.detail;
    if (advice) kids.push(h("p", { "data-role": "verdict-advice" }, advice));
    const tech = h("details");
    tech.append(h("summary", {}, "Technical details"), ...rows);
    const again = rowButton("recheck", "Check again", () => act(() => diagnose(endpoint, true)));
    const help = secure && !failed ? [] : [helpButton(doc, ctx, "connect", `connecting to ${endpoint}`)];
    diagEl.replaceChildren(...kids, ...(rows.length ? [tech] : []), again, ...help);
    diagEl.hidden = false;
    if (diagnosis.refocus && !root.hidden && (!doc.activeElement || doc.activeElement === doc.body)) again.focus?.();
    diagnosis.refocus = false;
  }

  const checks = resultListener(ipc, ipc.EVENTS.diagnosis, p => {
    if (!alive || diagnosis?.timer == null
        || p?.endpoint !== diagnosis.endpoint || p.request_id !== diagnosis.id) return;
    renderDiagnosis(p.steps);
  });

  // ---- render from state ----
  // The buttons stay mounted and only trade places, so focus can move to
  // whichever one replaces the button that was just used.
  let openTimer = null;
  function countdownText() {
    const { open_until: until, attempts_left: attempts } = current.pairing;
    const seconds = Math.max(0, Math.ceil((until - Date.now()) / 1000));
    const time = `${Math.floor(seconds / 60)}:${String(seconds % 60).padStart(2, "0")} left`;
    return Number.isSafeInteger(attempts) ? `${time} · ${attempts} attempt${attempts === 1 ? "" : "s"} left` : time;
  }
  function renderMe() {
    const s = current;
    const { open, receiving, reviewing, canStop, canRetry, message } = pairingWindow(ctx, s?.pairing);
    retryBtn.hidden = !canRetry;
    const listening = s?.me?.listening !== false;
    const swap = doc.activeElement === (open ? allowBtn : stopBtn);
    const ready = reviewing ? message : open
      ? `Ready. The other computer sees this one as ${s?.me?.name || "an unnamed computer"}.`
      : listening ? pairingRetryHint(s?.pairing) : "";
    if (meOpen.textContent !== ready || meOpen.hidden !== !ready) setText(meOpen, ready);
    setText(meLeft, open && !reviewing ? countdownText() : "");
    me.setAttribute("data-open", String(open && !reviewing));
    meHint.hidden = !!ready || !listening;
    meOff.hidden = settingsBtn.hidden = reviewing || open || listening;
    allowBtn.hidden = reviewing || open;
    stopBtn.hidden = !canStop;
    pairing.syncWindow(receiving);
    if (listening) allowBtn.removeAttribute("disabled");
    else allowBtn.setAttribute("disabled", "");
    if (swap && !reviewing) (open ? stopBtn : allowBtn).focus?.();
    // The window can end without a new snapshot. Count down locally, and
    // change only the time so the buttons keep their focus.
    clearTimeout(openTimer);
    openTimer = null;
    if (open) tickLater();
  }
  function tickLater() {
    const left = current.pairing.open_until - Date.now();
    openTimer = setTimeout(() => {
      if (!alive) return;
      const view = pairingWindow(ctx, current?.pairing);
      if (!view.open) return renderMe();
      if (!view.reviewing) setText(meLeft, countdownText());
      tickLater();
    }, left > 1000 ? 1000 : left + 50);
    openTimer.unref?.();
  }
  // Runs only when someone asks to connect a computer. Going back, reloading
  // or an expired window must never make this computer accept requests again.
  function begin() {
    const view = pairingWindow(ctx, current?.pairing);
    if (!alive || !current?.me || current.me.listening === false || view.open || view.reviewing || pairing.pending()) return;
    act(() => pairing.setWindow(true));
  }

  // Say what a folded route has to offer without opening it.
  function renderNotes() {
    const found = (list, idle) => list ? `${list} found` : idle;
    const count = source => (current?.candidates ?? []).filter(source).length;
    const state = current?.me?.tailscale?.state;
    setText(ts.note, found(count(c => c.source === "tailscale"), { running: "Running", stopped: "Stopped", absent: "Not installed" }[state]));
    setText(ble.note, found(bleReady() ? count(bluetoothCandidate) : 0, bleActive ? "Searching…" : ""));
  }

  function render() {
    const s = current;
    addresses.update(s?.me);
    renderMe();
    renderNotes();
    const code = deviceCode(s, s?.me?.id);
    setText(meId, s?.me?.id);
    const summary = [code && `This computer’s ID · ${code}`, !addresses.root.hidden && "Local addresses"].filter(Boolean).join(" · ");
    if (meSummary.textContent !== summary) meSummary.textContent = summary;
    meDetails.hidden = !summary;
    lanPermission.hidden = (ctx.os ?? localOs()) !== "macos" ||
      !["denied", "not_determined"].includes(s?.os_permissions?.local_network);
    const os = matrixOs(s?.backends, ctx.os);
    firewallHelp.hidden = os !== "windows" || !s?.me?.listening;
    if (!firewallHelp.hidden) {
      const tip = `Check the active network profile in Windows Firewall. On a trusted network, allow Tetituts to receive connections from the other computer on TCP port ${s.me.port || DEFAULT_PORT}. Nearby discovery uses UDP port 5353.`;
      if (tip !== firewallText.textContent) firewallText.textContent = tip;
    }
    // Tanpa OS dikenal, supportFor mencocokkan semua OS; lebih aman anggap belum terverifikasi.
    const labelFor = route => supportNotice(s?.support, os ? supportFor(s?.support, { os, route }) : LABEL_UNVERIFIED);
    ble.s.hidden = !bleEnabled();
    enableBle.hidden = !ble.s.hidden || !s?.backends || !availableBackends(s.support, ctx.os, s.backends).ble;
    renderRadio();
    const label = labelFor("lan");
    const tsLabel = labelFor("tailscale");
    const bleLabel = labelFor("ble");
    const shared = label && tsLabel === label && (ble.s.hidden || bleLabel === label);
    renderSupportLabel(commonSupport, shared ? label : null);
    renderSupportLabel(lan.support, label);
    renderSupportLabel(manual.support, label);
    renderSupportLabel(ts.support, tsLabel);
    renderSupportLabel(ble.support, bleLabel);
    if (shared) for (const part of [lan, manual, ts, ble]) part.support.hidden = true;

    const cands = s?.candidates ?? [];
    const lanCandidates = cands.filter((c) => c.source === "lan");
    const nextLanSig = JSON.stringify(lanCandidates);
    if (nextLanSig !== lanSig) {
      lanSig = nextLanSig;
      lanPages.update(lanCandidates);
      if (discovery.error && lanCandidates.length) reportLanError("");
    }
    const interrupted = !!s?.discovery?.lan_interrupted;
    if (interrupted !== lanInterrupted) {
      lanInterrupted = interrupted;
      reportLanError(interrupted
        ? "Local network discovery stopped. Try again or enter the other computer’s address." : "");
    }
    showLanEmpty(s && lanCandidates.length === 0 && lanError.hidden);
    const offline = (s?.peers ?? []).filter((p) => !p.online && !p.pending_pair).map((p) => ({ ...p, name: deviceLabel(s, p.id) }));
    const nextPairedSig = JSON.stringify(offline.map((p) => [p.id, p.name, !!p.connecting, p.last_error ?? "", p.addresses ?? [], s?.me?.port ?? 0]));
    if (nextPairedSig !== pairedSig) {
      pairedSig = nextPairedSig;
      // Move focus while the old controls are still attached and visible.
      if (!offline.length && paired.contains(doc.activeElement)) lan.s.querySelector("[tabindex]")?.focus?.();
      const expanded = new Set(Array.from(pairedList.children)
        .filter(row => row.querySelector("details")?.hasAttribute("open"))
        .map(row => row.getAttribute("data-peer")));
      const present = new Set(offline.map(p => p.id));
      for (const peer of connectionRequests.keys()) if (!present.has(peer)) connectionRequests.delete(peer);
      keepFocus(pairedList, () => pairedList.replaceChildren(...offline.map(p => pairedRow(p, expanded.has(p.id)))));
    }
    paired.hidden = offline.length === 0;
    const tsCandidates = cands.filter((c) => c.source === "tailscale");
    const nextTsSig = JSON.stringify(tsCandidates);
    if (nextTsSig !== tsSig) {
      tsSig = nextTsSig;
      tsPages.update(tsCandidates);
    }
    const bleCandidates = bleReady() ? cands.filter(bluetoothCandidate) : [];
    const nextBleSig = JSON.stringify(bleCandidates);
    if (nextBleSig !== bleSig) {
      bleSig = nextBleSig;
      blePages.update(bleCandidates);
    }
    syncVisibility();

    hostHint.textContent = `Find it under Local addresses on the other computer. Port ${s?.me?.port || DEFAULT_PORT} is used unless you add :port.`;

    renderTailscaleCheck();
    const t = s?.me?.tailscale;
    const st = t?.state ?? "unknown";
    tsExplain.hidden = st !== "running";
    const detail = typeof t?.detail === "string" ? t.detail.trim() : "";
    // The stopped state covers sign-in, pending approval and startup too.
    const reason = st === "stopped" && detail;
    tsStatus.textContent = reason || (TS_TEXT[st] ?? TS_TEXT.unknown);
    tsStatus.setAttribute("data-state", st);
    setText(tsDetail, reason ? "" : detail);
    tsDetails.hidden = tsDetail.hidden;
    setText(tsAdvice, st === "absent" ? TS_ABSENT_ADVICE : "");
    const addrs = t?.addresses ?? [];
    const ips = addrs.filter(isIpLiteral);
    const names = addrs.filter((a) => !isIpLiteral(a));
    setText(tsIps, ips.length ? `This computer’s Tailscale IP addresses: ${ips.join(", ")}` : "");
    setText(tsName, names.length ? `MagicDNS names: ${names.join(", ")}` : "");
  }

  // The shell hides this panel with the `hidden` attribute on its root.
  let stopWatch;
  if (typeof globalThis.MutationObserver === "function") {
    const mo = new globalThis.MutationObserver(syncVisibility);
    mo.observe(root, { attributes: true, attributeFilter: ["hidden"] });
    stopWatch = () => mo.disconnect();
  } else {
    // Without MutationObserver (the fake DOM), wrap both methods on the root.
    for (const m of ["setAttribute", "removeAttribute"]) {
      const orig = root[m];
      root[m] = function (...a) { const r = orig.apply(this, a); syncVisibility(); return r; };
    }
    stopWatch = () => { delete root.setAttribute; delete root.removeAttribute; };
  }

  current = ctx.state?.get?.() ?? null;
  render();
  startLan();

  return {
    begin,
    showBluetooth() {
      ble.box.setAttribute("open", "");
      return !ble.s.hidden ? bleScan : !enableBle.hidden ? enableBle : null;
    },
    showManual() {
      showManual();
      return hostInput;
    },
    update(state) {
      if (!alive) return;
      if (current?.me?.port !== state?.me?.port && hostInput.value) addressChanged();
      current = state;
      render();
    },
    unmount() {
      if (!alive) return;
      const wasLan = lanOn;
      alive = false;
      connectionRequests.clear();
      incomingRetry.reset();
      stopBle();
      delete discovery.retry;
      stopWatch();
      checks.stop();
      clearDiagnosis();
      pairing.stop();
      clearTimeout(openTimer);
      clearTimeout(tsRequest?.timer);
      clear();
      if (wasLan) ipc.invoke("lan_browse", { on: false }).catch(() => {});
      root.replaceChildren();
    },
  };
}

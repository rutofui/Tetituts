import { liveStatus } from "../../lib/dom.js";
import { EVENTS, waitForRead } from "../../lib/ipc.js";

const AUTO_UPDATE_KEY = "tetituts.autoUpdate";
const errText = (e) => e?.message ?? String(e);

// Owns the version check, the download progress and the installation. The panel
// supplies `editBlock` for unfinished edits, `relaunching` for its own restart and
// `lockForRestart`, which freezes the form and returns a function to release it.
export function createAppUpdates(section, ctx, {
  el, subscriptions, os, alive, panelHidden, relaunching, editBlock, lockForRestart,
}) {
  const { on } = subscriptions;
  const storage = () => section.ownerDocument.defaultView.localStorage;

  section.setAttribute("data-app-updates", "");
  section.setAttribute("tabindex", "-1");
  section.hidden = true;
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
  section.append(appVersion, autoUpdateRow, updateButton, updateStatus, updateProgress);

  let availableVersion = null, downloadPage = null;
  let loadingInfo = false, retryInfo = false;
  let checkingOrInstalling = false;
  let installing = false;
  let updateNotice = 0;
  let waitingForEdits = false;

  function setBusy(busy) {
    for (const attribute of ["aria-disabled", "aria-busy"]) {
      if (busy) updateButton.setAttribute(attribute, "true");
      else updateButton.removeAttribute(attribute);
    }
  }
  const versionReady = () => `Version ${availableVersion} is available. Tetituts will restart after installation.`;
  function showEditBlock() {
    const blocked = editBlock();
    waitingForEdits = blocked !== null;
    const text = blocked ?? versionReady();
    if (updateStatus.textContent !== text) updateStatus.textContent = text;
  }
  const announceUpdate = (message) => {
    if (panelHidden()) {
      updateNotice = ctx.notify?.(message, {
        panel: "settings", label: "View update", update: true, ifIdle: true,
      });
    }
  };

  const stopProgress = ctx.ipc.listen?.(EVENTS.app_update_progress, (event) => {
    if (!alive() || !installing) return;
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

  async function openDownloads() {
    checkingOrInstalling = true;
    setBusy(true);
    updateStatus.textContent = "Opening GitHub Releases…";
    try {
      // The native command owns the address and accepts no URL from the page.
      await ctx.ipc.invoke("app_open_downloads");
      if (alive()) updateStatus.textContent = "Check your browser for the Tetituts release page.";
    } catch {
      if (alive()) updateStatus.textContent = `Could not open your browser. Go to ${downloadPage}`;
    } finally {
      checkingOrInstalling = false;
      setBusy(false);
    }
  }

  async function run(onLaunch = false) {
    if (checkingOrInstalling || loadingInfo || (relaunching() && !onLaunch)) return;
    if (retryInfo) return loadInfo(false);
    if (updateButton.hidden) return;
    if (downloadPage) return onLaunch ? undefined : openDownloads();
    checkingOrInstalling = true;
    let restarting = false;
    let unlock;
    setBusy(true);
    try {
      if (!availableVersion) {
        updateStatus.textContent = "Checking for updates…";
        // Only read-only operations can be retried after a timeout. An
        // installer may still be running even if its reply is delayed.
        availableVersion = await waitForRead(ctx.ipc.invoke("app_update_check"), 25000);
        if (!alive()) return;
        updateStatus.textContent = availableVersion ? versionReady() : "Tetituts is up to date.";
        ctx.update_available?.(availableVersion);
        if (!availableVersion || !onLaunch || relaunching() || os === "macos" || !autoUpdate.checked || ctx.idleOnLaunch?.() === false) {
          if (availableVersion && onLaunch) announceUpdate(`Tetituts ${availableVersion} is available.`);
          return;
        }
      }
      if (editBlock() !== null) {
        showEditBlock();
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
      if (!alive()) return;
      ctx.update_available?.(null);
      updateStatus.textContent = "Restarting Tetituts…";
    } catch (e) {
      if (!alive()) return;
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
        setBusy(false);
      }
    }
  }

  async function loadInfo(onLaunch) {
    if (!alive() || loadingInfo) return;
    loadingInfo = true;
    setBusy(true);
    updateStatus.textContent = "Loading update information…";
    try {
      const info = await waitForRead(ctx.ipc.invoke("app_update_info"));
      if (!alive()) return;
      if (!info?.version) throw new Error("No app version available.");
      if (info.profile) autoUpdateKey = AUTO_UPDATE_KEY + "." + info.profile;
      section.hidden = false;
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
      if (!alive()) return;
      if (os !== "macos") {
        try {
          autoUpdate.checked = storage().getItem(autoUpdateKey) === "true";
          autoUpdate.removeAttribute("disabled");
        } catch {
          autoUpdate.checked = false;
          autoUpdateRow.hidden = true;
        }
      }
      retryInfo = false;
    } catch {
      if (!alive()) return;
      section.hidden = false;
      autoUpdateRow.hidden = true;
      updateButton.hidden = false;
      retryInfo = true;
      updateButton.textContent = "Retry update check";
      updateStatus.textContent = "Could not load update information. Try again when Tetituts is ready.";
      return;
    } finally {
      loadingInfo = false;
      setBusy(false);
    }
    void run(onLaunch);
  }

  on(updateButton, "click", () => { void run(); });
  on(autoUpdate, "change", () => {
    try {
      storage().setItem(autoUpdateKey, String(autoUpdate.checked));
    } catch {
      autoUpdate.checked = !autoUpdate.checked;
      ctx.notify("Could not save the automatic update setting.");
    }
  });

  return {
    installing: () => installing,
    /** Check for updates once the panel is ready. */
    start() { void loadInfo(true); },
    /** Keep the explanation current while unfinished edits hold back an installation. */
    section,
    editsChanged() { if (waitingForEdits) showEditBlock(); },
    setDisabled(disabled) { updateButton.disabled = disabled; },
  };
}

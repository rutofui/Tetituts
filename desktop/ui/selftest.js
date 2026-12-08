// `--self-test ui`: halaman ini hanya dimuat biner dev-hooks. Backend SELALU palsu (fixture dari
// dev_fixtures): tidak ada engine, jaringan, capture, atau keyring nyata. Hasil dikirim ke Rust lewat
// selftest_ui_report (K-LAPORAN: {version:1, mode:"ui", actions:[{name,status,detail}]}).
import * as ipc from "./lib/ipc.js";
import * as fixtures from "./lib/fixtures.js";
import * as stateMod from "./lib/state.js";
import { localOs } from "./lib/support.js";

const EVENT_MAP = [
  ["event_state", "state"],
  ["event_pairing_result", "pairing"],
  ["event_layout_preview", "layout_preview"],
  ["event_transfer", "transfer"],
  ["event_diagnosis", "diagnosis"],
  ["event_notice", "notice"],
];
const tick = () => new Promise((r) => setTimeout(r, 0));

/** Pasang penangkap galat konsol; mengembalikan { errors, stop }. */
export function captureErrors(win = globalThis) {
  const errors = [];
  const orig = win.console?.error;
  const text = (a) => a.map((x) => (x instanceof Error ? x.stack || x.message : typeof x === "string" ? x : safeJson(x))).join(" ");
  if (win.console) win.console.error = (...a) => { errors.push(`console.error: ${text(a)}`); orig?.apply(win.console, a); };
  const onError = (e) => errors.push(`onerror: ${e?.message ?? e}`);
  const onRej = (e) => errors.push(`unhandledrejection: ${text([e?.reason])}`);
  win.addEventListener?.("error", onError);
  win.addEventListener?.("unhandledrejection", onRej);
  return {
    errors,
    stop() {
      if (win.console && orig) win.console.error = orig;
      win.removeEventListener?.("error", onError);
      win.removeEventListener?.("unhandledrejection", onRej);
    },
  };
}
function safeJson(x) { try { return JSON.stringify(x); } catch { return String(x); } }

/**
 * Jalankan seluruh aksi. env: { doc, app (modul app.js), errors (array hidup), isFocused(el) }.
 * `ipc` palsu sudah dipasang oleh pemanggil kecuali `raw` tidak diberikan (diambil dari dev_fixtures).
 */
export async function runUiSelfTest(env) {
  const { doc, app, errors } = env;
  const isFocused = env.isFocused ?? ((el) => doc.activeElement === el);
  const actions = [];
  const add = (name, ok, detail = "") => actions.push({ name, status: ok ? "pass" : "fail", detail: String(detail) });
  const step = async (name, fn) => {
    const before = errors.length;
    try {
      const r = await fn();
      const fresh = errors.slice(before);
      if (fresh.length) add(name, false, `Console error: ${fresh[0]}`);
      else add(name, r?.ok !== false, r?.detail ?? "");
    } catch (e) {
      add(name, false, e?.stack || e?.message || e);
    }
  };

  let raw;
  await step("fixtures", async () => {
    raw = await ipc.invoke("dev_fixtures"); // sebelum useFake: satu-satunya panggilan nyata
    const ok = !!raw?.state && Object.keys(raw?.events ?? {}).length > 0;
    if (ok) ipc.useFake(fixtures.toFake(raw));
    return { ok, detail: ok ? `${Object.keys(raw.events).length} eventss` : "dev_fixtures is incomplete" };
  });
  if (!raw?.state) return actions;

  let shell;
  await step("shell-start", async () => {
    shell = await app.start(doc);
    return { ok: !!shell };
  });
  if (!shell) return actions;

  const names = app.PANELS;
  for (const name of names) {
    await step(`mount:${name}`, async () => {
      const ok = !!shell.mounted[name];
      return { ok, detail: ok ? "" : "panel did not mount" };
    });
  }
  await step("state-snapshot", async () => {
    const ok = JSON.stringify(stateMod.get()) === JSON.stringify(raw.state);
    return { ok, detail: ok ? "" : "shell state differs from the app_state fixture" };
  });
  for (const name of names) {
    await step(`nav:${name}`, async () => {
      doc.querySelector(`[data-nav="${name}"]`).click();
      await tick();
      const shown = [...doc.querySelectorAll("[data-panel]")].filter((s) => !s.hasAttribute("hidden")).map((s) => s.getAttribute("data-panel"));
      return { ok: shown.length === 1 && shown[0] === name, detail: `visible: ${shown.join(",")}` };
    });
  }
  // WebKit receives Tauri's zoom shortcuts as DOM events. WebView2 handles them in the OS.
  const win = doc.defaultView;
  const os = localOs(win?.navigator);
  if (win && (os === "macos" || os === "linux")) {
    await step("webkit-zoom-shortcuts", async () => {
      const button = doc.querySelector('[data-nav="settings"]');
      button.focus();
      const initial = win.innerWidth;
      async function zoom(key, expectedScale) {
        button.dispatchEvent(new win.KeyboardEvent("keydown", {
          key, bubbles: true, metaKey: os === "macos", ctrlKey: os === "linux",
        }));
        const expectedWidth = initial / expectedScale;
        const end = Date.now() + 2000;
        while (Math.abs(win.innerWidth - expectedWidth) > 2) {
          if (Date.now() >= end) throw new Error(`Zoom ${key} expected width ${expectedWidth}, got ${win.innerWidth}.`);
          await new Promise((resolve) => setTimeout(resolve, 16));
        }
      }
      for (const [key, scale] of [["=", 1.2], ["+", 1.4], ["+", 1.6], ["+", 1.8], ["+", 2], ["-", 1.8], ["0", 1]]) {
        await zoom(key, scale);
      }
      return { ok: isFocused(button), detail: `200% and reset verified at initial width ${initial}px` };
    });
  }
  for (const [file, channel] of EVENT_MAP) {
    if (!raw.events[file]) { actions.push({ name: `event:${file}`, status: "skip", detail: "missing from fixture" }); continue; }
    await step(`event:${file}`, async () => {
      ipc.emit(ipc.EVENTS[channel], structuredClone(raw.events[file]));
      await tick();
    });
  }
  // pairing_prompt dari tab Sambung membuka Perangkat dan memfokuskan dialog.
  await step("pairing-prompt-from-connect", async () => {
    if (!raw.events.event_pairing_prompt) return { ok: false, detail: "event_pairing_prompt fixture is missing" };
    doc.querySelector('[data-nav="connect"]').click();
    ipc.emit(ipc.EVENTS.pairing, structuredClone(raw.events.event_pairing_prompt));
    await tick();
    const devices = doc.querySelector('[data-panel="devices"]');
    const dlg = devices.querySelector('[role="dialog"]');
    if (devices.hasAttribute("hidden")) return { ok: false, detail: "Devices panel is hidden" };
    if (!dlg) return { ok: false, detail: "dialog did not render" };
    return { ok: !!isFocused(dlg), detail: isFocused(dlg) ? "dialog has focus" : "dialog lacks focus" };
  });
  await step("unmount", async () => { shell.stop(); });
  add("console-errors", errors.length === 0, errors.length ? errors.slice(0, 5).join(" | ") : "no console errors");
  return actions;
}

/** Laporan K-LAPORAN dari hasil aksi (console_errors: bidang tambahan, diabaikan pembaca lain). */
export function buildReport(actions, errors = []) {
  return { version: 1, mode: "ui", actions, console_errors: errors.slice(0, 50) };
}

function buildShell(doc, app) {
  const labels = { devices: "Devices", onboarding: "System permissions", layout: "Layout", transfer: "Files", broadcast: "Broadcast", connect: "Connections", settings: "Settings" };
  const nav = doc.createElement("nav");
  nav.className = "shell-nav";
  const main = doc.createElement("main");
  main.className = "shell-main";
  for (const p of app.PANELS) {
    const b = doc.createElement("button");
    b.setAttribute("type", "button");
    b.setAttribute("data-nav", p);
    b.textContent = labels[p] ?? p;
    nav.append(b);
    const s = doc.createElement("section");
    s.setAttribute("data-panel", p);
    s.setAttribute("aria-label", labels[p] ?? p);
    main.append(s);
  }
  const notice = doc.createElement("div");
  notice.className = "shell-notice";
  notice.setAttribute("data-notice", "");
  doc.body.append(nav, main, notice);
}

async function main() {
  const cap = captureErrors(globalThis);
  let actions;
  try {
    const app = await import("./app.js"); // belum ada [data-panel]: tidak memulai sendiri
    buildShell(document, app);
    actions = await runUiSelfTest({ doc: document, app, errors: cap.errors });
  } catch (e) {
    actions = [{ name: "selftest", status: "fail", detail: String(e?.stack || e) }];
  }
  cap.stop();
  const report = buildReport(actions, cap.errors);
  ipc.useReal();
  try {
    await ipc.invoke("selftest_ui_report", { report });
  } catch (e) {
    console.error(`selftest_ui_report failed: ${e?.message ?? e}`); // eslint-disable-line no-console
  }
}

if (globalThis.document?.body?.hasAttribute?.("data-selftest")) main();

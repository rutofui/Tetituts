// `--self-test ui` (K-9): halaman ini hanya dimuat biner dev-hooks. Backend SELALU palsu (fixture dari
// dev_fixtures): tidak ada engine, jaringan, capture, atau keyring nyata. Hasil dikirim ke Rust lewat
// selftest_ui_report (K-LAPORAN: {version:1, mode:"ui", actions:[{name,status,detail}]}).
import * as ipc from "./lib/ipc.js";
import * as fixtures from "./lib/fixtures.js";
import * as stateMod from "./lib/state.js";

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
      if (fresh.length) add(name, false, `galat konsol: ${fresh[0]}`);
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
    return { ok, detail: ok ? `${Object.keys(raw.events).length} event` : "dev_fixtures tidak lengkap" };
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
      return { ok, detail: ok ? "" : "panel tidak terpasang" };
    });
  }
  await step("state-snapshot", async () => {
    const ok = JSON.stringify(stateMod.get()) === JSON.stringify(raw.state);
    return { ok, detail: ok ? "" : "state cangkang berbeda dari fixture app_state" };
  });
  for (const name of names) {
    await step(`nav:${name}`, async () => {
      doc.querySelector(`[data-nav="${name}"]`).click();
      await tick();
      const shown = [...doc.querySelectorAll("[data-panel]")].filter((s) => !s.hasAttribute("hidden")).map((s) => s.getAttribute("data-panel"));
      return { ok: shown.length === 1 && shown[0] === name, detail: `terlihat: ${shown.join(",")}` };
    });
  }
  for (const [file, channel] of EVENT_MAP) {
    if (!raw.events[file]) { actions.push({ name: `event:${file}`, status: "skip", detail: "tidak ada di fixture" }); continue; }
    await step(`event:${file}`, async () => {
      ipc.emit(ipc.EVENTS[channel], structuredClone(raw.events[file]));
      await tick();
    });
  }
  // K-15/L-03: pairing_prompt dari tab Sambung membuka Perangkat dan memfokuskan dialog.
  await step("pairing-prompt-from-connect", async () => {
    if (!raw.events.event_pairing_prompt) return { ok: false, detail: "fixture event_pairing_prompt hilang" };
    doc.querySelector('[data-nav="connect"]').click();
    ipc.emit(ipc.EVENTS.pairing, structuredClone(raw.events.event_pairing_prompt));
    await tick();
    const devices = doc.querySelector('[data-panel="devices"]');
    const dlg = devices.querySelector('[role="dialog"]');
    if (devices.hasAttribute("hidden")) return { ok: false, detail: "section Perangkat tidak terlihat" };
    if (!dlg) return { ok: false, detail: "dialog tidak dirender" };
    return { ok: !!isFocused(dlg), detail: isFocused(dlg) ? "dialog berfokus" : "dialog tidak berfokus" };
  });
  await step("unmount", async () => { shell.stop(); });
  add("console-errors", errors.length === 0, errors.length ? errors.slice(0, 5).join(" | ") : "tidak ada galat konsol");
  return actions;
}

/** Laporan K-LAPORAN dari hasil aksi (console_errors: bidang tambahan, diabaikan pembaca lain). */
export function buildReport(actions, errors = []) {
  return { version: 1, mode: "ui", actions, console_errors: errors.slice(0, 50) };
}

function buildShell(doc, app) {
  const labels = { devices: "Perangkat", onboarding: "Izin sistem", layout: "Tata letak", transfer: "Berkas", broadcast: "Siaran", connect: "Koneksi", settings: "Pengaturan" };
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
    console.error(`selftest_ui_report gagal: ${e?.message ?? e}`); // eslint-disable-line no-console
  }
}

if (globalThis.document?.body?.hasAttribute?.("data-selftest")) main();

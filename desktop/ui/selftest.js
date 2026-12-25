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
  // Speech controls need the visible action in the name, including during an async request.
  const checkActionName = button => {
    const visible = button?.textContent.trim();
    if (!visible || !button.getAttribute("aria-label")?.startsWith(visible)) {
      throw new Error(`Button name does not start with its label: ${visible}`);
    }
  };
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
      // WebKitGTK stack traces can omit the exception message entirely.
      const detail = e?.stack || e?.message || e;
      add(name, false, e?.message && !String(detail).includes(e.message) ? `${e.message}\n${detail}` : detail);
    }
  };

  // The native theme decides `prefers-color-scheme`, so only a real WebView can
  // show that the setting works. Checked on Windows until the others are tried.
  if (env.theme) await step("theme", async () => {
    const dark = globalThis.matchMedia("(prefers-color-scheme: dark)");
    const before = dark.matches, seen = [];
    for (const theme of ["dark", "light", "dark", "system"]) {
      await env.theme(theme);
      const want = theme === "system" ? before : theme === "dark";
      for (let i = 0; i < 40 && dark.matches !== want; i++) await new Promise(r => setTimeout(r, 25));
      if (dark.matches !== want) throw new Error(`The page did not follow the ${theme} theme.`);
      seen.push(`${theme} ${globalThis.getComputedStyle(doc.body).backgroundColor}`);
    }
    if (seen[0].slice(5) === seen[1].slice(6)) throw new Error("The colors did not change.");
    return { detail: seen.join(", ") };
  });

  let raw, pendingConfirmation;
  let pairingAttempt = 700;
  await step("fixtures", async () => {
    raw = await ipc.invoke("dev_fixtures"); // sebelum useFake: satu-satunya panggilan nyata
    const ok = !!raw?.state && Object.keys(raw?.events ?? {}).length > 0;
    if (ok) {
      const fake = fixtures.toFake(raw);
      fake.handlers.pair_with = () => ({ attempt: ++pairingAttempt });
      fake.handlers.diagnose = () => undefined;
      fake.handlers.pairing_confirm = () => pendingConfirmation;
      fake.handlers.transfer_resolve = () => undefined;
      fake.handlers.transfer_reveal = () => undefined;
      ipc.useFake(fake);
    }
    return { ok, detail: ok ? `${Object.keys(raw.events).length} events` : "dev_fixtures is incomplete" };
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
      const menu = { devices: "home", layout: "home", onboarding: "settings", connect: "home" }[name] ?? name;
      doc.querySelector(`[data-nav="${menu}"]`).click();
      if (name !== menu) {
        const view = doc.querySelector(`[data-view="${name}"]`);
        if (view.hidden) throw new Error(`Hidden view: ${name}`);
        view.click();
      }
      await tick();
      const shown = [...doc.querySelectorAll("[data-panel]")].filter((s) => !s.hasAttribute("hidden")).map((s) => s.getAttribute("data-panel"));
      return { ok: shown.length === 1 && shown[0] === name, detail: `visible: ${shown.join(",")}` };
    });
  }
  // WebKit receives Tauri's zoom shortcuts as DOM events. WebView2 handles them in the OS.
  const win = doc.defaultView;
  const os = localOs(win?.navigator);
  async function zoom(key, expectedScale, initial) {
    win.dispatchEvent(new win.KeyboardEvent("keydown", {
      key, bubbles: true, metaKey: os === "macos", ctrlKey: os === "linux",
    }));
    const expectedWidth = initial / expectedScale;
    const end = Date.now() + 2000;
    while (Math.abs(win.innerWidth - expectedWidth) > 2) {
      if (Date.now() >= end) throw new Error(`Zoom ${key} expected width ${expectedWidth}, got ${win.innerWidth}.`);
      await new Promise((resolve) => setTimeout(resolve, 16));
    }
  }
  const webkit = win && (os === "macos" || os === "linux");
  if (webkit) {
    await step("webkit-zoom-shortcuts", async () => {
      const button = doc.querySelector('[data-nav="settings"]');
      button.focus();
      const initial = win.innerWidth;
      for (const [key, scale] of [["=", 1.2], ["+", 1.4], ["+", 1.6], ["+", 1.8], ["+", 2], ["-", 1.8], ["0", 1]]) {
        await zoom(key, scale, initial);
        if (scale !== 2) continue;
        const picker = doc.querySelector("[data-panel-picker]");
        const main = doc.querySelector("main");
        // A tiling compositor can give the window an entire wide display.
        // At 200% the navigation may still be the full set of buttons.
        const compact = win.matchMedia("(max-width: 460px), (max-width: 780px) and (max-height: 460px)").matches;
        if (Boolean(picker?.getClientRects().length) !== compact || main.clientHeight < win.innerHeight * .35) {
          throw new Error(`At 200% main height is ${main.clientHeight} of ${win.innerHeight}, expected compact navigation: ${compact}, picker width ${picker?.clientWidth}`);
        }
        if (compact) picker.focus();
        for (const panel of Object.keys(app.MENUS)) {
          const nav = doc.querySelector(`[data-nav="${panel}"]`);
          if (compact) {
            picker.value = panel;
            picker.dispatchEvent(new win.Event("change", { bubbles: true }));
          } else {
            if (!nav.getClientRects().length) throw new Error(`At 200% the ${panel} button is hidden`);
            nav.click();
          }
          await tick();
          if ((compact && !isFocused(picker)) || nav.getAttribute("aria-current") !== "page" ||
              doc.querySelector(`[data-panel="${panel}"]`).hidden) {
            throw new Error(`At 200% navigation lost focus or failed to open ${panel}`);
          }
        }
        const pending = doc.querySelector(compact ? "[data-pending-files]" : '[data-nav="transfer"][data-pending]');
        if (!pending?.getClientRects().length) throw new Error("Missing pending transfer indicator");
        if (compact) checkActionName(pending);
        pending.click();
        await tick();
        // The badge focuses the row so a held Enter cannot accept a file.
        // The next keyboard action must be reachable and fully visible.
        const row = doc.activeElement;
        if (!row.matches("[data-transfer][data-awaiting]")) {
          throw new Error("The pending transfer badge did not focus the offer for review");
        }
        const decision = row.querySelector("button:not([disabled]),input:not([disabled])");
        if (!decision) throw new Error("The pending transfer has no available decision");
        decision.focus();
        await tick();
        const checkFocus = () => {
          const target = doc.activeElement;
          const r = target.getBoundingClientRect(), m = main.getBoundingClientRect();
          if (!target.matches("button,input") || !target.closest("[data-awaiting]") ||
              r.top < m.top - 1 || r.bottom > m.bottom + 1 || r.left < m.left - 1 || r.right > m.right + 1)
            throw new Error(`Pending transfer focus ${target.tagName} ${target.dataset.fk || ""} outside main. Target ${JSON.stringify(r)}, main ${JSON.stringify(m)}`);
        };
        checkFocus();
        shell.show("settings");
        const incoming = { ...raw.state.transfers[0], direction: "receive", state: { type: "offered" }, answer_in_ms: 45000 };
        ipc.emit(ipc.EVENTS.state, { ...raw.state, transfers: [incoming] });
        await tick();
        doc.querySelector('[data-action="notice-open"]').click();
        await tick();
        checkFocus();
        if (doc.activeElement.dataset.fk !== `t:${incoming.offer}|accept`) throw new Error("View transfer opened the wrong offer");
        ipc.emit(ipc.EVENTS.state, structuredClone(raw.state));
        shell.show("settings");
      }
      button.focus();
      return { ok: isFocused(button), detail: `All panels at 200%, pending file focus and reset verified at initial width ${initial}px` };
    });
  }
  // Synthetic Wry events, real WebView geometry and focus. Only test paths
  // reach the fake IPC layer and no system drag is started by this check.
  if (win && doc.elementFromPoint) {
    await step("file-drop-review", async () => {
      const s = structuredClone(raw.state);
      const peer = s.peers[0];
      s.settings.experimental.drag_native = true;
      s.backends = { session: os === "linux" ? "x11" : os, ble: false, wayland: false };
      const calls = () => ipc.calls().filter(c => c.cmd === "files_send" || c.cmd === "transfer_drag").length;
      const before = calls();
      const review = doc.querySelector("[data-send-review]");
      const cancel = review.querySelector('[data-fk="send|clear"]');
      const initial = win.innerWidth;
      const cases = [["home", 1], ["transfer", 1]];
      if (webkit) cases.push(["home", 1.2], ["transfer", 1.2]);
      try {
        ipc.emit(ipc.EVENTS.state, s);
        for (const [panel, factor] of cases) {
          if (factor > 1 && panel === "home") await zoom("=", factor, initial);
          shell.show(panel);
          await tick();
          const target = doc.querySelector(`[data-panel="${panel}"] ${panel === "home" ? "button" : "div"}[data-file-recipient="${peer.id}"]`);
          target.scrollIntoView({ block: "center", behavior: "instant" });
          await tick();
          const box = target.getBoundingClientRect();
          const scale = os === "windows" ? win.devicePixelRatio : factor;
          const position = { x: (box.left + box.width / 2) * scale, y: (box.top + box.height / 2) * scale };
          const payload = { paths: ["/tmp/Résumé #1.txt"], position };
          ipc.emit("tauri://drag-enter", payload);
          ipc.emit(ipc.EVENTS.drag_window, { width: initial });
          ipc.emit("tauri://drag-over", { position });
          if (!target.hasAttribute("data-file-hover")) {
            const hit = doc.elementFromPoint(box.left + box.width / 2, box.top + box.height / 2);
            const widths = { outer: win.outerWidth, inner: win.innerWidth, visual: win.visualViewport?.width, height: win.innerHeight };
            throw new Error(`Drop missed ${panel} recipient at ${factor}x. Target ${JSON.stringify(box)}, window ${JSON.stringify(widths)}, found ${hit?.outerHTML.slice(0, 160)}`);
          }
          ipc.emit("tauri://drag-drop", payload);
          await tick();
          if (review.hidden || !review.textContent.includes(peer.name) || !review.textContent.includes("Résumé #1.txt")
              || doc.querySelector('[data-panel="transfer"]').hidden || target.hasAttribute("data-file-hover")) {
            throw new Error(`Incorrect review after drop on ${panel}`);
          }
          cancel.click();
          if (!review.hidden || calls() !== before) throw new Error("File review must be cancellable before sending");
        }
      } finally {
        ipc.emit("tauri://drag-leave", {});
        if (!review.hidden) cancel.click();
        ipc.emit(ipc.EVENTS.state, structuredClone(raw.state));
        if (webkit) await zoom("0", 1, initial);
      }
    });
  }
  if (win && doc.elementFromPoint) {
    const input = (node, value) => {
      node.focus();
      node.value = value;
      node.dispatchEvent(new win.Event("input", { bubbles: true }));
    };
    const restore = () => ipc.emit(ipc.EVENTS.state, structuredClone(raw.state));
    await step("lan-search-and-paging", async () => {
      const s = structuredClone(raw.state);
      s.candidates = Array.from({ length: 31 }, (_, i) => ({
        source: "lan", name: `Studio ${i + 1}`, paired_hint: false,
        addresses: [`192.0.2.${i + 1}:24832`, `studio-${i + 1}.local`],
      }));
      const lan = doc.querySelector('[data-panel="connect"]');
      const list = lan.querySelector('[data-role="lan-list"]');
      const query = lan.querySelector('[data-action="search-lan"]');
      try {
        ipc.emit(ipc.EVENTS.state, s);
        shell.show("connect");
        await tick();
        if (list.children.length !== 10) throw new Error("Local device list was not paginated");
        const first = list.firstElementChild.getAttribute("data-candidate");
        lan.querySelector('[data-action="next-lan"]').click();
        if (first === list.firstElementChild.getAttribute("data-candidate")) throw new Error("Page did not advance");
        input(query, "STUDIO-31.LOCAL");
        if (!isFocused(query) || list.children.length !== 1 ||
            list.firstElementChild.getAttribute("data-candidate") !== "Studio 31") {
          throw new Error("Search by a secondary address did not preserve focus and isolate one match");
        }
      } finally {
        input(query, "");
        restore();
      }
    });
    await step("layout-keyboard-history", async () => {
      shell.show("layout");
      await tick();
      const layout = doc.querySelector('[data-panel="layout"]');
      const button = name => layout.querySelector(`[data-action="${name}"]`);
      const ready = name => button(name).getAttribute("aria-disabled") === "false";
      const applies = () => ipc.calls().filter(call => call.cmd === "layout_apply").length;
      const before = applies();
      try {
        const card = layout.querySelector(".layout-card");
        card.focus();
        const press = (key, options) => doc.activeElement.dispatchEvent(
          new win.KeyboardEvent("keydown", { bubbles: true, cancelable: true, key, ...options }));
        press("ArrowUp");
        if (!ready("undo")) throw new Error("Keyboard movement created no history");
        const modifier = os === "macos" ? {metaKey: true} : {ctrlKey: true};
        press("z", modifier);
        if (ready("undo") || !ready("redo")) throw new Error("Undo did not return to the saved position");
        press("z", { ...modifier, shiftKey: true });
        if (!ready("undo") || ready("redo")) throw new Error("Redo did not restore the draft");
      } finally {
        button("cancel").click();
      }
      if (ready("undo") || ready("redo") || applies() !== before) throw new Error("Cancel did not discard local history");
    });
    await step("file-selection-review", async () => {
      const s = structuredClone(raw.state);
      s.settings.experimental.drag_native = true;
      s.backends = { session: os === "linux" ? "x11" : os, ble: false, wayland: false };
      const peer = s.peers[0];
      peer.session = "100";
      const review = doc.querySelector("[data-send-review]");
      const pick = name => review.querySelector(`[data-fk="send|${name}"]`);
      const calls = () => ipc.calls().filter(c => c.cmd === "files_send").length;
      const before = calls();
      try {
        ipc.emit(ipc.EVENTS.state, s);
        shell.show("transfer");
        const paths = Array.from({ length: 1000 }, (_, i) => `/tmp/File-${i}.txt`);
        paths.push("/tmp/a/カ\u3099.txt", "/tmp/b/ガ.TXT");
        ipc.emit("tauri://drag-drop", { paths });
        await tick();
        const choose = doc.querySelector(`[data-fk="z:${peer.id}|pick"]`);
        choose.click();
        if (review.hidden || review.querySelectorAll("li").length !== 25
            || !pick("confirm").hasAttribute("aria-disabled")) throw new Error("Unresolved name conflict allowed sending");
        pick("conflicts").click();
        if (review.querySelectorAll("[data-name-conflict]").length !== 2) throw new Error("Matching names missing");
        review.querySelector('[data-action="remove-file"]').click();
        if (pick("confirm").hasAttribute("aria-disabled")) throw new Error("Removal did not resolve the conflict");
        input(pick("filter"), "File-999.txt");
        if (review.querySelectorAll("li").length !== 1 || !isFocused(pick("filter"))) throw new Error("Search lost focus");
        peer.session = "101";
        ipc.emit(ipc.EVENTS.state, structuredClone(s));
        await tick();
        pick("confirm").click();
        if (!pick("confirm").hasAttribute("aria-disabled") || review.hidden || calls() !== before ||
            !review.textContent.includes("File-999.txt")) throw new Error("A new connection reused a reviewed recipient");
      } finally {
        pick("clear").click();
        restore();
      }
    });
    await step("file-batch-review", async () => {
      const s = structuredClone(raw.state);
      const offer = "9".repeat(32);
      const names = Array.from({ length: 10_000 }, (_, i) => `File-${i}.txt`);
      const t = { ...s.transfers[0], offer, direction: "receive", state: { type: "offered" },
        review: { token: "7", entries: names.map(name => [name, 1]) } };
      s.transfers = [t];
      const sendState = () => ipc.emit(ipc.EVENTS.state, structuredClone(s));
      const card = () => doc.querySelector(`[data-transfer="${offer}"]`);
      const pick = key => card().querySelector(`[data-fk="t:${offer}|${key}"]`);
      const disabled = key => pick(key).getAttribute("aria-disabled") === "true";
      try {
        shell.show("transfer");
        sendState();
        card().querySelector("summary").click();
        input(pick("offer|filter"), "file-9999.");
        if (card().querySelectorAll("ol li").length !== 1 || !isFocused(pick("offer|filter"))) {
          throw new Error("Offer search must reach the last item and keep keyboard focus");
        }
        delete t.review;
        t.state = { type: "conflict", entries: names };
        sendState();
        input(pick("name|File-0.txt"), "résumé.txt");
        pick("conflicts|next").click();
        pick("skip-all").click();
        if (!disabled("apply")) throw new Error("A bulk action confirmed a hidden draft");
        pick("undo-bulk").click();
        pick("unresolved").click();
        const first = pick("name|File-0.txt");
        if (first?.value !== "résumé.txt" || !isFocused(first)) throw new Error("Lost draft or focus after paging");
        pick("rename|File-0.txt").click();
        pick("skip-all").click();
        if (disabled("apply") || pick("rename|File-0.txt").getAttribute("aria-pressed") !== "true") {
          throw new Error("The bulk choice replaced a confirmed rename");
        }
        t.can_reveal = true;
        t.state = { type: "done", entries: names.map((entry, i) => ({ entry, outcome: i === 0
          ? { type: "published", renamed: "résumé.txt" } : { type: i === 9999 ? "published" : "skipped" } })) };
        sendState();
        if (card().querySelectorAll("[data-outcome]").length !== 25) throw new Error("Unbounded results");
        input(pick("results|filter"), "re\u0301sume\u0301");
        if (card().querySelectorAll("[data-outcome]").length !== 1 ||
            !card().querySelector("[data-outcome]").textContent.includes(names[0])) throw new Error("Missing renamed result");
        const locate = () => card().querySelector("[data-show-entry]");
        checkActionName(pick("reveal"));
        checkActionName(locate());
        locate().focus();
        locate().click();
        checkActionName(locate());
        if (!isFocused(locate()) || !disabled("reveal")) throw new Error("Show in folder lost busy focus");
        await tick();
        const revealed = ipc.calls().filter(c => c.cmd === "transfer_reveal");
        if (revealed.length !== 1 || revealed[0].args.offer !== offer ||
            revealed[0].args.entry !== "résumé.txt" || !isFocused(locate()) ||
            card().querySelectorAll("[data-outcome]").length !== 1) {
          throw new Error("Show in folder lost the rename, filter or keyboard focus");
        }
        pick("results|unsaved").click();
        if (locate() || card().querySelectorAll('[data-outcome="skipped"]').length !== 25) {
          throw new Error("Wrong unsaved results");
        }
      } finally {
        restore();
      }
    });
    await step("destination-progress", async () => {
      const s = structuredClone(raw.state);
      const t = s.transfers[0];
      Object.assign(t, { direction: "receive", state: { type: "accepted" }, done: 0, total: 4096,
        destination_progress: { prepared: 0, total: 10000 } });
      try {
        shell.show("transfer");
        ipc.emit(ipc.EVENTS.state, structuredClone(s));
        const card = () => doc.querySelector(`[data-transfer="${t.offer}"]`);
        const cancel = () => card().querySelector(`[data-fk="t:${t.offer}|cancel"]`);
        const progress = card().querySelector("progress");
        const original = cancel();
        original.focus();
        t.destination_progress.prepared = 4200;
        ipc.emit(ipc.EVENTS.state, structuredClone(s));
        await tick();
        if (!isFocused(original) || progress !== card().querySelector("progress")
            || progress.value !== 4200 || progress.max !== 10000
            || progress.getAttribute("aria-valuetext") !== "Prepared 4200 of 10000 items"
            || card().querySelector("[data-progress]").textContent !== "Prepared 4200 of 10000 items") {
          throw new Error("Destination progress lost focus or showed the wrong item count");
        }
        delete t.destination_progress;
        ipc.emit(ipc.EVENTS.state, structuredClone(s));
        await tick();
        const ready = card().querySelector("progress");
        if (!isFocused(cancel()) || ready.max !== 4096 || ready.hasAttribute("aria-valuetext")
            || card().textContent.includes("Prepared 4200")) {
          throw new Error("Opening the data connection kept stale preparation progress or lost focus");
        }
      } finally {
        restore();
      }
    });

    await step("save-progress", async () => {
      const s = structuredClone(raw.state);
      const t = s.transfers[0];
      Object.assign(t, { direction: "receive", state: { type: "verified" }, done: 1024, total: 1024,
        saving: { processed: 1, total: 8 } });
      try {
        shell.show("transfer");
        ipc.emit(ipc.EVENTS.state, structuredClone(s));
        const card = doc.querySelector(`[data-transfer="${t.offer}"]`);
        const cancel = card.querySelector(`[data-fk="t:${t.offer}|cancel"]`);
        const progress = card.querySelector("progress");
        cancel.focus();
        t.saving.processed = 4;
        ipc.emit(ipc.EVENTS.state, s);
        await tick();
        if (!isFocused(cancel) || progress !== card.querySelector("progress")
            || progress.value !== 4 || progress.max !== 8
            || progress.getAttribute("aria-valuetext") !== "Processed 4 of 8 items"
            || card.querySelector("[data-progress]").textContent !== "Processed 4 of 8 items") {
          throw new Error("Save progress lost focus or displayed bytes instead of items");
        }
      } finally {
        restore();
      }
    });
    await step("preparation-progress", async () => {
      const s = structuredClone(raw.state);
      const t = s.transfers[0];
      t.state = { type: "preparing" };
      t.done = 0;
      t.total = 0;
      t.preparation = {entries: 1, checked: 0};
      try {
        shell.show("transfer");
        ipc.emit(ipc.EVENTS.state, structuredClone(s));
        const card = doc.querySelector(`[data-transfer="${t.offer}"]`);
        const cancel = card.querySelector(`[data-fk="t:${t.offer}|cancel"]`);
        cancel.focus();
        t.preparation = {entries: 1, checked: 1024, total: 4096};
        ipc.emit(ipc.EVENTS.state, s);
        await tick();
        if (!isFocused(cancel) || !card.querySelector("[data-progress]").textContent.includes("25%")) {
          throw new Error("Preparation updates lost focus or reported incorrect progress");
        }
      } finally {
        restore();
      }
    });
  }
  for (const [file, channel] of EVENT_MAP) {
    if (!raw.events[file]) { actions.push({ name: `event:${file}`, status: "skip", detail: "missing from fixture" }); continue; }
    await step(`event:${file}`, async () => {
      ipc.emit(ipc.EVENTS[channel], structuredClone(raw.events[file]));
      await tick();
    });
  }
  await step("transfer-edit-rename", async () => {
    ipc.emit(ipc.EVENTS.state, structuredClone(raw.state));
    doc.querySelector('[data-nav="transfer"]').click();
    await tick();
    const panel = doc.querySelector('[data-panel="transfer"]');
    const conflict = raw.state.transfers.find(t => t.state.type === "conflict");
    const entry = conflict.state.entries[0];
    const control = (key) => panel.querySelector(`[data-fk="t:${conflict.offer}|${key}"]`);
    const edit = (name) => {
      const input = control(`name|${entry}`);
      input.focus();
      input.value = name;
      input.setSelectionRange?.(2, 4);
      if (win) input.dispatchEvent(new win.Event("input", { bubbles: true }));
      else input.dispatch("input");
      return input;
    };
    const submissions = () => ipc.calls().filter(c => c.cmd === "transfer_resolve");
    edit("first.pdf");
    control(`rename|${entry}`).click();
    const changed = edit("final.pdf");
    const running = raw.state.transfers.find(t => t.state.type === "running");
    ipc.emit(ipc.EVENTS.transfer, {
      type: "transfer", offer: running.offer, state: running.state,
      done: running.done + 1, total: running.total,
    });
    await tick();
    if (!isFocused(changed) || (win && (changed.selectionStart !== 2 || changed.selectionEnd !== 4))) {
      return { ok: false, detail: "Editing lost focus or selection during a progress update." };
    }
    if (control("apply").getAttribute("aria-disabled") !== "true") return { ok: false, detail: "Old name is still selected." };
    control("apply").click();
    if (submissions().length) return { ok: false, detail: "Sent the previous name." };
    const input = control(`name|${entry}`);
    if (win) input.dispatchEvent(new win.KeyboardEvent("keydown", { key: "Enter", bubbles: true }));
    else input.dispatch("keydown", { key: "Enter" });
    const summary = panel.querySelector("[data-choice]").textContent;
    control("apply").click();
    await tick();
    const calls = submissions();
    const sent = calls[0]?.args;
    const ok = calls.length === 1 && sent.offer === conflict.offer && sent.actions.length === 1
      && sent.actions[0].entry === entry && sent.actions[0].action.type === "rename"
      && sent.actions[0].action.name === "final.pdf" && summary.includes("final.pdf");
    return { ok, detail: ok ? "Final name confirmed by Enter and sent once." : "Rename summary and IPC disagree." };
  });
  // The fixture loop already delivered a terminal result. A fresh prompt
  // must have its own attempt even when it uses the same example code.
  const finishedAttempt = raw.events.event_pairing_result?.attempt;
  const firstDialogAttempt = (finishedAttempt ?? 0) + 1;
  // A pairing_prompt on Connect a computer opens Devices and focuses the dialog.
  await step("pairing-prompt-from-connect", async () => {
    if (!raw.events.event_pairing_prompt) return { ok: false, detail: "event_pairing_prompt fixture is missing" };
    doc.querySelector('[data-nav="home"]').click();
    doc.querySelector('[data-view="connect"]').click();
    if (finishedAttempt != null) {
      ipc.emit(ipc.EVENTS.pairing, { ...raw.events.event_pairing_prompt, attempt: finishedAttempt });
      await tick();
      if (doc.querySelector('[data-panel="connect"]').hidden || doc.querySelector('[role="dialog"]')) {
        throw new Error("A late prompt reopened the pairing dialog");
      }
    }
    ipc.emit(ipc.EVENTS.pairing, { ...raw.events.event_pairing_prompt, attempt: firstDialogAttempt, code: "" });
    await tick();
    if (doc.querySelector('[data-panel="connect"]').hidden || doc.querySelector('[role="dialog"]')) {
      throw new Error("An incomplete prompt opened a pairing dialog");
    }
    ipc.emit(ipc.EVENTS.pairing, { ...raw.events.event_pairing_prompt, attempt: firstDialogAttempt, supports_requests: true });
    await tick();
    const devices = doc.querySelector('[data-panel="devices"]');
    const dlg = devices.querySelector('[role="dialog"]');
    if (devices.hasAttribute("hidden")) return { ok: false, detail: "Devices panel is hidden" };
    if (!dlg) return { ok: false, detail: "dialog did not render" };
    return { ok: !!isFocused(dlg), detail: isFocused(dlg) ? "dialog has focus" : "dialog lacks focus" };
  });
  await step("pairing-review", async () => {
    const review = raw.events.event_pairing_review;
    if (!review) return { ok: false, detail: "event_pairing_review fixture is missing" };
    doc.querySelector('[data-action="pair-match"]').click();
    const waiting = doc.querySelector('[role="dialog"]');
    if (!isFocused(waiting)) return { ok: false, detail: "The access step did not take the focus." };
    const accept = waiting.querySelector('[data-action="pair-accept"]');
    ipc.emit(ipc.EVENTS.state, { ...structuredClone(raw.state),
      pairing: { open_until: null, attempts_left: 0, closed_reason: "expired", awaiting_decision: true } });
    const panel = doc.querySelector('[data-panel="devices"]');
    if (panel.querySelector('[data-action="pairing-open"]') || !panel.contains(waiting)) {
      return { ok: false, detail: "Admission expiry interrupted the open pairing dialog." };
    }
    if (!accept.disabled) return { ok: false, detail: "Pairing available before the request arrived." };
    accept.click();
    ipc.emit(ipc.EVENTS.pairing, { ...review, attempt: firstDialogAttempt, request: { files: "yes" } });
    if (!doc.querySelector('[role="dialog"]')?.querySelector('[data-action="pair-accept"]')?.disabled) {
      throw new Error("A damaged request enabled pairing");
    }
    ipc.emit(ipc.EVENTS.pairing, { ...structuredClone(review), attempt: firstDialogAttempt });
    await tick();
    const dlg = doc.querySelector('[role="dialog"]');
    const selected = key => dlg.querySelector(`[data-dperm="${key}"]`).checked;
    const offered = ["control", "text", "files"].every(key => dlg.querySelector(`[data-preset="${key}"]`));
    if (dlg.querySelector('[data-field="code"]').textContent !== raw.events.event_pairing_prompt.code || !offered ||
        [...dlg.querySelectorAll("[data-dperm]")].some(input => input.checked)) {
      return { ok: false, detail: "The review changed the code, hid a request or selected access on its own." };
    }
    for (const key of ["control", "text"]) dlg.querySelector(`[data-preset="${key}"]`).click();
    const ok = !selected("files_receive") && selected("control") && selected("clip_write") &&
      !ipc.calls().some(c => c.cmd === "pairing_confirm");
    return { ok, detail: ok ? "Reduced a request before confirming." : "Review changed another grant or submitted without consent." };
  });
  await step("pairing-confirm-permissions", async () => {
    const prompt = raw.events.event_pairing_prompt;
    const answers = () => ipc.calls().filter((c) => c.cmd === "pairing_confirm");
    const before = answers().length;
    for (const initiator of [false, true]) {
      const attempt = firstDialogAttempt + Number(initiator);
      if (initiator) {
        ipc.emit(ipc.EVENTS.pairing, { ...prompt, attempt, initiator, supports_requests: true });
        doc.querySelector('[data-action="pair-match"]').click();
      }
      const dlg = doc.querySelector('[role="dialog"]');
      if (initiator) {
        for (const key of ["control", "text"]) dlg.querySelector(`[data-preset="${key}"]`).click();
        dlg.querySelector('[data-both="files"]').click(); // Selects files as well.
      }
      const accept = dlg.querySelector('[data-action="pair-accept"]');
      const controls = [...dlg.querySelectorAll("[data-dperm]")];
      const expected = controls.map((input) => input.checked);
      accept.click();
      await tick();
      const close = dlg.querySelector('[data-action="pair-close"]');
      if (!close || !isFocused(close)) return { ok: false, detail: "Close did not receive focus after confirmation." };
      for (const input of controls) input.click();
      dlg.querySelector('[data-action="pair-accept"]').click();
      const sent = answers().at(-1)?.args;
      if (initiator && Object.entries(raw.events.event_pairing_review.request).some(([key, value]) => sent.request?.[key] !== value)) {
        return { ok: false, detail: "Selected features did not match the request sent for review." };
      }
      const locked = controls.length === (initiator ? 7 : 6) && controls.every((input, i) => {
        const key = input.getAttribute("data-dperm");
        const value = key === "make_controller" ? sent.make_controller : sent.perms[key];
        return input.disabled && input.checked === expected[i] && input.checked === value;
      });
      if (!locked || !sent.accept || sent.attempt !== attempt) return { ok: false, detail: "Pairing choices differ from the submitted permissions." };
      close.click();
      if (doc.querySelector('[role="dialog"]')) return { ok: false, detail: "Close kept the pairing dialog open." };
    }
    return { ok: answers().length === before + 2, detail: "Checked both pairing roles and one confirmation per request." };
  });
  await step("pairing-repeat-review", async () => {
    const s = structuredClone(raw.state);
    const peer = s.peers[0];
    for (const key in peer.my_perms) peer.my_perms[key] = key === "control";
    ipc.emit(ipc.EVENTS.state, s);
    const prompt = raw.events.event_pairing_prompt;
    const attempt = firstDialogAttempt + 2;
    ipc.emit(ipc.EVENTS.pairing, { ...prompt, attempt, initiator: false, supports_requests: true,
      fingerprint: peer.id, name: peer.name });
    doc.querySelector('[data-action="pair-match"]').click();
    if (!doc.querySelector('[data-action="pair-accept"]').disabled) {
      return { ok: false, detail: "Saved access enabled confirmation before the request arrived." };
    }
    ipc.emit(ipc.EVENTS.pairing, { type: "pairing_review", attempt,
      request: { control: false, shared_pointer: false, clipboard: false, files: true } });
    await tick();
    const dlg = doc.querySelector('[role="dialog"]');
    const saved = dlg.querySelector('[data-field="saved"]');
    const requested = dlg.querySelector('[data-field="requested"]');
    const compared = saved?.textContent.includes("Mouse & keyboard") && requested?.textContent === "Receive files" &&
      dlg.querySelector('[data-dperm="control"]').checked && !dlg.querySelector('[data-dperm="files_receive"]').checked;
    dlg.querySelector('[data-preset="control"]').click();
    dlg.querySelector('[data-preset="files"]').click();
    dlg.querySelector('[data-action="pair-accept"]').click();
    await tick();
    const sent = ipc.calls().filter(c => c.cmd === "pairing_confirm" && c.args.attempt === attempt);
    const perms = sent[0]?.args.perms;
    const ok = compared && sent.length === 1 && perms?.files_receive && Object.values(perms).filter(Boolean).length === 1;
    dlg.querySelector('[data-action="pair-close"]')?.click();
    return { ok, detail: ok ? "Compared saved access with the request and allowed files only." : "Repeat pairing changed the user's selection." };
  });
  await step("pairing-after-approval", async () => {
    const s = structuredClone(raw.state);
    const peer = s.peers[0];
    const attempt = firstDialogAttempt + 2;
    const saved = ipc.calls().find(c => c.cmd === "pairing_confirm" && c.args.attempt === attempt);
    peer.my_perms = saved.args.perms;
    s.me.controller = false;
    s.controlled_by = null;
    s.focus = { mode: "local" };
    s.pairing = { open_until: null, attempts_left: 0, closed_reason: "paired" };
    ipc.emit(ipc.EVENTS.pairing, { type: "pairing_result", attempt, ok: true, peer: peer.id });
    ipc.emit(ipc.EVENTS.state, s);
    await tick();
    const panel = doc.querySelector('[data-panel="devices"]');
    const next = panel.querySelector('[data-section="after-pairing"]');
    if (next.hidden || !next.querySelector('[data-action="next-transfer"]') ||
        !panel.querySelector('[data-hint="controller"]').closest("[hidden]") ||
        !panel.querySelector('[data-role="macos-perm-banner"]').hidden) {
      return { ok: false, detail: "File sharing was obscured by an unrelated input setup step." };
    }
    ipc.emit(ipc.EVENTS.state, { ...s, peers: s.peers.slice(1) });
    await tick();
    return { ok: next.hidden, detail: next.hidden ? "Files only led to Sharing and cleared on forget." : "Stale pairing guide after forgetting the device." };
  });
  await step("pairing-retry-after-close", async () => {
    const prompt = raw.events.event_pairing_prompt;
    const attempt = firstDialogAttempt + 3;
    const panel = doc.querySelector('[data-panel="devices"]');
    ipc.emit(ipc.EVENTS.pairing, { ...prompt, attempt, supports_requests: true });
    ipc.emit(ipc.EVENTS.pairing, { ...raw.events.event_pairing_review, attempt });
    await tick();
    doc.querySelector('[data-action="pair-match"]').click();
    const dlg = panel.querySelector('[role="dialog"]');
    dlg.querySelector('[data-preset="text"]').click();
    let fail;
    pendingConfirmation = new Promise((_, reject) => { fail = reject; });
    dlg.querySelector('[data-action="pair-accept"]').click();
    pendingConfirmation = undefined;
    dlg.querySelector('[data-action="pair-close"]').click();
    doc.querySelector('[data-nav="home"]').click();
    const left = panel.hidden && !panel.querySelector('[role="dialog"]');
    fail(new Error("Try again."));
    await tick();
    const answers = () => ipc.calls().filter(c => c.cmd === "pairing_confirm" && c.args.attempt === attempt);
    const restored = left && !panel.hidden && isFocused(dlg) && answers().length === 1 &&
      dlg.querySelector("[data-pair-error]").textContent === "Try again." &&
      dlg.querySelector('[data-field="code"]').textContent === prompt.code &&
      dlg.querySelector('[data-preset="files"]').getAttribute("aria-pressed") === "false";
    dlg.querySelector('[data-action="pair-accept"]').click();
    await tick();
    const sent = answers();
    const ok = restored && sent.length === 2 && sent[1].args.accept && sent[1].args.perms.clip_write && !sent[1].args.perms.files_receive;
    ipc.emit(ipc.EVENTS.pairing, { type: "pairing_result", attempt, ok: false, why: "rejected" });
    return { ok, detail: ok ? "Restored the same choices and waited for an explicit retry." : "A failed confirmation lost focus, permissions or the retry action." };
  });
  await step("same-name-permission-and-address-shortcuts", async () => {
    const s = structuredClone(raw.state);
    const [a, b] = s.peers;
    b.name = a.name;
    b.receive_label = a.receive_label;
    b.online = true;
    b.my_perms.files_send = false;
    s.me.controller = true;
    ipc.emit(ipc.EVENTS.state, s);
    doc.querySelector('[data-nav="transfer"]').click();
    const target = doc.querySelector(`[data-fk="z:${b.id}|perms"]`);
    if (!target?.getAttribute("aria-label")?.includes(b.id.slice(0, 8))) return { ok: false, detail: "Same-name destination lacks its device ID." };
    target.click();
    const devices = doc.querySelector('[data-panel="devices"]');
    const permission = devices.querySelector(`[data-peer="${b.id}"]`).querySelector('[data-perm="files_send"]');
    if (!isFocused(permission) || permission.closest("[hidden]")) return { ok: false, detail: "Wrong file permission focused." };
    const progress = structuredClone(s);
    progress.transfers.find(t => t.state.type === "running").done++;
    ipc.emit(ipc.EVENTS.state, progress);
    await tick();
    if (!isFocused(permission) || !devices.contains(permission)) {
      return { ok: false, detail: "Transfer progress replaced the focused permission." };
    }
    doc.querySelector('[data-view="connect"]').click();
    if (doc.querySelector('[data-panel="connect"]').hidden) return { ok: false, detail: "Connect a computer did not open." };
    shell.show("connect", true, { manual: true });
    const host = doc.querySelector('[data-field="host"]');
    return { ok: isFocused(host) && host.closest("details").hasAttribute("open"), detail: "Checked device ID, permission focus during transfers and manual address focus." };
  });
  await step("pairing-decision-after-timeout", async () => {
    shell.show("connect");
    const panel = doc.querySelector('[data-panel="connect"]');
    const manual = panel.querySelector('[data-section="manual"]');
    const endpoint = "192.0.2.4:24832";
    manual.querySelector('[data-field="host"]').value = endpoint;
    const check = panel.querySelector('[data-role="diagnosis"]');
    const message = panel.querySelector('[data-role="error"]');
    const count = () => ipc.calls().filter(c => c.cmd === "diagnose").length;
    const pair = async why => {
      const previous = pairingAttempt;
      manual.querySelector('[data-action="pair"]').click();
      await tick();
      if (pairingAttempt !== previous + 1) throw new Error("Missing pairing attempt");
      ipc.emit(ipc.EVENTS.pairing, { type: "pairing_result", attempt: pairingAttempt, ok: false, why });
      await tick();
    };
    const failure = { type: "diagnosis", endpoint, steps: [{ name: "tcp", status: "failed", code: "timeout" }] };
    const before = count();
    await pair("connection_timeout");
    failure.request_id = ipc.calls().filter(c => c.cmd === "diagnose").at(-1)?.args.request_id;
    ipc.emit(ipc.EVENTS.diagnosis, failure);
    if (check.hidden || check.querySelector('[data-role="verdict"]')?.getAttribute("data-state") !== "failed"
        || !message.textContent.includes("Connect a computer")) {
      throw new Error("The timeout did not show the connection check and retry instructions");
    }
    await pair("rejected");
    ipc.emit(ipc.EVENTS.diagnosis, failure);
    return { ok: check.hidden && !message.hidden && message.textContent === "Pairing was declined." && count() === before + 1,
      detail: "Checked that a late network diagnosis cannot replace a pairing decision." };
  });
  await step("pairing-retry-from-list", async () => {
    const s = structuredClone(raw.state);
    const endpoint = "192.0.2.4:24832";
    s.peers = [];
    s.me.listening = true;
    s.settings.listening = true;
    s.pairing = { open_until: null, attempts_left: 0, closed_reason: "attempts_exhausted" };
    s.candidates = [{ name: "Test computer", source: "lan", addresses: [endpoint] }];
    ipc.emit(ipc.EVENTS.state, s);
    shell.show("connect");
    const network = doc.querySelector('[data-panel="connect"]');
    const devices = doc.querySelector('[data-panel="devices"]');
    const windowHint = network.querySelector('[data-role="pairing-open"]');
    if (windowHint.hidden || !/No attempts left.*Accept requests/.test(windowHint.textContent)) {
      throw new Error("The receiver has no action to reopen the window");
    }
    const manual = network.querySelector('[data-section="manual"]');
    manual.querySelector("details").setAttribute("open", "");
    manual.querySelector('[data-field="host"]').value = endpoint;
    const before = pairingAttempt;
    manual.querySelector('[data-action="pair"]').click();
    await tick();
    ipc.emit(ipc.EVENTS.pairing, { type: "pairing_result", attempt: pairingAttempt, ok: false, why: "connection_timeout" });
    await tick();
    const diagnosis = network.querySelector('[data-role="diagnosis"]');
    if (diagnosis.hidden || pairingAttempt !== before + 1) throw new Error("No pending check after timeout");
    const latest = () => ipc.calls().filter(c => c.cmd === "diagnose").at(-1)?.args;
    const original = latest();
    if (!Number.isSafeInteger(original?.request_id) || original.endpoint !== endpoint) throw new Error("Missing check ID");
    const late = { type: "diagnosis", ...original, steps: [{ name: "tcp", status: "failed" }] };
    network.querySelector('[data-role="lan-list"]').querySelector('[data-action="pair"]').click();
    await tick();
    if (pairingAttempt !== before + 2 || ipc.calls().filter(c => c.cmd === "pair_with").at(-1)?.args.endpoint.value !== endpoint) {
      throw new Error("The retry did not use the original address");
    }
    ipc.emit(ipc.EVENTS.pairing, { type: "pairing_result", attempt: pairingAttempt, ok: true });
    ipc.emit(ipc.EVENTS.diagnosis, late);
    if (devices.querySelector("[data-device-status]").textContent !== "Pairing succeeded") throw new Error("Missing decision");
    shell.show("connect");
    if (!diagnosis.hidden || !network.querySelector('[data-role="error"]').hidden) throw new Error("Stale pairing feedback");
    manual.querySelector('[data-action="check"]').click();
    await tick();
    const current = latest();
    if (current.endpoint !== endpoint || current.request_id === original.request_id) throw new Error("Check ID reused");
    const verdict = () => diagnosis.querySelector('[data-role="verdict"]');
    ipc.emit(ipc.EVENTS.diagnosis, { type: "diagnosis", ...current, steps: [
      { name: "tls", status: "ok" }, { name: "trust", status: "ok" },
    ] });
    if (verdict()?.getAttribute("data-state") !== "unknown") throw new Error("Unverified identity");
    diagnosis.querySelector('[data-action="recheck"]').click();
    await tick();
    const checked = latest();
    if (checked.endpoint !== endpoint || checked.request_id === current.request_id) throw new Error("Retry ID reused");
    const steps = ["resolve", "tcp", "tls", "trust"].map(name =>
      ({ name, status: "ok", detail: "", elapsed_ms: 1 }));
    ipc.emit(ipc.EVENTS.diagnosis, { type: "diagnosis", ...checked, steps });
    ipc.emit(ipc.EVENTS.diagnosis, late);
    return { ok: verdict()?.getAttribute("data-state") === "ok" && /paired computer/i.test(verdict().textContent),
      detail: "Verified that an earlier check cannot overwrite a fresh result after a retry from the list." };
  });
  await step("file-offer-expiry", async () => {
    const s = structuredClone(raw.state);
    const t = s.transfers[0];
    Object.assign(t, { direction: "send", relay: true, done: 0, state: { type: "failed", why: "no_answer" } });
    shell.show("transfer");
    ipc.emit(ipc.EVENTS.state, s);
    await tick();
    const card = doc.querySelector(`[data-transfer="${t.offer}"]`);
    const status = card.querySelector("[data-status]").textContent;
    const ok = status.includes("Offer expired before confirmation arrived") && status.includes("Check Sharing")
      && !card.querySelector(`[data-fk="t:${t.offer}|cancel"]`);
    return { ok, detail: "Checked the expiry message and available actions for a forwarded offer." };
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
  const labels = { ...app.MENUS, devices: "Devices", onboarding: "System permissions", layout: "Arrange displays", connect: "Connect a computer" };
  const toolbar = doc.createElement("header");
  toolbar.className = "shell-toolbar";
  toolbar.setAttribute("data-toolbar", "");
  const nav = doc.createElement("nav");
  nav.className = "shell-nav";
  const main = doc.createElement("main");
  main.className = "shell-main";
  for (const p of Object.keys(app.MENUS)) {
    const b = doc.createElement("button");
    b.setAttribute("type", "button");
    b.setAttribute("data-nav", p);
    b.textContent = labels[p] ?? p;
    nav.append(b);
  }
  for (const p of app.PANELS) {
    const s = doc.createElement("section");
    s.setAttribute("data-panel", p);
    s.setAttribute("aria-label", labels[p] ?? p);
    main.append(s);
  }
  const notice = doc.createElement("div");
  notice.className = "shell-notice";
  notice.setAttribute("data-notice", "");
  const sidebar = doc.createElement("aside");
  sidebar.className = "shell-sidebar";
  sidebar.setAttribute("data-sidebar", "");
  sidebar.append(nav);
  doc.body.append(sidebar, toolbar, main, notice);
}

async function main() {
  const cap = captureErrors(globalThis);
  let actions;
  try {
    const app = await import("./app.js"); // belum ada [data-panel]: tidak memulai sendiri
    buildShell(document, app);
    const theme = localOs() === "windows" && (theme => ipc.invoke("selftest_ui_theme", { theme }));
    actions = await runUiSelfTest({ doc: document, app, errors: cap.errors, theme });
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

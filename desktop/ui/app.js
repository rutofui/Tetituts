// Cangkang: memasang panel, meneruskan state, navigasi, notify, drop berkas.
// Tidak menyentuh global Tauri (hanya lewat lib/ipc.js). Tidak boleh gagal di bawah backend palsu.
import * as ipc from "./lib/ipc.js";
import * as state from "./lib/state.js";

export const PANELS = ["devices", "onboarding", "layout", "transfer", "broadcast", "connect", "settings"];

export async function start(doc = globalThis.document) {
  const drops = new Set();
  const sections = {};
  for (const s of doc.querySelectorAll("[data-panel]")) sections[s.getAttribute("data-panel")] = s;
  const noticeEl = doc.querySelector("[data-notice]");

  const ctx = {
    ipc,
    state,
    on_file_drop(fn) {
      drops.add(fn);
      return () => drops.delete(fn);
    },
    notify(text) {
      if (noticeEl) noticeEl.textContent = String(text);
    },
  };

  const mounted = {};
  for (const name of PANELS) {
    const root = sections[name];
    if (!root) continue;
    try {
      const mod = await import(`./panels/${name}.js`);
      mounted[name] = mod.mount(root, ctx);
    } catch (e) {
      ctx.notify(`Panel ${name} gagal dimuat: ${e?.message ?? e}`);
    }
  }

  function show(name) {
    for (const [n, el] of Object.entries(sections)) {
      if (n === name) el.removeAttribute("hidden");
      else el.setAttribute("hidden", "");
    }
    for (const b of doc.querySelectorAll("[data-nav]")) {
      if (b.getAttribute("data-nav") === name) b.setAttribute("aria-current", "page");
      else b.removeAttribute("aria-current");
    }
  }
  for (const b of doc.querySelectorAll("[data-nav]")) {
    b.addEventListener("click", () => show(b.getAttribute("data-nav")));
  }
  show("devices");

  const push = (s) => {
    for (const p of Object.values(mounted)) {
      try {
        p.update(s);
      } catch (e) {
        ctx.notify(`Pembaruan panel gagal: ${e?.message ?? e}`);
      }
    }
  };
  state.subscribe(push);
  const stopDrop = ipc.onFileDrop((paths) => {
    for (const fn of [...drops]) fn(paths);
  });
  // push dipanggil lewat subscribe saat start() memasang snapshot atau event.
  await state.start();

  return {
    ctx,
    show,
    mounted,
    stop() {
      stopDrop();
      for (const p of Object.values(mounted)) p.unmount();
    },
  };
}

if (globalThis.document?.querySelector?.("[data-panel]")) {
  start().catch((e) => console.error(e)); // eslint-disable-line no-console
}

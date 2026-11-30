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
    // notify(text, { panel }): teks selalu tampil; bila ada panel, tombol "Buka" di wilayah notice
    // (tidak merebut navigasi; hanya pairing_prompt yang memindahkan tab, lihat di bawah).
    notify(text, opts) {
      if (!noticeEl) return;
      noticeEl.textContent = String(text); // di DOM nyata ini juga membuang tombol lama
      const target = opts?.panel;
      if (typeof target === "string" && sections[target]) {
        const b = doc.createElement("button");
        b.setAttribute("type", "button");
        b.setAttribute("data-action", "notice-open");
        b.textContent = "Buka";
        b.addEventListener("click", () => show(target));
        noticeEl.append(b);
      }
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

  // K-15/K-18: permintaan pemasangan harus terlihat dari tab mana pun. Tab Perangkat dibuka lalu dialognya
  // difokuskan (dialog dirender panel saat section masih tersembunyi, tempat focus() tidak berefek).
  const focusDialog = () => {
    const d = sections.devices?.querySelector('[role="dialog"]');
    d?.focus?.();
    return !!d;
  };
  const stopPairing = ipc.listen(ipc.EVENTS.pairing, (ev) => {
    if (ev?.type !== "pairing_prompt") return;
    show("devices");
    if (!focusDialog()) queueMicrotask(focusDialog); // pendengar panel bisa berjalan setelah pendengar ini
  });
  // Pesan engine ("belum tersedia" dsb.) tampil di wilayah notice.
  const stopNotice = ipc.listen(ipc.EVENTS.notice, (ev) => {
    const msg = typeof ev === "string" ? ev : ev?.message;
    if (msg) ctx.notify(msg);
  });
  // Notice awal (mis. folder penerimaan, tray) dipancarkan backend saat app_state pertama dari
  // jendela ini: pendengarnya harus sudah terdaftar (listen Tauri asinkron).
  await stopNotice.ready;
  // push dipanggil lewat subscribe saat start() memasang snapshot atau event.
  await state.start();

  return {
    ctx,
    show,
    mounted,
    stop() {
      stopDrop();
      stopPairing();
      stopNotice();
      for (const p of Object.values(mounted)) p.unmount();
    },
  };
}

if (globalThis.document?.querySelector?.("[data-panel]")) {
  start().catch((e) => console.error(e)); // eslint-disable-line no-console
}

import * as ipc from "./lib/ipc.js";
import * as state from "./lib/state.js";
import { localOs } from "./lib/support.js";

export const PANELS = ["devices", "onboarding", "layout", "transfer", "broadcast", "connect", "settings"];

export async function start(doc = globalThis.document) {
  const drops = new Set();
  const sections = {};
  for (const s of doc.querySelectorAll("[data-panel]")) sections[s.getAttribute("data-panel")] = s;
  const noticeEl = doc.querySelector("[data-notice]");
  const main = doc.querySelector("main");
  const local = doc.querySelector("[data-local]");
  const localName = doc.querySelector("[data-local-name]");
  const onboardingNav = doc.querySelector('[data-nav="onboarding"]');

  const transferNav = doc.querySelector('[data-nav="transfer"]');
  const settingsNav = doc.querySelector('[data-nav="settings"]');
  const pairingDialog = () => sections.devices?.querySelector('[role="dialog"]');
  let noticeTimer = null;
  let noticeSeq = 0; // identitas pemberitahuan yang sedang tampil
  let noticeOffer = null;
  let noticePanel = null;
  const clearNotice = () => {
    clearTimeout(noticeTimer);
    noticeTimer = null;
    noticeOffer = null;
    noticePanel = null;
    if (noticeEl) noticeEl.textContent = "";
  };

  const ctx = {
    ipc,
    state,
    show(name) { show(name, true); },
    on_file_drop(fn) {
      drops.add(fn);
      return () => drops.delete(fn);
    },
    // Kembalikan identitas pemberitahuan; dismiss_notice(id) hanya menutupnya bila masih tampil.
    dismiss_notice(id) {
      if (id && id === noticeSeq) clearNotice();
    },
    update_available(version) {
      if (version) {
        settingsNav?.setAttribute("data-attention", "true");
        settingsNav?.setAttribute("aria-label", `Settings, version ${version} available`);
      } else {
        settingsNav?.removeAttribute("data-attention");
        settingsNav?.removeAttribute("aria-label");
      }
    },
    notify(text, opts) {
      if (!noticeEl || (opts?.ifIdle && noticeEl.textContent)) return 0;
      const id = ++noticeSeq;
      clearTimeout(noticeTimer);
      noticeTimer = null;
      noticePanel = opts?.panel ?? null;
      noticeOffer = opts?.offer ?? null;
      const msg = String(text ?? "");
      noticeEl.textContent = msg;
      if (!msg) return id;
      const target = opts?.panel;
      if (typeof target === "string" && sections[target]) {
        const b = doc.createElement("button");
        b.setAttribute("type", "button");
        b.setAttribute("data-action", "notice-open");
        b.textContent = opts?.label || "Open";
        b.addEventListener("click", () => {
          show(target, true, opts);
        });
        noticeEl.append(b);
      } else {
        noticeTimer = setTimeout(() => {
          noticeTimer = null;
          noticeEl.textContent = "";
        }, Math.max(6000, msg.length * 70)); // pesan panjang butuh waktu baca lebih lama
        noticeTimer?.unref?.();
      }
      const x = doc.createElement("button");
      x.setAttribute("type", "button");
      x.setAttribute("data-action", "notice-dismiss");
      x.setAttribute("aria-label", "Dismiss notification");
      x.textContent = "×";
      x.addEventListener("click", clearNotice);
      noticeEl.append(x);
      return id;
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
      ctx.notify(`Could not open ${root.getAttribute("aria-label") ?? name}. ${e?.message ?? e}`);
    }
  }

  function show(name, focus = false, opts = {}) {
    if (!sections[name] || (name !== "devices" && pairingDialog())) return false;
    if (name === noticePanel) clearNotice();
    const changed = sections[name].hidden;
    for (const [n, el] of Object.entries(sections)) {
      if (n === name) el.removeAttribute("hidden");
      else el.setAttribute("hidden", "");
    }
    for (const b of doc.querySelectorAll("[data-nav]")) {
      if (b.getAttribute("data-nav") === name) b.setAttribute("aria-current", "page");
      else b.removeAttribute("aria-current");
    }
    if (main && changed) main.scrollTop = 0;
    if (changed) doc.scrollingElement?.scrollTo?.(0, 0); // jendela sempit: dokumen yang bergulir, bukan main
    if (focus) {
      sections[name].setAttribute("tabindex", "-1");
      let dest = sections[name];
      if (name === "transfer") {
        const item = Array.from(dest.querySelectorAll("[data-transfer]")).find(
          row => opts.offer && row.getAttribute("data-transfer") === opts.offer,
        );
        const review = opts.review && dest.querySelector("[data-send-review]");
        dest = item || (review && !review.hidden && review) || dest.querySelector("[data-awaiting]") || dest;
      } else if (name === "settings" && opts.update) {
        const updates = dest.querySelector("[data-app-updates]");
        if (updates && !updates.hidden) dest = updates;
      }
      dest.focus?.();
    }
    return true;
  }
  for (const b of doc.querySelectorAll("[data-nav]")) {
    b.addEventListener("click", () => show(b.getAttribute("data-nav")));
  }
  show("devices");

  const push = (s) => {
    if (local && localName) {
      const name = s?.me?.name ?? "";
      if (localName.textContent !== name) localName.textContent = name;
      local.hidden = !name;
    }
    if (onboardingNav) {
      const isMac = (ctx.os ?? localOs()) === "macos";
      const p = s?.os_permissions;
      const needPerm = isMac && p && ["accessibility", "listen_events", "post_events"].some(
        (k) => p[k] === "denied" || p[k] === "not_determined",
      );
      // Di Windows/Linux tanpa izin yang perlu ditindaklanjuti, menu ini hanya berisi
      // "Tidak berlaku": sembunyikan agar navigasi tidak menambah pilihan kosong.
      const nothingToDo = !isMac && p && Object.values(p).every((v) => v === "granted" || v === "not_applicable");
      onboardingNav.hidden = !!nothingToDo;
      if (needPerm) {
        onboardingNav.setAttribute("data-attention", "true");
        onboardingNav.setAttribute("aria-label", "System permissions need attention");
      } else {
        onboardingNav.removeAttribute("data-attention");
        onboardingNav.removeAttribute("aria-label");
      }
    }
    if (transferNav) {
      const pending = (s?.transfers ?? []).filter(t => t.direction === "receive" && t.state?.type === "offered");
      if (noticeOffer && !pending.some(t => t.offer === noticeOffer)) clearNotice();
      const count = pending.length;
      if (count) {
        transferNav.setAttribute("data-pending", String(count));
        transferNav.setAttribute("aria-label", `Files, ${count} pending transfer${count === 1 ? "" : "s"}`);
      } else {
        transferNav.removeAttribute("data-pending");
        transferNav.removeAttribute("aria-label");
      }
    }
    for (const p of Object.values(mounted)) {
      try {
        p.update(s);
      } catch (e) {
        ctx.notify(`Could not update this panel. ${e?.message ?? e}`);
      }
    }
  };
  const stopState = state.subscribe(push);
  const stopDrop = ipc.onFileDrop((paths) => {
    for (const fn of [...drops]) fn(paths);
  });

  // Dialog baru bisa menerima fokus setelah panelnya terlihat.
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
  const stopOpenTransfers = ipc.listen("tetituts://open-transfers", (offer) => {
    if (!show("transfer", true, {offer})) ctx.notify("Finish pairing to view the transfer.", { panel: "transfer", label: "View transfer", offer });
  });
  const stopNotice = ipc.listen(ipc.EVENTS.notice, (ev) => {
    if (typeof ev === "object" && ev?.code === "identify") return;
    const msg = typeof ev === "string" ? ev : ev?.message;
    if (!msg) return;
    if (typeof ev === "object" && ev?.code === "capture_berhenti") ctx.notify(msg, { panel: "onboarding" });
    else ctx.notify(msg);
  });
  // Daftarkan pendengar sebelum app_state memancarkan pemberitahuan awal.
  await stopNotice.ready;
  await state.start();

  return {
    ctx,
    show,
    mounted,
    stop() {
      clearTimeout(noticeTimer);
      noticeTimer = null;
      stopState();
      stopDrop();
      stopPairing();
      stopNotice();
      stopOpenTransfers();
      for (const p of Object.values(mounted)) p.unmount();
    },
  };
}

if (globalThis.document?.querySelector?.("[data-panel]")) {
  start().catch((e) => console.error(e)); // eslint-disable-line no-console
}

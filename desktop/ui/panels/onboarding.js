// Panel "onboarding": status izin OS, panduan macOS terarah, dan tombol minta izin. Semua lewat ctx.ipc.
import { localOs } from "./connect.js";

const PERMS = [
  ["post_events", "Kontrol mouse dan keyboard", "Meneruskan gerakan mouse dan ketikan dari perangkat lain ke komputer ini."],
  ["listen_events", "Pemantauan input", "Membaca gerakan mouse dan ketikan Anda untuk mengendalikan perangkat lain."],
  ["accessibility", "Aksesibilitas", "Memberi Tetituts akses ke kontrol aplikasi lain di macOS."],
  ["local_network", "Jaringan lokal", "Menemukan dan menghubungkan komputer di jaringan yang sama."],
  ["bluetooth", "Bluetooth", "Menemukan perangkat terdekat lewat Bluetooth."],
  ["pasteboard", "Papan klip", "Menyinkronkan salinan teks dan berkas antarperangkat."],
];
const SETTINGS_ONLY = new Set(["local_network", "bluetooth", "pasteboard"]);
const REQUIRED_MAC_INPUT = ["accessibility", "listen_events", "post_events"];
const LABEL = {
  granted: "Diizinkan",
  denied: "Belum diizinkan",
  not_determined: "Belum ditanyakan",
  not_applicable: "Tidak berlaku di sistem ini",
  unknown: "Tidak diketahui",
};

const BTN = { denied: "Izinkan", not_determined: "Minta izin" };
const POLL_MS = 2500;

export function mount(root, ctx) {
  const doc = root.ownerDocument;
  const isMac = (ctx.os ?? localOs()) === "macos";
  let dead = false;
  let perms = null;
  let recheck_result = null; // hasil Periksa ulang, diprioritaskan sampai state berubah
  let last_state = null; // os_permissions terakhir dari state
  let recheck_base = null; // isi os_permissions di state saat Periksa ulang
  let pollTimer = null;
  let statusBusy = false;
  const same = (a, b) => JSON.stringify(a ?? null) === JSON.stringify(b ?? null);

  const el = (tag, attrs = {}, text) => {
    const e = doc.createElement(tag);
    for (const [k, v] of Object.entries(attrs)) {
      if (v !== null && v !== undefined && v !== false) e.setAttribute(k, v === true ? "" : v);
    }
    if (text !== undefined) e.textContent = text;
    return e;
  };

  const heading = el("h2", {}, "Izin sistem");
  const summary = el("p", { "data-role": "summary", "aria-live": "polite" });
  const message = el("p", { role: "status", "aria-live": "polite", "data-role": "message" });
  const guide = el("section", { class: "onb-macos-guide", "data-macos-guide": true, hidden: true });
  const list = el("ul", { class: "onb-list", "data-role": "list" });
  const actions = el("div", { class: "onb-actions" });
  const recheckBtn = el("button", { type: "button", "data-action": "recheck" }, "Periksa ulang");
  actions.append(heading, recheckBtn);

  function stateOf(k) {
    const v = perms?.[k];
    return Object.hasOwn(LABEL, v) ? v : "unknown";
  }

  const isMissing = (s) => s === "denied" || s === "not_determined";
  const anyMissing = () => perms && PERMS.some(([k]) => isMissing(stateOf(k)));
  const reqMissing = () => perms && REQUIRED_MAC_INPUT.some((k) => isMissing(stateOf(k)));

  function call(cmd, args) {
    let p;
    try { p = Promise.resolve(ctx.ipc.invoke(cmd, args)); } catch (e) { p = Promise.reject(e); }
    return p;
  }

  function fail(e) {
    if (dead) return;
    message.textContent = (e && typeof e.message === "string" && e.message) || "Terjadi kesalahan.";
  }

  function request(k, name) {
    message.textContent = "";
    call("os_permissions_request", { which: k }).then(
      () => { if (!dead) message.textContent = `Permintaan izin ${name} dikirim.`; },
      fail,
    );
  }

  function refreshStatus(silent) {
    if (dead || statusBusy) return;
    statusBusy = true;
    const base = last_state;
    call("os_permissions_status").then((r) => {
      statusBusy = false;
      if (dead) return;
      if (r && typeof r === "object") {
        recheck_result = r;
        recheck_base = base;
        perms = r;
        render();
      }
    }, (e) => {
      statusBusy = false;
      if (!silent) fail(e);
    });
  }

  function stopPoll() {
    if (pollTimer !== null) {
      clearInterval(pollTimer);
      pollTimer = null;
    }
  }

  function updatePoll() {
    const visible = !dead && !root.hasAttribute("hidden") && !doc.hidden;
    if (!isMac || !visible || !reqMissing()) {
      stopPoll();
      return;
    }
    if (pollTimer === null) {
      pollTimer = setInterval(() => refreshStatus(true), POLL_MS);
      pollTimer?.unref?.();
    }
  }

  function renderMacGuide() {
    if (!isMac || !perms || typeof perms !== "object") {
      guide.hidden = true;
      guide.replaceChildren();
      return;
    }
    const helpOpen = guide.querySelector('[data-role="macos-help"]')?.hasAttribute("open") ?? false;
    guide.hidden = false;
    const accMissing = isMissing(stateOf("accessibility")) || isMissing(stateOf("post_events"));
    const listenMissing = isMissing(stateOf("listen_events"));
    const ready = !accMissing && !listenMissing;

    const title = el(
      "h3",
      { "data-role": "macos-title" },
      ready ? "Izin input macOS sudah aktif" : "Panduan cepat izin macOS (2 langkah)",
    );
    const desc = el(
      "p",
      { "data-role": "macos-desc" },
      ready
        ? "Aksesibilitas dan Pemantauan Input sudah aktif. Bila kontrol belum bekerja setelah pembaruan aplikasi, mulai ulang Tetituts."
        : "Aktifkan izin di Pengaturan Sistem lalu mulai ulang Tetituts bila diperlukan. Status diperbarui otomatis saat Anda kembali ke jendela ini.",
    );

    const step1 = el("div", { class: "onb-step" });
    const step1Btns = [];
    if (accMissing) {
      const b = el("button", { type: "button", "data-action": "guide-accessibility" }, "Buka Aksesibilitas");
      b.addEventListener("click", () => request(
        isMissing(stateOf("accessibility")) ? "accessibility" : "post_events",
        "Aksesibilitas",
      ));
      step1Btns.push(b);
    }
    if (listenMissing) {
      const b = el("button", { type: "button", "data-action": "guide-listen" }, "Buka Pemantauan Input");
      b.addEventListener("click", () => request("listen_events", "Pemantauan input"));
      step1Btns.push(b);
    }
    let step1Actions = null;
    if (step1Btns.length) {
      step1Actions = el("div", { class: "onb-macos-actions" });
      step1Actions.append(...step1Btns);
    }
    step1.append(
      el("strong", {}, "Langkah 1 — Aktifkan izin di Pengaturan Sistem"),
      el("p", {}, ready
        ? "Izin kontrol & pemantauan input sudah aktif. Anda tetap bisa membuka panel Jaringan lokal, Bluetooth, atau Papan klip di bawah."
        : "Klik tombol di bawah untuk membuka panel Privasi & Keamanan yang tepat lalu aktifkan Tetituts."),
      ...(step1Actions ? [step1Actions] : []),
    );

    const step2 = el("div", { class: "onb-step" });
    const revealBtn = el("button", { type: "button", "data-action": "reveal-app" }, "Tampilkan aplikasi di Finder");
    revealBtn.addEventListener("click", () => {
      message.textContent = "";
      call("app_reveal_location").then(
        (p) => { if (!dead) message.textContent = p ? `Lokasi aplikasi dibuka: ${p}` : "Lokasi aplikasi dibuka."; },
        fail,
      );
    });
    const relaunchBtn = el("button", { type: "button", "data-action": "relaunch-app" }, "Mulai ulang aplikasi");
    relaunchBtn.addEventListener("click", () => {
      message.textContent = "";
      call("app_relaunch").then(() => {}, fail);
    });
    const step2Actions = el("div", { class: "onb-macos-actions" });
    step2Actions.append(revealBtn, relaunchBtn);
    step2.append(
      el("strong", {}, "Langkah 2 — Terapkan perubahan & mulai ulang"),
      el("p", {}, "macOS menerapkan izin input baru setelah aplikasi dimulai ulang. Bila Tetituts tidak muncul di daftar izin, tampilkan di Finder lalu seret ke daftar."),
      step2Actions,
    );

    const help = el("details", { class: "onb-macos-help", "data-role": "macos-help" });
    if (helpOpen) help.setAttribute("open", "");
    help.append(
      el("summary", {}, "Centang sudah aktif tetapi tetap tidak berjalan?"),
      el("p", {}, "Jika aplikasi baru diperbarui atau dibangun ulang, macOS kadang menyimpan entri izin lama. Pilih Tetituts di daftar Pengaturan Sistem, klik ikon minus (−) untuk menghapus, klik \"Tampilkan aplikasi di Finder\" lalu tambahkan ulang dan klik \"Mulai ulang aplikasi\"."),
    );

    const steps = el("div", { class: "onb-macos-steps" });
    steps.append(step1, step2);
    guide.replaceChildren(title, desc, steps, help);
  }

  function btnTextFor(k, s) {
    if (isMac && SETTINGS_ONLY.has(k) && (isMissing(s) || s === "unknown")) {
      return "Buka Pengaturan";
    }
    return BTN[s];
  }

  function render() {
    if (dead) return;
    const act = doc.activeElement;
    const keepPerm = act && root.contains(act) ? act?.closest?.("[data-perm]")?.getAttribute?.("data-perm") : null;
    const keepAction = keepPerm ? act.getAttribute("data-action") : null;
    if (!perms || typeof perms !== "object") {
      summary.textContent = "Memuat status izin…";
      guide.hidden = true;
      guide.replaceChildren();
      list.replaceChildren();
      stopPoll();
      return;
    }
    renderMacGuide();
    let need = 0, unknown = 0, granted = 0;
    const rows = PERMS.map(([k, name, why]) => {
      const s = stateOf(k);
      const btnText = btnTextFor(k, s);
      if (isMissing(s)) need++;
      if (s === "unknown") unknown++;
      if (s === "granted") granted++;
      const li = el("li", { class: "onb-row", "data-perm": k });
      const info = el("div");
      info.append(
        el("strong", { "data-role": "name" }, name),
        el("p", { "data-role": "why" }, why),
      );
      li.append(info, el("span", { class: "onb-state", "data-state": s, "data-role": "state" }, LABEL[s]));
      if (btnText) {
        const b = el("button", {
          type: "button",
          "data-action": "request",
          "aria-label": `${btnText} ${name}`,
        }, btnText);
        b.addEventListener("click", () => request(k, name));
        li.append(b);
      }
      return li;
    });
    list.replaceChildren(...rows);
    if (keepPerm) {
      const again = list.querySelector(`[data-perm="${keepPerm}"]`)?.querySelector(`[data-action="${keepAction}"]`);
      if (again) again.focus();
    }
    const notes = [];
    if (need) notes.push(`${need} izin belum diberikan.`);
    if (unknown) notes.push(`Periksa status ${unknown} izin di pengaturan sistem.`);
    summary.textContent = notes.join(" ") || (granted ? `${granted} izin diberikan.` : "Sistem ini tidak memerlukan izin tersebut.");
    updatePoll();
  }

  recheckBtn.addEventListener("click", () => {
    message.textContent = "";
    refreshStatus(false);
  });

  const onFocus = () => {
    if (!isMac || dead || !anyMissing()) return;
    refreshStatus(true);
  };
  const onVis = () => {
    updatePoll();
    if (!doc.hidden) onFocus();
  };
  if (isMac) {
    globalThis.addEventListener?.("focus", onFocus);
    doc.addEventListener?.("visibilitychange", onVis);
  }
  let stopWatch = () => {};
  if (typeof globalThis.MutationObserver === "function") {
    const mo = new globalThis.MutationObserver(updatePoll);
    mo.observe(root, { attributes: true, attributeFilter: ["hidden"] });
    stopWatch = () => mo.disconnect();
  }

  root.replaceChildren(actions, summary, guide, message, list);
  perms = last_state = ctx.state?.get?.()?.os_permissions ?? null;
  render();

  return {
    update(state) {
      const sp = state?.os_permissions ?? null;
      last_state = sp;
      if (recheck_result && same(sp, recheck_base)) return; // state belum berubah: pertahankan hasil Periksa ulang
      recheck_result = null;
      if (same(sp, perms)) return;
      perms = sp;
      render();
    },
    unmount() {
      dead = true;
      stopPoll();
      stopWatch();
      if (isMac) {
        globalThis.removeEventListener?.("focus", onFocus);
        doc.removeEventListener?.("visibilitychange", onVis);
      }
      root.replaceChildren();
    },
  };
}

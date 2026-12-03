// Panel "onboarding": status izin OS, panduan macOS terarah, dan tombol minta izin. Semua lewat ctx.ipc.
import { localOs } from "../lib/support.js";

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
  const os = ctx.os ?? localOs();
  const isMac = os === "macos";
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
  const network = el("section", { class: "onb-network", "aria-labelledby": "onb-network-title", hidden: true });
  const networkTitle = el("h3", { id: "onb-network-title" });
  const networkDesc = el("p", { "data-role": "network-instruction" });
  const networkSettings = el("button", { type: "button", "data-action": "network-settings" }, "Buka pengaturan Jaringan Lokal");
  const networkDevices = el("button", { type: "button", "data-action": "network-devices" }, "Lihat perangkat di Koneksi");
  const networkActions = el("div", { class: "onb-macos-actions" });
  networkActions.append(networkSettings, networkDevices);
  const networkHelp = el("details", { class: "onb-macos-help" });
  networkHelp.append(
    el("summary", {}, "Tetituts belum muncul di daftar?"),
    el("p", {}, "Buka Tetituts di kedua komputer dan sambungkan keduanya ke Wi-Fi atau jaringan kabel yang sama. Di Koneksi, Anda juga bisa memasukkan alamat IP komputer tujuan lalu memilih Periksa koneksi. Jika macOS meminta akses jaringan lokal, pilih Izinkan."),
    el("p", {}, "Jika ada tombol + di pengaturan Jaringan Lokal, Anda juga bisa memilih Tetituts dari folder Aplikasi."),
  );
  let openedNetworkSettings = false;
  const networkMessage = el("p", { role: "status", "data-role": "network-message" });
  network.append(networkTitle, networkDesc, networkActions, networkMessage, networkHelp);
  networkSettings.addEventListener("click", async () => {
    try {
      await call("os_permissions_request", { which: "local_network" });
      if (dead) return;
      openedNetworkSettings = true;
      networkMessage.textContent = "";
      renderNetwork();
    } catch {
      if (!dead) networkMessage.textContent = "Buka Pengaturan Sistem → Privasi & Keamanan → Jaringan Lokal secara manual, lalu aktifkan Tetituts.";
    }
  });
  networkDevices.addEventListener("click", () => ctx.show("connect"));
  const otherTitle = el("div", { class: "onb-actions onb-other", hidden: true });
  otherTitle.append(el("h3", {}, "Izin lainnya"));
  const list = el("ul", { class: "onb-list", "data-role": "list" });
  const actions = el("div", { class: "onb-actions" });
  const recheckBtn = el("button", { type: "button", "data-action": "recheck" }, "Periksa ulang");
  actions.append(heading);
  if (isMac) {
    recheckBtn.textContent = "Periksa ulang izin lainnya";
    otherTitle.append(recheckBtn);
  } else {
    actions.append(recheckBtn);
  }

  function stateOf(k) {
    const v = perms?.[k];
    return Object.hasOwn(LABEL, v) ? v : "unknown";
  }

  const isMissing = (s) => s === "denied" || s === "not_determined";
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
        if (!same(perms, r)) {
          perms = r;
          render();
        }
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

    const help = el("details", { class: "onb-macos-help", "data-role": "macos-help" });
    if (helpOpen) help.setAttribute("open", "");
    help.append(
      el("summary", {}, "Mouse atau keyboard belum bisa dikendalikan?"),
      el("p", {}, "Di Pengaturan Sistem → Privasi & Keamanan, aktifkan Tetituts di Aksesibilitas dan Pemantauan Input. Jika Tetituts belum tercantum di salah satu daftar ini, gunakan tombol + untuk menambahkannya dari folder Aplikasi."),
      el("p", {}, "Jika kontrol masih belum bekerja setelah izin input diubah, mulai ulang Tetituts."),
    );
    const inputActions = el("div", { class: "onb-macos-actions" });
    if (accMissing) {
      const b = el("button", { type: "button", "data-action": "guide-accessibility" }, "Buka Aksesibilitas");
      b.addEventListener("click", () => request(isMissing(stateOf("accessibility")) ? "accessibility" : "post_events", "Aksesibilitas"));
      inputActions.append(b);
    }
    if (listenMissing) {
      const b = el("button", { type: "button", "data-action": "guide-listen" }, "Buka Pemantauan Input");
      b.addEventListener("click", () => request("listen_events", "Pemantauan input"));
      inputActions.append(b);
    }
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
    const helpActions = el("div", { class: "onb-macos-actions" });
    helpActions.append(revealBtn, relaunchBtn);
    help.append(helpActions);
    guide.replaceChildren();
    if (accMissing || listenMissing) guide.append(el("h3", {}, "Aktifkan izin untuk mouse dan keyboard"), inputActions);
    guide.append(help);
  }

  let lanVisible = false;
  function renderNetwork() {
    const status = stateOf("local_network");
    network.hidden = !isMac || !perms || status === "not_applicable";
    if (network.hidden) return;
    const detected = lanVisible && status !== "denied";
    const ready = detected || status === "granted";
    if (detected) networkTitle.textContent = "Perangkat ditemukan di jaringan lokal";
    else if (ready) networkTitle.textContent = "Akses jaringan lokal diizinkan";
    else networkTitle.textContent = "Hubungkan lewat jaringan lokal";
    if (ready) networkDesc.textContent = "Buka Koneksi untuk melihat komputer yang tersedia dan memilih perangkat tujuan.";
    else if (openedNetworkSettings) networkDesc.textContent = "Di Privasi & Keamanan → Jaringan Lokal, aktifkan Tetituts. Kemudian pilih Lihat perangkat di Koneksi untuk menemukan komputer tujuan.";
    else networkDesc.textContent = "Di pengaturan Jaringan Lokal, aktifkan sakelar Tetituts. Jika sudah aktif, pilih Lihat perangkat di Koneksi.";
    networkSettings.hidden = ready;
    networkHelp.hidden = ready;
    networkMessage.hidden = ready;
    const nextIsDevices = ready || openedNetworkSettings;
    (nextIsDevices ? networkDevices : networkSettings).setAttribute("data-primary", "");
    (nextIsDevices ? networkSettings : networkDevices).removeAttribute("data-primary");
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
    const inGuide = act && guide.contains(act);
    const guideAction = inGuide ? act.getAttribute("data-action") : null;
    const keepPerm = act && root.contains(act) ? act?.closest?.("[data-perm]")?.getAttribute?.("data-perm") : null;
    const keepAction = keepPerm ? act.getAttribute("data-action") : null;
    if (!perms || typeof perms !== "object") {
      summary.textContent = "Memuat status izin…";
      guide.hidden = true;
      network.hidden = true;
      otherTitle.hidden = true;
      summary.hidden = false;
      guide.replaceChildren();
      list.replaceChildren();
      stopPoll();
      return;
    }
    renderMacGuide();
    renderNetwork();
    otherTitle.hidden = !isMac;
    summary.hidden = isMac;

    let need = 0, unknown = 0, granted = 0;
    const rows = PERMS.filter(([k]) => network.hidden || k !== "local_network").map(([k, name, why]) => {
      const s = stateOf(k);
      const portal = os === "linux" && (k === "post_events" || k === "listen_events") && s === "not_determined";
      const btnText = portal ? null : btnTextFor(k, s);
      if (!portal && isMissing(s)) need++;
      if (s === "unknown") unknown++;
      if (s === "granted") granted++;
      const li = el("li", { class: "onb-row", "data-perm": k });
      const info = el("div");
      info.append(
        el("strong", { "data-role": "name" }, name),
        el("p", { "data-role": "why" }, portal ? "Wayland akan meminta persetujuan saat sesi kendali dimulai." : isMac && k === "bluetooth" ? "Opsional untuk koneksi Bluetooth." : why),
      );
      li.append(info, el("span", { class: "onb-state", "data-state": s, "data-role": "state" }, portal ? "Saat sesi dimulai" : LABEL[s]));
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
      (again ?? recheckBtn).focus?.();
    } else if (inGuide) {
      const again = guideAction ? guide.querySelector(`[data-action="${guideAction}"]`) : guide.querySelector("summary");
      (again ?? guide.querySelector('[data-action="guide-accessibility"]') ?? guide.querySelector('[data-action="guide-listen"]') ?? guide.querySelector("summary"))?.focus?.();
    }
    const notes = [];
    if (need) notes.push(`${need} izin belum diberikan.`);
    if (unknown) notes.push(`Periksa status ${unknown} izin di pengaturan sistem.`);
    const sessionPermission = os === "linux" && ["listen_events", "post_events"].some(k => stateOf(k) === "not_determined");
    summary.textContent = notes.join(" ") || (sessionPermission ? "Izin input diminta saat sesi kendali dimulai." : granted ? `${granted} izin diberikan.` : "Sistem ini tidak memerlukan izin tersebut.");
    updatePoll();
  }

  recheckBtn.addEventListener("click", () => {
    message.textContent = "";
    refreshStatus(false);
  });

  const onFocus = () => {
    if (!isMac || dead || root.hidden || !perms) return;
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

  root.replaceChildren(actions, summary, ...(isMac ? [network, otherTitle, guide] : []), message, list);
  function hasLanDevice(state) {
    return !!state?.candidates?.some((c) => c.source === "lan")
      || !!state?.peers?.some((p) => p.online && p.route?.kind === "lan");
  }
  const initial = ctx.state?.get?.();
  lanVisible = hasLanDevice(initial);
  perms = last_state = initial?.os_permissions ?? null;
  render();

  return {
    update(state) {
      const detected = hasLanDevice(state);
      if (lanVisible !== detected) {
        lanVisible = detected;
        renderNetwork();
      }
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

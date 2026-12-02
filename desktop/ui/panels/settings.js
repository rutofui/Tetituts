import { KEY_LABELS, modifierLabels } from "../lib/keyboard.js";
import { EVENTS } from "../lib/ipc.js";
import { supportFor, localOs, STATUS_NOT_IN_BUILD } from "./connect.js";

const MAX_NAME_BYTES = 63; // proto::MAX_NAME_BYTES
const MODS = ["ctrl", "alt", "shift", "meta"];
const EXPERIMENTAL = [
  ["drag_native", "Seret berkas antarperangkat"],
  ["ble", "Bluetooth"],
  ["wayland", "Wayland"],
];

/** Port `Chord::is_valid` + aturan desktop (cmd_settings::validate_for): key dikenal dan minimal
 *  satu dari Ctrl, Alt/Option, atau Meta aktif. Shift saja ditolak karena akan memakan ketikan
 *  huruf besar dan simbol di perangkat yang sedang dikendalikan. */
export function chordValid(chord) {
  return !!chord && KEY_LABELS.has(chord.key) && ["ctrl", "alt", "meta"].some((m) => chord[m] === true);
}

const utf8Len = (s) => new TextEncoder().encode(s).length;

/** Validasi Settings (port boleh berupa string dari kontrol). -> { ok, errors: { <bidang>: pesan } } */
export function validateSettings(s) {
  const errors = {};
  const rawName = typeof s?.name === "string" ? s.name : "";
  const name = rawName.trim();
  if (!name) errors.name = "Nama perangkat tidak boleh kosong.";
  else if (/[\x00-\x1f\x7f]/.test(rawName)) errors.name = "Nama tidak boleh mengandung karakter kontrol.";
  else if (utf8Len(name) > MAX_NAME_BYTES) errors.name = `Nama terlalu panjang (maksimal ${MAX_NAME_BYTES} byte).`;
  const raw = typeof s?.port === "string" ? s.port.trim() : s?.port;
  const port = typeof raw === "string" ? (/^\d+$/.test(raw) ? Number(raw) : NaN) : raw;
  if (!Number.isInteger(port) || port < 1 || port > 65535) errors.port = "Port harus bilangan bulat 1 sampai 65535.";
  if (!chordValid(s?.chord)) {
    errors.chord = KEY_LABELS.has(s?.chord?.key) && s?.chord?.shift
      ? "Tambahkan Ctrl, Alt/Option, atau Cmd/Win. Shift saja akan mengganggu ketikan huruf besar."
      : "Pilih Ctrl, Alt/Option, atau Cmd/Win, ditambah satu tombol utama.";
  }
  return { ok: Object.keys(errors).length === 0, errors };
}

const errText = (e) => e?.message ?? String(e);
const AUTO_UPDATE_KEY = "tetituts.autoUpdate";

export function mount(root, ctx) {
  const doc = root.ownerDocument;
  const el = (tag, attrs = {}, text) => {
    const n = doc.createElement(tag);
    for (const [k, v] of Object.entries(attrs)) n.setAttribute(k, v);
    if (text !== undefined) n.textContent = text;
    return n;
  };
  const cleanups = [];
  const on = (node, ev, fn) => { node.addEventListener(ev, fn); cleanups.push(() => node.removeEventListener(ev, fn)); };

  let alive = true;
  let latest = null; // Settings terbaru dari backend (settings_get / state.settings); dasar collect()
  const touched = new Set(); // nama kontrol yang disunting pengguna; tidak ditimpa refill
  let saving = false;
  let picking = false;
  let installing = false;
  let support = ctx.state?.get?.()?.support;

  // ---- DOM ----
  const form = el("div", { class: "settings-form" });
  const group = (title) => {
    const section = el("section");
    section.append(el("h3", {}, title));
    form.append(section);
    return section;
  };
  const errs = {};
  const controls = {};
  const supports = {};
  const row = (section, key, label, control, withSupport, forId) => {
    const r = el("div", { class: "settings-row" });
    const l = el("label", forId ? { for: forId } : {}, label);
    r.append(l, control);
    if (withSupport) { supports[key] = el("span", { class: "settings-support", "data-support": key }); r.append(supports[key]); }
    errs[key] = el("span", { class: "settings-error", "data-error": key, role: "alert" });
    r.append(errs[key]);
    section.append(r);
  };
  const input = (field, type, id = `settings-${field}`) => (controls[field] = el("input", { type, "data-field": field, id }));
  const checkbox = (field, id) => input(field, "checkbox", id);
  const line = (section, key, label, type, withSupport) => row(section, key, label, input(key, type), withSupport, `settings-${key}`);

  const device = group("Komputer ini");
  line(device, "name", "Nama perangkat", "text");
  line(device, "port", "Port koneksi", "number");
  const portNote = el("p", { class: "settings-hint", "data-role": "port-note", id: "settings-port-note" },
    "Setelah port diganti, perangkat lain perlu menyambung ulang ke port baru.");
  portNote.hidden = true;
  device.append(portNote);
  controls.port.setAttribute("min", "1");
  controls.port.setAttribute("max", "65535");
  line(device, "listening", "Terima koneksi masuk", "checkbox");
  line(device, "autostart", "Buka Tetituts saat masuk", "checkbox");

  const control = group("Mouse dan keyboard");
  line(control, "controller", "Kendalikan perangkat lain", "checkbox", true);
  const os = ctx.os ?? localOs();
  const modLabels = modifierLabels(os);
  const chordBox = el("span", { class: "settings-chord", role: "group", "aria-label": "Pintasan kembali ke komputer ini" });
  for (const m of MODS) {
    const lab = el("label");
    const cb = (controls[`chord_${m}`] = el("input", { type: "checkbox", "data-field": `chord_${m}`, id: `settings-chord_${m}` }));
    lab.append(cb, el("span", {}, modLabels[m]));
    chordBox.append(lab);
  }
  controls.chord_key = el("select", { "data-field": "chord_key", id: "settings-chord_key", "aria-label": "Tombol utama pintasan kembali" });
  for (const [value, label] of KEY_LABELS) controls.chord_key.append(el("option", { value }, label));
  chordBox.append(controls.chord_key);
  row(control, "chord", "Pintasan kembali ke komputer ini", chordBox, false, "settings-chord_key");

  const files = group("Berkas masuk");
  const dirVal = el("output", { class: "settings-dir", "data-field": "receive_dir", id: "settings-receive_dir" });
  const pick = el("button", { type: "button", "data-action": "pick-dir" }, "Pilih folder");
  const dirBox = el("span", { class: "settings-folder" });
  dirBox.append(dirVal, pick);
  row(files, "receive_dir", "Folder tujuan", dirBox, false, "settings-receive_dir");
  line(files, "auto_accept_files", "Terima berkas otomatis", "checkbox", true);

  const experiments = group("Fitur eksperimental");
  experiments.append(el("p", { class: "settings-hint", "data-role": "experimental_restart" }, "Setelah menyimpan, mulai ulang aplikasi untuk menerapkan perubahan ini."));
  for (const [k, label] of EXPERIMENTAL) row(experiments, k, label, checkbox(`exp_${k}`, `settings-experimental-${k}`), true, `settings-experimental-${k}`);

  const updates = group("Pembaruan aplikasi");
  updates.setAttribute("data-app-updates", "");
  updates.setAttribute("tabindex", "-1");
  updates.setAttribute("aria-label", "Pembaruan aplikasi");
  updates.hidden = true;
  const appVersion = el("p", { class: "settings-hint", "data-role": "app-version" });
  const autoUpdate = el("input", { type: "checkbox", id: "settings-auto-update", disabled: "" });
  const autoUpdateRow = el("div", { class: "settings-row" });
  autoUpdateRow.append(el("label", { for: "settings-auto-update" }, "Pasang pembaruan otomatis saat aplikasi dibuka"), autoUpdate);
  const updateButton = el("button", { type: "button", "data-action": "app-update" }, "Periksa pembaruan");
  const updateStatus = el("p", { class: "settings-update-status", "data-role": "app-update-status", role: "status" });
  const progress = el("progress", { max: "100", "aria-label": "Progres unduhan pembaruan" });
  const percent = el("span", { "aria-hidden": "true" });
  const updateProgress = el("div", { class: "settings-update-progress" });
  updateProgress.hidden = true;
  updateProgress.append(progress, percent);
  updates.append(appVersion, autoUpdateRow, updateButton, updateStatus, updateProgress);

  const formErr = el("div", { class: "settings-error", "data-error": "form", role: "alert" });
  const dirtyNote = el("span", { class: "settings-hint", "data-role": "dirty-note", id: "settings-dirty-note" }, "Ada perubahan yang belum disimpan.");
  dirtyNote.hidden = true;
  const save = el("button", { type: "button", "data-action": "save" }, "Simpan");
  const footer = el("div", { class: "settings-footer" });
  footer.append(formErr, dirtyNote, save);
  form.append(footer);
  root.replaceChildren(el("h2", {}, "Pengaturan"), form);

  // ---- model <-> kontrol ----
  let draftDir = ""; // path + label terpilih
  let draftDirLabel = "";
  // Nilai tersimpan satu kontrol, dalam bentuk yang sama dengan draftValue().
  function savedValue(field, src = latest) {
    const s = src ?? {};
    if (field === "receive_dir") return s.receive_dir ?? "";
    if (field === "name") return s.name ?? "";
    if (field === "port") return String(s.port ?? "");
    if (field === "chord_key") return s.chord?.key ?? "";
    if (field.startsWith("chord_")) return !!s.chord?.[field.slice(6)];
    if (field.startsWith("exp_")) return !!s.experimental?.[field.slice(4)];
    return !!s[field];
  }
  // Nilai yang dikonfirmasi Simpan, per kontrol (bentuk savedValue). Nilai ini menjadi dasar
  // pembanding dan isi formulir sampai snapshot dengan `settings_rev` LEBIH TINGGI dari revisi
  // saat Simpan dikirim tiba: snapshot yang sudah mengantre sebelum engine menerapkan Simpan
  // membawa revisi lama dan tidak boleh membuat suntingan terbaru tampak tersimpan. Snapshot
  // berevisi lebih tinggi memuat hasil Simpan atau perubahan luar yang lebih baru (W-1).
  // Engine lama tanpa settings_rev: dilepas pada snapshot pertama sesudah Simpan.
  const pinned = new Map();
  let latestRev = null; // settings_rev snapshot terakhir (null bila engine tidak mengirimnya)
  // Revisi yang harus dicapai snapshot agar `pinned` dilepas: revisi efektif dari balasan
  // settings_set (`>=`), atau bila engine tidak mengirimnya, revisi terakhir saat Simpan
  // dikirim (`>`).
  let pinnedRev = null;
  let pinnedExact = false;
  const baseValue = (f) => (pinned.has(f) ? pinned.get(f) : savedValue(f));
  /** Pengaturan tersimpan menurut panel: snapshot terakhir + nilai yang dikonfirmasi Simpan. */
  function effective() {
    const out = { ...latest, chord: { ...(latest?.chord ?? {}) }, experimental: { ...(latest?.experimental ?? {}) } };
    for (const [f, v] of pinned) {
      if (f === "port") out.port = Number(v);
      else if (f === "chord_key") out.chord.key = v;
      else if (f.startsWith("chord_")) out.chord[f.slice(6)] = v;
      else if (f.startsWith("exp_")) out.experimental[f.slice(4)] = v;
      else out[f] = v;
    }
    return out;
  }
  // Bentuk yang akan disimpan: teks dipangkas, port sebagai angka ("024832" sama dengan 24832).
  const norm = (field, v) => {
    if (typeof v !== "string" || field === "receive_dir") return v;
    const t = v.trim();
    return field === "port" && /^\d+$/.test(t) ? String(Number(t)) : t;
  };
  const same = (f) => norm(f, draftValue(f)) === norm(f, baseValue(f));
  /** Ada suntingan yang nilainya berbeda dari yang tersimpan (bukan sekadar pernah disentuh).
   *  Sebelum pengaturan termuat, setiap suntingan dianggap perubahan yang tertunda. */
  const hasChanges = () => (latest ? [...touched].some((f) => !same(f)) : touched.size > 0);
  const syncDirty = () => {
    const dirty = hasChanges();
    if (dirty) {
      save.setAttribute("data-dirty", "true");
      save.setAttribute("aria-describedby", "settings-dirty-note");
    } else {
      save.removeAttribute("data-dirty");
      save.removeAttribute("aria-describedby");
    }
    dirtyNote.hidden = !dirty;
    const portChanged = touched.has("port") && !!latest && !same("port");
    portNote.hidden = !portChanged;
    if (portChanged) controls.port.setAttribute("aria-describedby", "settings-port-note");
    else controls.port.removeAttribute("aria-describedby");
  };
  const mine = (f) => !touched.has(f);
  /** Isi ulang kontrol yang belum disunting dari `latest`. */
  function fill() {
    if (!latest) return;
    const s = effective();
    if (mine("name")) controls.name.value = s.name ?? "";
    if (mine("port")) controls.port.value = String(s.port ?? "");
    if (mine("listening")) controls.listening.checked = !!s.listening;
    if (mine("controller")) controls.controller.checked = !!s.controller;
    if (mine("receive_dir")) { draftDir = s.receive_dir ?? ""; draftDirLabel = ""; showDir(); }
    for (const m of MODS) if (mine(`chord_${m}`)) controls[`chord_${m}`].checked = !!s.chord?.[m];
    if (mine("chord_key")) controls.chord_key.value = s.chord?.key ?? "";
    if (mine("auto_accept_files")) controls.auto_accept_files.checked = !!s.auto_accept_files;
    if (mine("autostart")) controls.autostart.checked = !!s.autostart;
    for (const [k] of EXPERIMENTAL) if (mine(`exp_${k}`)) controls[`exp_${k}`].checked = !!s.experimental?.[k];
  }
  function showDir() { dirVal.textContent = draftDirLabel ? `${draftDirLabel} (${draftDir})` : draftDir; }

  function draftValue(field) {
    if (field === "receive_dir") return draftDir;
    const control = controls[field];
    return control.getAttribute("type") === "checkbox" ? control.checked : control.value;
  }

  /** Objek Settings LENGKAP: dasar `latest`, hanya bidang `touched` ditimpa dari kontrol. */
  function collect() {
    const eff = effective();
    const out = { ...eff, experimental: { ...(eff.experimental ?? {}) } };
    const chord = { ...(eff.chord ?? {}) };
    if (touched.has("name")) out.name = controls.name.value.trim();
    if (touched.has("port")) out.port = controls.port.value;
    for (const f of ["listening", "controller", "auto_accept_files", "autostart"]) if (touched.has(f)) out[f] = !!controls[f].checked;
    if (touched.has("receive_dir")) out.receive_dir = draftDir;
    for (const m of MODS) if (touched.has(`chord_${m}`)) chord[m] = !!controls[`chord_${m}`].checked;
    if (touched.has("chord_key")) chord.key = controls.chord_key.value.trim();
    out.chord = chord;
    for (const [k] of EXPERIMENTAL) if (touched.has(`exp_${k}`)) out.experimental[k] = !!controls[`exp_${k}`].checked;
    return out;
  }

  function showSupport() {
    const os = ctx.os ?? localOs();
    const labels = {
      controller: supportFor(support, { os, role: "controller", feature: "capture" }),
      auto_accept_files: supportFor(support, { os, feature: "file_transfer" }),
      drag_native: supportFor(support, { os, feature: "drag_native" }),
      ble: supportFor(support, { os, route: "ble" }),
      wayland: supportFor(support, { os: "linux_wayland" }),
    };
    for (const [k, node] of Object.entries(supports)) {
      node.textContent = labels[k] ?? "";
      node.hidden = !labels[k];
    }
    if (installing) return;
    // sakelar tanpa efek di build ini dinonaktifkan. drag_native belum punya kode sama
    // sekali; ble hanya ada bila desktop dikompilasi dengan fitur `ble`.
    const inert = {
      drag_native: true,
      ble: (support ?? []).some((c) => c.route === "ble" && c.status === STATUS_NOT_IN_BUILD),
    };
    for (const [k, off] of Object.entries(inert)) {
      const c = controls[`exp_${k}`];
      if (off) { c.setAttribute("disabled", ""); c.setAttribute("aria-disabled", "true"); }
      else { c.removeAttribute("disabled"); c.removeAttribute("aria-disabled"); }
    }
  }

  const clearErrors = () => { for (const n of Object.values(errs)) n.textContent = ""; formErr.textContent = ""; };

  // ---- aksi ----
  async function doSave() {
    if (saving || installing) return;
    clearErrors();
    if (!latest) { formErr.textContent = "Tunggu sampai pengaturan selesai dimuat."; return; }
    const base = latest; // R-1: update(state) selama invoke lebih baru dari s
    const sentFields = new Set(touched);
    const sendRev = latestRev;
    const s = collect();
    const v = validateSettings(s);
    if (!v.ok) {
      for (const [k, msg] of Object.entries(v.errors)) errs[k].textContent = msg;
      return;
    }
    s.port = Number(String(s.port).trim());
    saving = true;
    save.setAttribute("disabled", "");
    try {
      const res = await ctx.ipc.invoke("settings_set", { settings: s });
      if (!alive) return;
      if (latest === base) latest = s;
      // Bidang yang dikirim: nilai yang dikonfirmasi menjadi dasar sampai snapshot memuatnya.
      // Bidang lain tetap mengikuti snapshot (R-1).
      for (const f of sentFields) pinned.set(f, savedValue(f, s));
      if (Number.isFinite(res?.settings_rev)) { pinnedRev = res.settings_rev; pinnedExact = true; }
      else { pinnedRev = sendRev; pinnedExact = false; }
      // Lepas suntingan yang sama dengan dasar itu; suntingan selama IPC yang berbeda tetap.
      for (const field of [...touched]) if (draftValue(field) === baseValue(field)) touched.delete(field);
      syncDirty();
      fill();
      ctx.notify(hasChanges() ? "Pengaturan disimpan. Perubahan terbaru masih perlu disimpan." : "Pengaturan disimpan");
    } catch (e) {
      if (alive) formErr.textContent = `Gagal menyimpan: ${errText(e)}`;
    } finally {
      saving = false;
      save.removeAttribute("disabled");
    }
  }

  async function doPick() {
    if (picking || installing) return;
    picking = true;
    clearErrors();
    let r;
    try {
      r = await ctx.ipc.invoke("pick_receive_dir");
    } catch (e) {
      if (alive) formErr.textContent = `Gagal memilih folder: ${errText(e)}`;
      return;
    } finally {
      picking = false;
    }
    if (!alive || !r || typeof r.path !== "string" || !r.path) return; // batal = tidak berubah
    draftDir = r.path;
    draftDirLabel = r.label ?? "";
    showDir();
    // Sama dengan kontrol lain: memilih kembali folder tersimpan bukan suntingan.
    touched.add("receive_dir");
    if (!saving && latest && same("receive_dir")) touched.delete("receive_dir");
    syncDirty();
  }

  let availableVersion = null;
  let checkingOrInstalling = false;
  let updateNotice = 0;
  const announceUpdate = (message) => {
    if (root.hidden) {
      updateNotice = ctx.notify?.(message, {
        panel: "settings", label: "Lihat pembaruan", update: true, ifIdle: true,
      });
    }
  };

  const stopProgress = ctx.ipc.listen?.(EVENTS.app_update_progress, (event) => {
    if (!alive || !installing || updateProgress.hidden) return;
    if (event?.phase === "installing") {
      updateStatus.textContent = `Memasang versi ${availableVersion}…`;
      updateProgress.hidden = true;
      return;
    }
    const { downloaded, total } = event ?? {};
    if (Number.isFinite(total) && total > 0 && Number.isFinite(downloaded) && downloaded >= 0) {
      const value = Math.min(100, Math.floor(downloaded / total * 100));
      progress.setAttribute("value", String(value));
      percent.textContent = `${value}%`;
    }
  });
  if (stopProgress) cleanups.push(stopProgress);

  async function doUpdate(onLaunch = false) {
    if (checkingOrInstalling) return;
    checkingOrInstalling = true;
    let restarting = false;
    let locked = [];
    updateButton.setAttribute("aria-disabled", "true");
    try {
      if (!availableVersion) {
        updateStatus.textContent = "Memeriksa pembaruan…";
        availableVersion = await ctx.ipc.invoke("app_update_check");
        if (!alive) return;
        updateStatus.textContent = availableVersion
          ? `Versi ${availableVersion} tersedia. Tetituts akan dimulai ulang setelah pemasangan.`
          : "Tetituts sudah menggunakan versi terbaru.";
        ctx.update_available?.(availableVersion);
        if (!availableVersion || !onLaunch || !autoUpdate.checked) {
          if (availableVersion && onLaunch) announceUpdate(`Pembaruan Tetituts ${availableVersion} tersedia.`);
          return;
        }
      }
      if (picking || saving || hasChanges()) {
        updateStatus.textContent = picking
          ? "Selesaikan pemilihan folder sebelum memasang pembaruan."
          : "Simpan perubahan pengaturan sebelum memasang pembaruan.";
        if (onLaunch) announceUpdate(`Pembaruan Tetituts ${availableVersion} tersedia.`);
        return;
      }
      installing = true;
      // Pembaruan bisa memulai ulang aplikasi begitu unduhan selesai.
      locked = [...Object.values(controls), pick, save].filter((node) => !node.hasAttribute("disabled"));
      for (const node of locked) node.setAttribute("disabled", "");
      ctx.dismiss_notice?.(updateNotice);
      updateStatus.textContent = `Mengunduh versi ${availableVersion}…`;
      progress.removeAttribute("value");
      percent.textContent = "";
      updateProgress.hidden = false;
      await ctx.ipc.invoke("app_update_install", { version: availableVersion });
      restarting = true;
      if (!alive) return;
      ctx.update_available?.(null);
      updateStatus.textContent = "Memulai ulang Tetituts…";
    } catch (e) {
      if (!alive) return;
      if (e?.code === "versi_berubah") {
        availableVersion = null;
        ctx.update_available?.(null);
      }
      if (!onLaunch || autoUpdate.checked || installing) {
        const message = e?.code === "sesi_aktif"
          ? errText(e)
          : `${installing ? "Gagal memasang" : "Gagal memeriksa"} pembaruan. ${errText(e)}`;
        updateStatus.textContent = message;
        if (onLaunch && installing) announceUpdate(message);
      } else {
        updateStatus.textContent = "";
      }
    } finally {
      updateProgress.hidden = true;
      updateButton.textContent = restarting
        ? "Memulai ulang…"
        : availableVersion ? `Pasang versi ${availableVersion}` : "Periksa pembaruan";
      if (!restarting) {
        checkingOrInstalling = false;
        installing = false;
        for (const node of locked) node.removeAttribute("disabled");
        if (locked.length) showSupport();
        updateButton.removeAttribute("aria-disabled");
      }
    }
  }

  for (const [f, c] of Object.entries(controls)) {
    // Suntingan yang kembali ke nilai tersimpan dilepas agar pembaruan dari luar tetap diikuti.
    // Selama penyimpanan berjalan bidang tetap ditandai (R-2: suntingan tidak boleh hilang).
    // Dilepas hanya bila teks mentahnya persis sama: nilai yang dipangkas (indikator dan
    // payload) tidak boleh membuat fill() menulis ulang kontrol saat pengguna masih mengetik
    // (mis. spasi di antara kata).
    const mark = () => {
      touched.add(f);
      if (!saving && latest && draftValue(f) === baseValue(f)) touched.delete(f);
      syncDirty();
    };
    on(c, "input", mark);
    on(c, "change", mark);
  }
  const onEnter = (e) => { if (e.key === "Enter") { e.preventDefault?.(); void doSave(); } };
  on(controls.name, "keydown", onEnter);
  on(controls.port, "keydown", onEnter);
  on(save, "click", () => { void doSave(); });
  on(pick, "click", () => { void doPick(); });
  on(updateButton, "click", () => { void doUpdate(); });
  on(autoUpdate, "change", () => {
    try {
      doc.defaultView.localStorage.setItem(AUTO_UPDATE_KEY, String(autoUpdate.checked));
    } catch {
      autoUpdate.checked = !autoUpdate.checked;
      ctx.notify("Gagal menyimpan opsi pembaruan otomatis.");
    }
  });
  ctx.ipc.invoke("app_update_info").then(async (info) => {
    if (info.enabled) await stopProgress?.ready;
    if (!alive) return;
    updates.hidden = false;
    appVersion.textContent = `Versi terpasang ${info.version}`;
    updateButton.hidden = !info.enabled;
    if (!info.enabled) {
      updateStatus.textContent = info.reason || "Pembaruan tidak tersedia untuk build ini.";
      return;
    }
    try {
      autoUpdate.checked = doc.defaultView.localStorage.getItem(AUTO_UPDATE_KEY) === "true";
      autoUpdate.removeAttribute("disabled");
    } catch {
      updateStatus.textContent = "Opsi pembaruan otomatis tidak dapat dimuat.";
    }
    void doUpdate(true);
  }).catch(() => {});

  // ---- muat awal: settings_get, cadangan state.settings ----
  showSupport();
  (async () => {
    let s;
    try { s = await ctx.ipc.invoke("settings_get"); } catch (e) {
      s = ctx.state?.get?.()?.settings;
      if (!s && alive) formErr.textContent = `Gagal memuat pengaturan: ${errText(e)}`;
    }
    if (alive && s && !latest) { latest = s; fill(); syncDirty(); }
  })();

  return {
    update(state) {
      support = state?.support;
      showSupport();
      // Pengaturan berubah dari luar panel: ikuti, kecuali kontrol yang sedang disunting.
      if (state?.settings) {
        latest = state.settings;
        const rev = Number.isFinite(state.settings_rev) ? state.settings_rev : null;
        if (rev !== null) latestRev = Math.max(latestRev ?? 0, rev);
        // Nilai hasil Simpan digantikan snapshot yang lebih baru dari Simpan itu.
        const reached = rev === null || pinnedRev === null || (pinnedExact ? rev >= pinnedRev : rev > pinnedRev);
        if (!saving && pinned.size && reached) pinned.clear();
        fill();
        syncDirty();
      }
    },
    unmount() {
      alive = false;
      for (const fn of cleanups.splice(0)) fn();
      root.replaceChildren();
    },
  };
}

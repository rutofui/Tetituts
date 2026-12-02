const TRANSFER_EVENT = "tetituts://transfer";

// Kode `why` dari src/transfer_mgr.rs (reject_text, cancel_text, dan literal Failed{why}).
const WHY = {
  relay_broken: "sambungan lewat pengendali terputus. Transfer tidak bisa dilanjutkan. Kirim ulang berkasnya",
  peer_gone: "koneksi ke perangkat terputus",
  peer_cancelled: "dibatalkan oleh perangkat lain",
  peer_revoked: "izin atau kepercayaan dicabut oleh perangkat lain",
  revoked: "izin atau kepercayaan dicabut",
  peer_timeout: "perangkat lain tidak merespons",
  peer_error: "galat di perangkat lain",
  peer_unavailable: "perangkat tidak tersedia",
  verify_failed: "verifikasi isi berkas gagal",
  source_changed: "berkas sumber berubah selama transfer",
  manifest_changed: "daftar berkas berubah saat transfer dilanjutkan",
  nothing_to_send: "tidak ada berkas untuk dikirim",
  file_too_large: "berkas terlalu besar",
  expired: "tawaran kedaluwarsa",
  no_answer: "tawaran tidak dijawab",
  declined: "tawaran ditolak",
  no_permission: "pengiriman berkas belum diizinkan",
  busy: "perangkat tujuan sedang sibuk",
  no_space: "ruang disk tidak cukup",
  invalid_manifest: "daftar berkas tidak valid",
  unsupported: "tidak didukung perangkat tujuan",
  bad_resume: "transfer tidak dapat dilanjutkan",
  io: "galat baca/tulis berkas",
};
// Kode tak dikenal tidak ditampilkan mentah (KEWAJIBAN WS-31: why selalu kode dari tabel ini).
const whyText = (w) => (typeof w === "string" && Object.hasOwn(WHY, w) ? WHY[w] : "alasan tidak dikenal");

const STALL_MS = 3000; // tanpa kemajuan selama ini: laju tidak ditampilkan
const needsAnswer = (t) => t.direction === "receive" && t.state?.type === "offered";
const needsAction = (t) => needsAnswer(t) || t.state?.type === "conflict";

function fmtBytes(n) {
  if (!Number.isFinite(n) || n < 0) return "0 B";
  const u = ["B", "KB", "MB", "GB", "TB"];
  let i = 0;
  let v = n;
  while (v >= 1024 && i < u.length - 1) { v /= 1024; i++; }
  return `${i === 0 ? v : v.toFixed(1)} ${u[i]}`;
}

function errText(e) {
  return (e && typeof e.message === "string" && e.message) || "Terjadi galat.";
}

// Nama baru dari pengguna: tanpa pemisah path dan bukan "." / "..".
function badName(name) {
  return !name || name === "." || name === ".." || /[\\/\0]/.test(name);
}

export function mount(root, ctx) {
  const doc = root.ownerDocument;
  let state = null;
  let selected = null; // id zona drop terpilih
  let files = [];
  let sending = false;
  let picking = false;
  let dropMsg = "";
  const rates = new Map(); // offer -> { done, t, rate }
  const cancelling = new Set(); // offer yang permintaan batalnya sudah dikirim
  const resolving = new Set(); // offer yang transfer_resolve-nya sedang menunggu jawaban backend
  const choices = new Map(); // offer -> Map(entry -> action)
  const drafts = new Map(); // offer -> Map(entry -> teks input nama)
  const notes = new Map(); // offer -> pesan galat/info lokal
  const seenStatus = new Map(); // offer -> teks status terakhir (untuk pengumuman)
  const cards = new Map(); // offer -> { li, sig, prog, line }: kartu dipakai ulang selama tanda tangannya sama
  const sigs = { zones: null, clip: null };
  let stallTimer = null;
  let dead = false; // N3-1: IPC yang selesai setelah unmount tidak boleh memasang panel/timer lagi
  let clipMsg = "";

  function h(tag, attrs, ...kids) {
    const el = doc.createElement(tag);
    for (const [k, v] of Object.entries(attrs ?? {})) if (v !== null && v !== undefined && v !== false) el.setAttribute(k, v === true ? "" : v);
    for (const k of kids) {
      if (k === null || k === undefined || k === false) continue;
      if (typeof k === "string") { const s = doc.createElement("span"); s.textContent = k; el.appendChild(s); } else el.appendChild(k);
    }
    return el;
  }
  function text(tag, attrs, t) { const el = h(tag, attrs); el.textContent = t; return el; }
  function btn(label, onClick, attrs) {
    const b = text("button", { type: "button", ...(attrs ?? {}) }, label);
    b.addEventListener("click", onClick);
    return b;
  }
  // setText: idempoten (render tiap snapshot), NBSP penanda di akhir diabaikan. shout: pengumuman
  // tindakan pengguna (dipanggil sebelum render); teks yang sama dengan sebelumnya diberi/dilepas
  // NBSP di akhir supaya wilayah aria-live tetap berubah dan diumumkan ulang.
  const setText = (el, t) => { if (el.textContent.replace(/\u00a0$/, "") !== t) el.textContent = t; };
  const shout = (el, t) => { el.textContent = el.textContent === t ? `${t}\u00a0` : t; };
  // Ganti anak hanya bila berbeda: elemen yang sama tidak dilepas (klik, dropdown, fokus aman).
  const sync = (box, kids) => {
    if (kids.length !== box.children.length || kids.some((k, i) => box.children[i] !== k)) box.replaceChildren(...kids);
  };

  // Kerangka tetap: judul dan wilayah aria-live dibuat sekali; render hanya mengganti isi kotak
  // dinamis, jadi pembaca layar melihat wilayah live yang sama antar snapshot.
  const zoneBox = h("div", {});
  const heading = text("h2", {}, "Berkas");
  const dropHint = text("p", { class: "drop-hint" }, "Pilih perangkat tujuan. Pilih berkas atau seret ke jendela ini untuk meninjau kiriman.");
  const dropLive = text("p", { "aria-live": "polite", "data-drop-msg": "" }, "");
  const fileNames = h("ul", { class: "send-files", "aria-label": "Berkas yang akan dikirim" });
  const send = btn("Kirim berkas", sendFiles, { "data-action": "send-files", "data-fk": "send|confirm" });
  const cancel = btn("Batalkan kiriman", () => {
    if (sending) return;
    files = [];
    dropMsg = "";
    render();
    pick.focus?.();
  }, { "data-fk": "send|cancel" });
  const reviewTitle = text("h4", { id: "tr-tinjau-judul" }, "");
  const review = h("div", { "data-send-review": "", "data-fk": "send|review", tabindex: "-1", "aria-labelledby": "tr-tinjau-judul", role: "group" },
    reviewTitle, fileNames, send, cancel);
  const pick = btn("Pilih berkas…", pickFiles, { "data-action": "pick-files", "data-fk": "send|pick" });
  const secZones = h("section", { "aria-labelledby": "tr-zona-judul", "data-zones": "" },
    text("h3", { id: "tr-zona-judul" }, "Kirim berkas"),
    dropHint, zoneBox, pick, review, dropLive);
  const listBox = h("div", {});
  const announce = text("p", { "aria-live": "polite", "data-announce": "" }, "");
  const secTransfers = h("section", { "aria-labelledby": "tr-daftar-judul", "data-transfers": "" },
    text("h3", { id: "tr-daftar-judul" }, "Transfer"), listBox, announce);
  const clipStatus = text("p", { "aria-live": "polite", "data-clip-status": "" }, "");
  const clipRoute = text("p", { "data-clip-route": "" }, "");
  const clipBox = h("div", {});
  const clipLive = text("p", { "aria-live": "polite", "data-clip-msg": "" }, "");
  const secClip = h("section", { "aria-labelledby": "tr-clip-judul", "data-clipboard": "" },
    text("h3", { id: "tr-clip-judul" }, "Papan klip"), clipStatus, clipRoute, clipBox, clipLive);
  const leftCol = h("div", { class: "transfer-col" }, secZones, secClip);
  const grid = h("div", { class: "transfer-grid" }, leftCol, secTransfers);

  const nameOf = (id) => {
    const p = state?.peers?.find((x) => x.id === id) ?? state?.roster?.find((x) => x.id === id);
    return p?.name ?? `perangkat ${String(id ?? "").slice(0, 8)}`;
  };

  // ---------------------------------------------------------------- data
  function ingest(next) {
    state = next;
    const now = Date.now();
    const live = new Set();
    for (const t of state?.transfers ?? []) {
      live.add(t.offer);
      const prev = rates.get(t.offer);
      if (!prev) rates.set(t.offer, { done: t.done, t: now, rate: null });
      else if (t.done !== prev.done) {
        const dt = (now - prev.t) / 1000;
        prev.rate = dt > 0 && t.done > prev.done ? (t.done - prev.done) / dt : null;
        prev.done = t.done;
        prev.t = now;
      }
      if (t.state?.type !== "conflict") { choices.delete(t.offer); drafts.delete(t.offer); }
      if (!["offered", "accepted", "running", "suspended", "verified", "conflict"].includes(t.state?.type)) cancelling.delete(t.offer);
    }
    for (const m of [rates, choices, drafts, notes, seenStatus, cards]) for (const k of [...m.keys()]) if (!live.has(k)) m.delete(k);
    for (const k of [...cancelling]) if (!live.has(k)) cancelling.delete(k);
    if (selected !== null && !zones().some((z) => z.id === selected)) {
      selected = null;
      dropMsg = "Perangkat tujuan tidak lagi tersedia. Pilih perangkat lain.";
    }
  }

  function onTransferEvent(p) {
    if (!state || !p || !Array.isArray(state.transfers)) return;
    const i = state.transfers.findIndex((t) => t.offer === p.offer);
    if (i < 0) return;
    const { type, ...rest } = p; // eslint-disable-line no-unused-vars
    ingest({ ...state, transfers: state.transfers.map((t, j) => (j === i ? { ...t, ...rest } : t)) });
    render();
  }

  // ---------------------------------------------------------------- zona drop
  function zones() {
    if (!state) return [];
    if (state.me?.controller) {
      return (state.peers ?? []).map((p) => ({
        id: p.id, name: p.name, label: p.receive_label,
        why: !p.online ? "perangkat tidak terhubung" : !p.my_perms?.files_send ? "izin kirim berkas belum diberikan" : null,
      }));
    }
    // Tujuan: roster dari hub. Hub sendiri hanya tampil bila roster memuatnya.
    return (state.roster ?? []).map((r) => ({
      id: r.id, name: r.name, label: r.receive_label,
      why: !r.files_receive ? "perangkat ini tidak menerima berkas" : null,
    }));
  }

  function say(msg) {
    dropMsg = msg;
    ctx.notify?.(msg);
    shout(dropLive, msg);
    render();
  }

  function stage(paths, navigate) {
    if (dead || !Array.isArray(paths) || !paths.length) return;
    if (sending) return say("Tawaran sebelumnya sedang dikirim. Tambahkan berkas lagi setelah selesai.");
    files = [...paths];
    fileNames.replaceChildren(...files.map((path) => text("li", { title: path }, path.replace(/^.*[\\/]/, "") || path)));
    const z = zones().find((x) => x.id === selected);
    dropMsg = z && !z.why ? "" : "Pilih perangkat tujuan untuk melanjutkan.";
    if (navigate && root.hidden) ctx.show?.("transfer");
    if (dropMsg) shout(dropLive, dropMsg);
    render();
    if (root.hidden) ctx.notify?.("Berkas siap ditinjau.", { panel: "transfer", label: "Tinjau berkas", review: true });
    else if (!z || z.why) {
      const firstAvailable = [...zoneBox.querySelectorAll("button")].find((b) => !b.hasAttribute("disabled"));
      (firstAvailable ?? review).focus?.();
    } else review.focus?.();
  }

  async function pickFiles() {
    if (picking || sending) return;
    picking = true;
    pick.setAttribute("aria-disabled", "true");
    const previous = files;
    try {
      const paths = await ctx.ipc.invoke("pick_send_files");
      if (files === previous) stage(paths, false);
    } catch (e) {
      if (!dead) say(`Gagal memilih berkas: ${errText(e)}`);
    } finally {
      picking = false;
      render();
    }
  }

  async function sendFiles() {
    const z = zones().find((x) => x.id === selected);
    if (sending || !files.length || !z || z.why) return;
    const paths = files;
    sending = true;
    dropMsg = "";
    render();
    try {
      await ctx.ipc.invoke("files_send", { peer: z.id, paths });
      if (dead) return;
      files = [];
      dropMsg = `Tawaran ${paths.length} item dikirim ke ${z.name}.`;
    } catch (e) {
      if (dead) return;
      dropMsg = `Gagal mengirim ke ${z.name}: ${errText(e)}`;
    } finally {
      sending = false;
    }
    const returnFocus = !files.length && !root.hidden && review.contains(doc.activeElement);
    shout(dropLive, dropMsg);
    render();
    if (returnFocus) pick.focus?.();
  }

  function drawZones() {
    const zs = zones();
    const z = zs.find((x) => x.id === selected);
    review.hidden = !files.length;
    setText(reviewTitle, `${files.length} item${z ? ` untuk ${z.name}` : " dipilih"}`);
    setText(send, sending ? "Mengirim tawaran…" : z ? `Kirim berkas ke ${z.name}` : "Kirim berkas");
    for (const [button, off] of [[pick, picking || sending], [send, sending || !z || !!z.why], [cancel, sending]]) {
      if (off) button.setAttribute("aria-disabled", "true");
      else button.removeAttribute("aria-disabled");
    }
    setText(dropLive, dropMsg);
    const sig = JSON.stringify([zs, selected, sending]);
    if (sig === sigs.zones) return;
    sigs.zones = sig;
    const kids = [];
    dropHint.hidden = !zs.length;
    if (!zs.length) kids.push(text("p", {}, "Belum ada perangkat tujuan."));
    for (const z of zs) {
      const on = selected === z.id;
      const li = h("div", { "data-zone": z.id, class: `zone${on ? " zone-on" : ""}${z.why ? " zone-off" : ""}` });
      const details = h("div", {}, text("strong", {}, z.name));
      if (z.label) details.appendChild(text("span", {}, `Folder tujuan: ${z.label}`));
      if (z.why) details.appendChild(text("span", { class: "zone-why" }, z.why));
      li.appendChild(details);
      li.appendChild(btn(on ? "Terpilih" : "Pilih", () => {
        if (sending || z.why) return;
        selected = z.id;
        dropMsg = "";
        render();
        if (files.length) send.focus?.();
      }, { disabled: !!z.why || sending, "aria-label": `Pilih ${z.name} sebagai tujuan`, "aria-pressed": on ? "true" : "false", "data-fk": `z:${z.id}|pick` }));
      kids.push(li);
    }
    zoneBox.replaceChildren(...kids);
  }

  // ---------------------------------------------------------------- daftar transfer
  async function call(offer, cmd, args, okMsg) {
    try {
      await ctx.ipc.invoke(cmd, args);
      if (okMsg) notes.set(offer, okMsg); else notes.delete(offer);
    } catch (e) {
      notes.set(offer, `Gagal: ${errText(e)}`);
      cancelling.delete(offer);
    }
    render();
    const n = notes.get(offer);
    if (n) shout(announce, n);
  }

  function renderConflict(t, li) {
    const entries = t.state.entries ?? [];
    const ch = choices.get(t.offer) ?? new Map();
    const dr = drafts.get(t.offer) ?? new Map();
    choices.set(t.offer, ch);
    drafts.set(t.offer, dr);
    const fk = (what, entry) => `t:${t.offer}|${what}|${entry}`;
    const ul = h("ul", { "data-conflicts": "" });
    for (const entry of entries) {
      const row = h("li", { "data-entry": entry });
      row.appendChild(text("span", {}, entry));
      const input = h("input", { type: "text", "aria-label": `Nama baru untuk ${entry}`, placeholder: "Nama baru", "data-fk": fk("name", entry) });
      input.value = dr.get(entry) ?? "";
      input.addEventListener("input", () => dr.set(entry, input.value));
      row.appendChild(input);
      const pick = (action) => { ch.set(entry, action); notes.delete(t.offer); render(); };
      const doRename = () => {
        const name = (input.value ?? "").trim();
        dr.set(entry, input.value ?? "");
        if (badName(name)) { notes.set(t.offer, `Isi nama baru yang valid untuk ${entry} (tanpa garis miring).`); render(); shout(announce, notes.get(t.offer)); return; }
        pick({ type: "rename", name });
      };
      input.addEventListener("keydown", (e) => { if (e.key === "Enter") { e.preventDefault?.(); doRename(); } });
      row.appendChild(btn("Ganti nama", doRename, { "data-fk": fk("rename", entry) }));
      row.appendChild(btn("Lewati", () => pick({ type: "skip" }), { "data-fk": fk("skip", entry) }));
      row.appendChild(btn("Coba lagi", () => pick({ type: "retry" }), { "data-fk": fk("retry", entry) }));
      const c = ch.get(entry);
      row.appendChild(text("span", { "data-choice": "" }, c ? ` Pilihan: ${c.type === "rename" ? `ganti nama menjadi ${c.name}` : c.type === "skip" ? "lewati" : "coba lagi"}` : " Belum dipilih"));
      ul.appendChild(row);
    }
    li.appendChild(ul);
    const ready = entries.length > 0 && entries.every((e) => ch.has(e));
    li.appendChild(btn("Terapkan pilihan", () => {
      if (!ready) { notes.set(t.offer, "Pilih tindakan untuk setiap nama yang bentrok."); render(); shout(announce, notes.get(t.offer)); return; }
      if (resolving.has(t.offer)) return; // klik ganda sebelum backend menjawab
      resolving.add(t.offer);
      render(); // N3-3: tombol memberi tanda sibuk selama menunggu backend
      const actions = entries.map((entry) => ({ entry, action: ch.get(entry) }));
      call(t.offer, "transfer_resolve", { offer: t.offer, actions }, "Pilihan dikirim.").finally(() => { resolving.delete(t.offer); render(); });
    }, { "data-fk": `t:${t.offer}|apply`, ...(ready && !resolving.has(t.offer) ? {} : { "aria-disabled": "true" }), ...(resolving.has(t.offer) ? { "aria-busy": "true" } : {}) }));
  }

  function renderDone(t, li) {
    const entries = t.state.entries ?? [];
    const ul = h("ul", { "data-results": "" });
    for (const e of entries) {
      const o = e.outcome?.type;
      let s;
      if (o === "published") s = `Selesai${e.outcome.renamed ? `, disimpan sebagai ${e.outcome.renamed}` : ""}`;
      else if (o === "skipped") s = "Dilewati";
      else s = "Gagal";
      ul.appendChild(text("li", { "data-entry": e.entry, "data-outcome": o ?? "" }, `${e.entry}: ${s}`));
    }
    li.appendChild(ul);
  }

  function renderTransfer(t, changes) {
    const li = h("li", { "data-transfer": t.offer, "data-state": t.state?.type ?? "", "data-fk": `t:${t.offer}`, tabindex: "-1" });
    const via = nameOf(t.peer);
    // PeerName = { device, name } (KLARIFIKASI KEPUTUSAN-KONTRAK); asal dibandingkan lewat device.
    const direct = t.origin?.device === t.peer;
    const from = t.origin?.name && !direct ? ` dari ${t.origin.name}` : "";
    const dir = t.direction === "receive"
      ? (direct ? `Menerima dari ${via}` : `Menerima lewat ${via}${from}`)
      : `Mengirim lewat ${via}`;
    li.appendChild(text("strong", {}, `${dir}: ${t.label}`));
    const st = t.state ?? {};
    let status = "";
    let cancelable = !needsAnswer(t);
    switch (st.type) {
      case "offered": status = t.direction === "receive" ? "Terima kiriman ini?" : "Menunggu jawaban penerima"; break;
      case "accepted": status = "Tawaran diterima, menyiapkan transfer"; break;
      case "running": status = "Berjalan"; break;
      case "suspended": status = "Terputus, akan dilanjutkan"; break;
      case "verified": status = "Terverifikasi, menunggu penyimpanan"; break;
      case "conflict": status = "Nama sudah ada di tujuan. Pilih tindakan untuk setiap nama."; break;
      case "done": {
        const entries = st.entries ?? [];
        const saved = entries.filter((e) => e.outcome?.type === "published").length;
        status = `${saved} dari ${entries.length} item disimpan.`;
        cancelable = false;
        break;
      }
      case "failed": {
        status = `Gagal: ${whyText(st.why)}`;
        if (t.relay === true && st.why !== "relay_broken") status += ". Transfer lewat pengendali tidak bisa dilanjutkan. Kirim ulang berkasnya";
        cancelable = false;
        break;
      }
      case "cancelled": status = "Dibatalkan"; cancelable = false; break;
      default: status = "Status tidak dikenal"; cancelable = false;
    }
    li.appendChild(text("p", { "data-status": "" }, status));
    const prev = seenStatus.get(t.offer);
    if (needsAction(t)) li.setAttribute("data-awaiting", "");
    if (prev !== status && (prev !== undefined || needsAction(t))) changes.push(`${dir}: ${t.label}. ${status}.`);
    if (prev !== status && needsAnswer(t) && root.hidden) {
      ctx.notify?.(`${dir}: ${t.label}. Terima atau tolak kiriman ini.`, { panel: "transfer", label: "Lihat kiriman", offer: t.offer });
    }
    seenStatus.set(t.offer, status);

    let prog = null, line = null;
    if (["running", "accepted", "suspended", "verified"].includes(st.type) || (st.type === "offered" && t.direction === "send")) {
      prog = li.appendChild(h("progress", { "aria-label": `Progres ${t.label}` }));
      line = li.appendChild(text("p", { "data-progress": "" }, ""));
    }

    if (st.type === "offered" && t.direction === "receive") {
      li.appendChild(btn("Terima", () => call(t.offer, "transfer_answer", { offer: t.offer, accept: true }), { "data-fk": `t:${t.offer}|accept` }));
      li.appendChild(btn("Tolak", () => call(t.offer, "transfer_answer", { offer: t.offer, accept: false }), { "data-fk": `t:${t.offer}|decline` }));
    }
    if (st.type === "conflict") renderConflict(t, li);
    if (st.type === "done") renderDone(t, li);

    if (cancelable) {
      if (cancelling.has(t.offer)) li.appendChild(text("p", { "data-cancel-sent": "" }, "Menunggu konfirmasi pembatalan."));
      else li.appendChild(btn("Batalkan transfer", () => {
        if (cancelling.has(t.offer)) return;
        cancelling.add(t.offer);
        notes.delete(t.offer);
        render();
        shout(announce, `Menunggu konfirmasi pembatalan ${t.label}.`);
        call(t.offer, "transfer_cancel", { offer: t.offer });
      }, { "data-fk": `t:${t.offer}|cancel` }));
    }
    const n = notes.get(t.offer);
    if (n) li.appendChild(text("p", { "data-note": "" }, n));
    return { li, prog, line };
  }

  // Semua yang memengaruhi isi kartu selain `done` (progres diperbarui di tempat).
  function cardSig(t) {
    const { done, ...rest } = t; // eslint-disable-line no-unused-vars
    return JSON.stringify([rest, nameOf(t.peer), notes.get(t.offer) ?? null, [...(choices.get(t.offer) ?? [])], cancelling.has(t.offer), resolving.has(t.offer)]);
  }

  // Progres + laju di tempat. Laju lebih tua dari STALL_MS tidak ditampilkan; kembalikan sisa waktu
  // sampai laju yang tampil kedaluwarsa (untuk timer), atau Infinity.
  function fillProgress(c, t, now) {
    if (!c.prog) return Infinity;
    c.prog.setAttribute("value", String(t.done));
    c.prog.setAttribute("max", String(t.total || 1));
    const pct = t.total > 0 ? Math.min(100, Math.floor((t.done / t.total) * 100)) : null;
    let line = `${fmtBytes(t.done)} dari ${fmtBytes(t.total)}${pct === null ? "" : ` (${pct}%)`}`;
    const r = rates.get(t.offer);
    const left = r?.rate ? r.t + STALL_MS - now : -1;
    if (t.state?.type === "running" && left >= 0) line += `, ${fmtBytes(r.rate)}/dtk`;
    setText(c.line, line);
    return t.state?.type === "running" && left >= 0 ? left : Infinity;
  }

  const listUl = h("ul", {});
  const listEmpty = text("p", {}, "Belum ada transfer.");
  function drawTransfers() {
    const list = [...(state?.transfers ?? [])].sort((a, b) =>
      Number(needsAnswer(b)) - Number(needsAnswer(a)) || Number(needsAction(b)) - Number(needsAction(a)));
    sync(grid, list.length && needsAction(list[0]) ? [secTransfers, leftCol] : [leftCol, secTransfers]);
    const changes = [];
    const now = Date.now();
    let wake = Infinity;
    const lis = list.map((t) => {
      const sig = cardSig(t);
      let c = cards.get(t.offer);
      if (!c || c.sig !== sig) { c = { ...renderTransfer(t, changes), sig }; cards.set(t.offer, c); }
      wake = Math.min(wake, fillProgress(c, t, now));
      return c.li;
    });
    sync(listUl, lis);
    sync(listBox, [list.length ? listUl : listEmpty]);
    if (changes.length) setText(announce, changes.join(" "));
    // Transfer macet tidak memicu snapshot; timer ini yang menghapus laju basi.
    clearTimeout(stallTimer);
    stallTimer = wake === Infinity ? null : setTimeout(render, wake + 1);
  }

  // ---------------------------------------------------------------- clipboard
  function drawClipboard() {
    const cb = state?.clipboard ?? { paused: false, status: "idle" };
    let s;
    if (cb.paused) s = "Sinkronisasi dijeda";
    else {
      s = ({
        idle: "Sinkronisasi aktif",
        sending: "Mengirim isi papan klip",
        receiving: "Menyiapkan berkas. Papan klip lokal masih bisa dipakai.",
        applied: "Siap ditempel",
        too_large: "Isi papan klip terlalu besar untuk dikirim",
        failed: "Gagal menyinkronkan papan klip",
      })[cb.status] ?? "Status sinkronisasi tidak diketahui";
    }
    setText(clipStatus, s);
    // Alur B -> C: origin/recipient hanya bila backend mengisinya (KEPUTUSAN-KONTRAK, diisi di G3).
    const o = cb.origin?.name, r = cb.recipient?.name;
    setText(clipRoute, `${o ? `Asal: ${o}` : ""}${o && r ? ". " : ""}${r ? `Penerima: ${r}` : ""}`);
    clipRoute.hidden = !(o || r);
    setText(clipLive, clipMsg);
    const sig = JSON.stringify([cb.paused, !!state?.me?.controller,
      (state?.peers ?? []).map((p) => [p.id, p.name, p.online, p.my_perms?.clip_read, p.their_perms?.clip_write])]);
    if (sig === sigs.clip) return;
    sigs.clip = sig;
    const kids = [btn(cb.paused ? "Lanjutkan sinkronisasi" : "Jeda sinkronisasi", async () => {
      try { await ctx.ipc.invoke("clipboard_pause", { on: !cb.paused }); clipMsg = ""; } catch (e) { clipMsg = `Gagal: ${errText(e)}`; }
      if (clipMsg) shout(clipLive, clipMsg);
      render();
    }, { "aria-pressed": cb.paused ? "true" : "false", "data-fk": "c|pause" })];
    if (state?.me?.controller) {
      for (const p of state.peers ?? []) {
        // Sama dengan dest_leg_ok (src/clip_sync.rs): saya boleh membaca clipboard ke peer DAN peer
        // mengizinkan clipboard-nya ditulis.
        const why = cb.paused ? "sinkronisasi sedang dijeda" : !p.online ? "perangkat tidak terhubung" : !(p.my_perms?.clip_read && p.their_perms?.clip_write) ? "akses papan klip belum diizinkan" : null;
        kids.push(btn(`Kirim ke ${p.name}`, async () => {
          if (why) { clipMsg = `Papan klip tidak dikirim ke ${p.name}: ${why}.`; ctx.notify?.(clipMsg); shout(clipLive, clipMsg); render(); return; }
          try { await ctx.ipc.invoke("clipboard_send", { peer: p.id }); clipMsg = ""; } catch (e) { clipMsg = `Gagal: ${errText(e)}`; }
          shout(clipLive, clipMsg);
          render();
        }, { "data-fk": `c|send|${p.id}`, ...(why ? { "aria-disabled": "true", title: why, "aria-label": `Kirim ke ${p.name}, ${why}` } : {}) }));
      }
    }
    clipBox.replaceChildren(...kids);
  }

  // ---------------------------------------------------------------- render
  // Kotak yang tanda tangannya berubah dibangun ulang; fokus dipulihkan ke elemen setara (kunci data-fk, dengan
  // posisi kursor), atau ke kartu transfernya bila tombolnya hilang.
  function render() {
    if (dead) return;
    const a = doc.activeElement;
    // N3-2: fokus di luar panel ini bukan urusan panel ini.
    const key = a && root.contains(a) ? a.getAttribute?.("data-fk") ?? null : null;
    const caret = key && typeof a.selectionStart === "number" ? [a.selectionStart, a.selectionEnd] : null;
    if (!state) root.replaceChildren(heading, text("p", {}, "Memuat daftar transfer…"));
    else {
      if (root.children[1] !== grid) root.replaceChildren(heading, grid);
      drawZones();
      drawTransfers();
      drawClipboard();
    }
    if (!key) return;
    const keyed = [...root.querySelectorAll("[data-fk]")];
    const b = keyed.find((e) => e.getAttribute("data-fk") === key) ?? keyed.find((e) => e.getAttribute("data-fk") === key.split("|")[0]);
    // Bandingkan dengan fokus SEKARANG: node lama yang dipindah (urutan/anggota daftar berubah) kehilangan fokus.
    if (!b || doc.activeElement === b) return;
    b.focus?.({ preventScroll: true });
    if (caret && b.getAttribute("data-fk") === key) b.setSelectionRange?.(...caret);
  }

  const stopDrop = ctx.on_file_drop?.((paths) => stage(paths, true));
  const stopEvent = ctx.ipc.listen(TRANSFER_EVENT, onTransferEvent);
  const first = ctx.state?.get?.();
  if (first) ingest(first);
  render();

  return {
    update(next) { if (next) ingest(next); render(); },
    unmount() {
      dead = true;
      clearTimeout(stallTimer);
      if (typeof stopDrop === "function") stopDrop();
      if (typeof stopEvent === "function") stopEvent();
      root.replaceChildren();
    },
  };
}

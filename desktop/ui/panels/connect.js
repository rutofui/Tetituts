// ---- Label status dukungan (AppState.support, K-7). Dipakai juga oleh settings.js. ----
// Taksonomi "Aturan klaim" plan: tidak ada yang diklaim didukung sebelum gerbangnya lulus.
export const LABEL_UNVERIFIED = "Belum terverifikasi pada perangkat nyata";
export const LABEL_NOT_BUILT = "Belum pernah dibangun untuk OS ini";
export const LABEL_NOT_DONE = "Belum tersedia untuk OS ini";
export const LABEL_NOT_IN_BUILD = "Tidak disertakan di build ini";
/** Status sel yang ditulis desktop bila fitur Cargo-nya tidak ikut dikompilasi. */
export const STATUS_NOT_IN_BUILD = "tidak-ada-di-build";
const STATUS_LABEL = {
  [STATUS_NOT_IN_BUILD]: LABEL_NOT_IN_BUILD,
  "belum dikerjakan": LABEL_NOT_DONE,
  "belum dikompilasi": LABEL_NOT_BUILT,
  "adaptor-terkompilasi": LABEL_NOT_BUILT,
};
const RANK = { [LABEL_UNVERIFIED]: 1, [LABEL_NOT_BUILT]: 2, [LABEL_NOT_DONE]: 3, [LABEL_NOT_IN_BUILD]: 4 };

/** Label satu status sel; null hanya bila gerbangnya lulus ("lulus"). Status tak dikenal = belum terverifikasi. */
export function supportLabel(status) {
  if (status === "lulus") return null;
  return STATUS_LABEL[status] ?? LABEL_UNVERIFIED;
}

/** Label terburuk di antara sel yang cocok dengan semua kunci `match` ({os, role, feature, route});
 *  tanpa sel cocok = belum terverifikasi. Tanpa `match.feature`, sel `drag_native` (fitur
 *  eksperimental berlabel sendiri, belum dikerjakan di OS mana pun) tidak ikut menentukan label
 *  rute/OS. Sel `tidak-ada-di-build` (rute BLE di build tanpa fitur `ble`) hanya dihitung bila
 *  yang ditanya rute `ble`; fitur lain tetap ada di build lewat rute lain. */
export function supportFor(support, match) {
  const cells = (support ?? []).filter(
    (c) =>
      Object.entries(match).every(([k, v]) => v == null || c[k] === v) &&
      (match.feature != null || c.feature !== "drag_native") &&
      (c.status !== STATUS_NOT_IN_BUILD || match.route === "ble"),
  );
  if (cells.length === 0) return LABEL_UNVERIFIED;
  let worst = null;
  for (const c of cells) {
    const l = supportLabel(c.status);
    if (l && (!worst || RANK[l] > RANK[worst])) worst = l;
  }
  return worst;
}

/** OS lokal dalam kosakata matriks (macos | windows | linux); MeView tidak membawa OS. */
export function localOs(nav = globalThis.navigator) {
  const p = `${nav?.userAgentData?.platform ?? ""} ${nav?.platform ?? ""} ${nav?.userAgent ?? ""}`.toLowerCase();
  if (p.includes("mac")) return "macos";
  if (p.includes("win")) return "windows";
  if (p.includes("linux")) return "linux";
  return null;
}


// ---- Validasi alamat: port JS setia dari src/routes.rs (valid_host, RouteTarget::parse_input). ----
export const DEFAULT_PORT = 24832;
export const MAX_MANUAL_TARGETS = 8;
export const LIMIT_MESSAGE =
  "Perangkat ini sudah punya 8 alamat manual. Alamat baru tidak disimpan. Hapus satu alamat lama lalu coba lagi.";

// Teks = Display RouteParseError di Rust (bahasa Indonesia).
const PARSE_MESSAGES = {
  Empty: "alamat kosong",
  MissingPort: "port tidak ada (format host:port)",
  BadPort: "port harus angka 1..65535",
  BadHost: "nama host tidak sah (IPv6 harus dalam kurung siku, mis. [::1]:24832)",
  BadAddress: "alamat IP berkurung siku tidak sah",
  BadBleId: "pengenal BLE tidak sah (1..64 byte tanpa spasi/kontrol)",
};
const bad = (code) => ({ ok: false, code, message: PARSE_MESSAGES[code] });

// Pemangkasan = char::is_whitespace Rust (bukan String.trim JS: U+0085 dan U+FEFF berbeda).
const WS = "\\t\\n\\v\\f\\r \\u0085\\u00a0\\u1680\\u2000-\\u200a\\u2028\\u2029\\u202f\\u205f\\u3000";
const TRIM = new RegExp(`^[${WS}]+|[${WS}]+$`, "g");
const rustTrim = (s) => s.replace(TRIM, "");

/** Aturan host bersama (routes::valid_host). */
export function validHost(host) {
  if (host.endsWith(".")) host = host.slice(0, -1);
  if (host === "" || host.length > 253) return false;
  if (/^[0-9.]+$/.test(host)) return false;
  return host.split(".").every((l) => /^[A-Za-z0-9-]{1,63}$/.test(l) && !l.startsWith("-") && !l.endsWith("-"));
}

function parseV4(s) {
  const parts = s.split(".");
  if (parts.length !== 4) return null;
  const out = [];
  for (const p of parts) {
    // Rust menolak nol di depan ("01").
    if (!/^[0-9]{1,3}$/.test(p) || (p.length > 1 && p[0] === "0") || Number(p) > 255) return null;
    out.push(Number(p));
  }
  return out;
}

function parseV6(s) {
  if (!/^[0-9a-fA-F:.]+$/.test(s)) return null;
  const groupsOf = (part, allowV4) => {
    if (part === "") return [];
    const gs = part.split(":");
    const out = [];
    for (let i = 0; i < gs.length; i++) {
      const g = gs[i];
      if (g.includes(".")) {
        const v4 = i === gs.length - 1 && allowV4 ? parseV4(g) : null;
        if (!v4) return null;
        out.push((v4[0] << 8) | v4[1], (v4[2] << 8) | v4[3]);
      } else if (/^[0-9a-fA-F]{1,4}$/.test(g)) out.push(parseInt(g, 16));
      else return null;
    }
    return out;
  };
  const halves = s.split("::");
  if (halves.length > 2) return null;
  if (halves.length === 1) {
    const g = groupsOf(s, true);
    return g && g.length === 8 ? g : null;
  }
  const head = groupsOf(halves[0], false);
  const tail = groupsOf(halves[1], true);
  if (!head || !tail || head.length + tail.length > 7) return null;
  return [...head, ...Array(8 - head.length - tail.length).fill(0), ...tail];
}

/** Display Ipv6Addr Rust: huruf kecil, run nol terpanjang (>=2, yang pertama) jadi "::", ::ffff:a.b.c.d. */
function fmtV6(g) {
  if (g.slice(0, 5).every((x) => x === 0) && g[5] === 0xffff) return `::ffff:${g[6] >> 8}.${g[6] & 255}.${g[7] >> 8}.${g[7] & 255}`;
  let bs = -1, bl = 0;
  for (let i = 0; i < 8;) {
    if (g[i] !== 0) { i++; continue; }
    let j = i;
    while (j < 8 && g[j] === 0) j++;
    if (j - i > bl) { bs = i; bl = j - i; }
    i = j;
  }
  const hex = (x) => x.toString(16);
  if (bl < 2) return g.map(hex).join(":");
  return `${g.slice(0, bs).map(hex).join(":")}::${g.slice(bs + bl).map(hex).join(":")}`;
}

function parsePort(s) {
  if (!/^[0-9]+$/.test(s)) return null;
  const n = Number(s);
  return n >= 1 && n <= 65535 ? n : null;
}

/** Port bawaan sah = bilangan bulat 1..65535 (0 atau lainnya -> BadPort seperti nonzero_port). */
const defaultPortOk = (p) => Number.isInteger(p) && p >= 1 && p <= 65535;

function done(host, port, canonical) { return { ok: true, canonical, host, port }; }

/** Alamat kandidat terurut dari yang paling mungkin terjangkau: IPv4 biasa, IPv6 global, nama
 *  host, lalu link-local (IPv4 169.254.x.x, IPv6 fe80::). Urutan asal dipertahankan dalam kelas. */
export function sortAddresses(addresses) {
  const list = (addresses ?? []).filter((a) => typeof a === "string" && a);
  const host = (a) => {
    const m = /^\[([^\]]+)\](?::\d+)?$/.exec(a);
    if (m) return m[1];
    return /^[^:]+:\d+$/.test(a) ? a.slice(0, a.lastIndexOf(":")) : a;
  };
  const rank = (a) => {
    const h = host(a).toLowerCase();
    if (/^\d+\.\d+\.\d+\.\d+$/.test(h)) return h.startsWith("169.254.") ? 3 : 0;
    if (h.includes(":")) return /^fe[89ab]/.test(h) ? 4 : 1;
    return 2; // nama host
  };
  return list.map((a, i) => [rank(a), i, a]).sort((x, y) => x[0] - y[0] || x[1] - y[1]).map((x) => x[2]);
}

/** Alamat pertama dari `sortAddresses`, atau null. */
export function preferredAddress(addresses) {
  return sortAddresses(addresses)[0] ?? null;
}

/** Cermin RouteTarget::parse_input(input, default_port). canonical = Display Rust. */
export function parseManual(input, defaultPort = DEFAULT_PORT) {
  input = rustTrim(String(input ?? ""));
  if (input === "") return bad("Empty");
  if (input.startsWith("[")) {
    // parse_bracketed(rest, Some(default_port))
    const rest = input.slice(1);
    const close = rest.indexOf("]");
    if (close < 0) return bad("BadAddress");
    const inner = rest.slice(0, close);
    const suffix = rest.slice(close + 1);
    let port;
    if (suffix === "") {
      if (!defaultPortOk(defaultPort)) return bad("BadPort");
      port = defaultPort;
    } else {
      if (!suffix.startsWith(":")) return bad("BadAddress");
      port = parsePort(suffix.slice(1));
      if (port === null) return bad("BadPort");
    }
    const pct = inner.indexOf("%");
    let addr = inner;
    let scope = "";
    if (pct >= 0) {
      addr = inner.slice(0, pct);
      scope = inner.slice(pct + 1);
      if (!/^[0-9]+$/.test(scope) || Number(scope) === 0 || Number(scope) > 4294967295) return bad("BadAddress");
      scope = String(Number(scope));
    }
    const g = parseV6(addr);
    if (!g) return bad("BadAddress");
    const host = scope ? `${fmtV6(g)}%${scope}` : fmtV6(g);
    return done(host, port, `[${host}]:${port}`);
  }
  const v6 = parseV6(input);
  if (v6) {
    if (!defaultPortOk(defaultPort)) return bad("BadPort");
    return done(fmtV6(v6), defaultPort, `[${fmtV6(v6)}]:${defaultPort}`);
  }
  const v4whole = parseV4(input);
  if (v4whole) {
    if (!defaultPortOk(defaultPort)) return bad("BadPort");
    return done(v4whole.join("."), defaultPort, `${v4whole.join(".")}:${defaultPort}`);
  }
  // IPv6 tanpa kurung yang bukan literal sah (mis. fe80::1%4).
  if (input.split(":").length - 1 > 1) return bad("BadHost");
  let host = input;
  let port;
  const colon = input.indexOf(":");
  if (colon >= 0) {
    host = input.slice(0, colon);
    port = parsePort(input.slice(colon + 1));
    if (port === null) return bad("BadPort");
  } else {
    if (!defaultPortOk(defaultPort)) return bad("BadPort");
    port = defaultPort;
  }
  const v4 = parseV4(host);
  if (v4) return done(v4.join("."), port, `${v4.join(".")}:${port}`);
  if (!validHost(host)) return bad("BadHost");
  host = (host.endsWith(".") ? host.slice(0, -1) : host).toLowerCase();
  return done(host, port, `${host}:${port}`);
}

/** Alamat Manual peer = addresses tanpa awalan "last:" (WS-16 r1-5). */
const manualAddresses = (peer) => (peer?.addresses ?? []).filter((a) => !a.startsWith("last:"));

/** True bila peer sudah punya >= 8 alamat Manual dan `canonical` belum termasuk (alamat ke-9 mengusir diam-diam). */
export function manualLimitReached(peer, canonical) {
  const m = manualAddresses(peer);
  return m.length >= MAX_MANUAL_TARGETS && !m.includes(canonical);
}

// Teks saran persis netdiag::advice_for (src/netdiag.rs); tes menjaga kesamaannya dengan Rust.
const ADV_TS = "Periksa Tailscale aktif di kedua perangkat, firewall perangkat tujuan, dan izin tailnet (ACL) ke port aplikasi.";
const ADV_LAN = "Pastikan Tetituts berjalan dan mendengarkan di perangkat tujuan, firewall mengizinkan port aplikasi, dan alamat serta port benar; coba IP langsung.";
const withTail = (head) => [`${head} ${ADV_LAN}`, `${head} ${ADV_TS}`];
export const NETDIAG_ADVICE = [
  "Alamat tidak sah. Tulis IP atau nama host, dengan port bila perlu (mis. 192.168.1.10:24832).",
  "Nama tidak dapat diurai. Periksa ejaan, pastikan MagicDNS aktif bila memakai nama Tailscale, atau gunakan alamat IP.",
  "Nama diurai tetapi tidak memiliki alamat. Periksa catatan DNS atau gunakan alamat IP.",
  ...withTail("Koneksi habis waktu; tujuan tidak menjawab."),
  ...withTail("Tujuan menolak koneksi: layanan Tetituts belum aktif atau port tertutup."),
  ...withTail("Tidak ada rute ke tujuan."),
  ...withTail("Koneksi diputus oleh tujuan."),
  "Koneksi diblokir kebijakan lokal atau firewall. Periksa izin jaringan aplikasi dan firewall perangkat ini.",
  "Jabat tangan aman gagal. Pastikan tujuan menjalankan Tetituts versi yang cocok di port ini (bukan layanan lain).",
  "Identitas perangkat tujuan tidak cocok atau belum dipasangkan. Pasangkan perangkat lebih dulu atau pasangkan ulang bila identitasnya berubah.",
  ...withTail("Galat tak dikenal."),
];

/** Pisah detail langkah gagal "<ringkasan>. <saran>" (netdiag::failed). Ringkasan bisa memuat ". "
 *  (galat OS Windows "...refused it. (os error 10061)"), jadi saran dicari sebagai akhiran dari daftar
 *  NETDIAG_ADVICE (yang terpanjang menang); ". " pertama hanya bila tidak ada yang cocok. */
export function splitDetail(detail) {
  const s = String(detail ?? "");
  let best = null;
  for (const a of NETDIAG_ADVICE) {
    if (s.endsWith(`. ${a}`) && (best === null || a.length > best.length)) best = a;
  }
  if (best !== null) return { message: s.slice(0, s.length - best.length - 2), advice: best };
  const i = s.indexOf(". ");
  return i < 0 ? { message: s, advice: "" } : { message: s.slice(0, i), advice: s.slice(i + 2) };
}

// ---- Galat invoke ----
const ERROR_TEXT = {
  alamat_manual_penuh: LIMIT_MESSAGE,
  belum_tersedia: "Fitur ini belum tersedia di versi ini.",
};
export function errorText(e) {
  if (e && ERROR_TEXT[e.code]) return ERROR_TEXT[e.code];
  return String(e?.message ?? e ?? "Galat tak dikenal");
}

// Perangkat dan Koneksi mengamati satu pencarian LAN milik shell.
export function lanDiscovery(ctx) {
  return ctx.lanDiscovery ??= new EventTarget();
}

export function localAddressList(doc, notify) {
  const root = doc.createElement("div");
  root.setAttribute("class", "local-addresses");
  const title = doc.createElement("strong");
  title.textContent = "Alamat komputer ini";
  let previous = null;
  function update(me) {
    const addresses = new Set();
    if (me?.listening) for (const raw of me.addresses ?? []) {
      const parsed = parseManual(raw, me.port);
      if (parsed.ok) addresses.add(parsed.canonical);
    }
    const key = JSON.stringify([...addresses]);
    if (key === previous) return;
    previous = key;
    root.hidden = addresses.size === 0;
    root.replaceChildren(title);
    for (const address of addresses) {
      const row = doc.createElement("div");
      const input = doc.createElement("input");
      input.setAttribute("type", "text");
      input.setAttribute("readonly", "");
      input.setAttribute("aria-label", "Alamat LAN komputer ini");
      input.value = address;
      const copy = doc.createElement("button");
      copy.setAttribute("type", "button");
      copy.setAttribute("aria-label", `Salin alamat komputer ini ${address}`);
      copy.textContent = "Salin alamat";
      copy.addEventListener("click", async () => {
        try {
          await doc.defaultView.navigator.clipboard.writeText(address);
        } catch {
          input.focus();
          input.select();
          try {
            if (doc.execCommand?.("copy")) {
              notify?.("Alamat komputer ini disalin.");
              return;
            }
          } catch { /* WebView membatasi akses papan klip; alamat tetap terpilih. */ }
          notify?.("Alamat dipilih. Gunakan pintasan Salin untuk menyalinnya.");
          return;
        }
        notify?.("Alamat komputer ini disalin.");
      });
      row.append(input, copy);
      root.append(row);
    }
  }
  return { root, update };
}

// ---- Tailscale ----
const TS_TEXT = {
  running: "Tailscale aktif",
  stopped: "Tailscale berhenti atau belum masuk",
  absent: "Tailscale tidak ditemukan",
  unknown: "Status Tailscale belum diketahui",
};
const TS_ABSENT_ADVICE = "Pasang Tailscale dari tailscale.com/download, lalu masuk ke jaringan Tailscale Anda.";
const TS_EXPLAIN = "Pasangkan kedua perangkat di Tetituts setelah keduanya terhubung ke jaringan Tailscale yang sama.";
const isIpLiteral = (s) => parseV4(s) !== null || parseV6(s) !== null;

const STEP_LABEL = { resolve: "Pencarian alamat", tcp: "Koneksi TCP", tls: "Koneksi aman (TLS)", trust: "Identitas perangkat" };
const STATUS_TEXT = { ok: "Berhasil", failed: "Gagal", skipped: "Dilewati" };

export function mount(root, ctx) {
  const doc = root.ownerDocument;
  const { ipc } = ctx;
  const bound = []; // [el, type, fn] untuk dilepas saat unmount
  let alive = true;
  let current = null; // AppState terakhir
  let lastEndpoint = null; // endpoint diagnosis terakhir diminta
  let peersKey = null;
  let lanSig = null;
  let tsSig = null;
  let bleSig = null;

  function h(tag, attrs = {}, text) {
    const el = doc.createElement(tag);
    for (const [k, v] of Object.entries(attrs)) el.setAttribute(k, v);
    if (text !== undefined) el.textContent = text;
    return el;
  }
  const on = (el, type, fn) => { el.addEventListener(type, fn); bound.push([el, type, fn]); };
  const setText = (el, text) => { el.textContent = text ?? ""; el.hidden = !text; };

  // Kontrol baris kandidat: listener langsung, tidak dicatat di `bound`. Baris dibuang utuh
  // saat daftar dibangun ulang, sehingga catatan untuk dilepas saat unmount hanya akan
  // menahan elemen lama di memori selama sesi.
  function rowButton(action, label, fn) {
    const b = h("button", { type: "button", "data-action": action }, label);
    b.addEventListener("click", (e) => { if (alive) fn(e); });
    return b;
  }

  function button(action, label, fn) {
    const b = h("button", { type: "button", "data-action": action }, label);
    on(b, "click", fn);
    return b;
  }

  // ---- kerangka tetap (input tidak pernah dibuat ulang) ----
  const errorEl = h("p", { "data-role": "error", role: "alert" });
  const statusEl = h("p", { "data-role": "status", role: "status" });
  const commonSupport = h("p", { "data-role": "common-support" });
  errorEl.hidden = true;
  statusEl.hidden = true;

  function section(name, title) {
    const s = h("section", { "data-section": name });
    const support = h("p", { "data-role": "support" });
    support.hidden = true;
    s.append(h("h3", { tabindex: "-1" }, title), support);
    return { s, support };
  }
  const lan = section("lan", "Perangkat di jaringan lokal");
  const discovery = lanDiscovery(ctx);
  const addresses = localAddressList(doc, ctx.notify);
  const lanError = h("p", { "data-role": "lan-error", role: "alert" });
  lanError.hidden = true;
  const lanRetry = button("lan-retry", "Coba lagi", () => startLan());
  lanRetry.hidden = true;
  const lanErrBox = h("div", { class: "connect-lan-err" });
  lanErrBox.append(lanError, lanRetry);
  lanErrBox.hidden = true;
  const lanList = h("ul", { "data-role": "lan-list" });
  const lanEmpty = h("p", { "data-role": "lan-empty" },
    "Belum ada komputer yang ditemukan. Hubungkan kedua komputer ke jaringan yang sama melalui Wi-Fi atau kabel. Di komputer tujuan, buka Tetituts dan pastikan “Terima koneksi masuk” aktif di Pengaturan. Daftar ini diperbarui otomatis.");
  lan.s.append(lanErrBox, lanEmpty, lanList, addresses.root);

  const manual = section("manual", "Alamat manual");
  const hostInput = h("input", { type: "text", "data-field": "host", placeholder: "192.168.1.20", spellcheck: "false", autocapitalize: "none" });
  const portInput = h("input", { type: "text", "data-field": "port", inputmode: "numeric" });
  hostInput.value = "";
  portInput.value = String(DEFAULT_PORT);
  const onManualKey = (e) => { if (e.key === "Enter") { e.preventDefault?.(); act(pairManual); } };
  on(hostInput, "keydown", onManualKey);
  on(portInput, "keydown", onManualKey);
  const peerSelect = h("select", {
    "data-field": "peer",
    title: "Pilih perangkat terpasang untuk memeriksa batas 8 alamat manual",
  });
  peerSelect.value = "";
  const field = (label, el) => { const l = h("label", {}, label); l.append(el); return l; };
  const fields = h("div", { class: "connect-fields" });
  fields.append(field("IP atau nama host", hostInput), field("Port", portInput), field("Perangkat tujuan", peerSelect));
  const actions = h("div", { class: "connect-actions" });
  actions.append(
    button("pair", "Pasangkan", () => act(pairManual)),
    button("check", "Periksa koneksi", () => act(checkManual)),
  );
  manual.s.append(fields, actions);

  const ts = section("tailscale", "Tailscale");
  const tsStatus = h("p", { "data-role": "ts-status" });
  const tsDetail = h("p", { "data-role": "ts-detail" });
  const tsDetails = h("details");
  tsDetails.append(h("summary", {}, "Detail pemeriksaan"), tsDetail);
  const tsAdvice = h("p", { "data-role": "ts-advice" });
  const tsExplain = h("p", { "data-role": "ts-explain" }, TS_EXPLAIN);
  const tsIps = h("p", { "data-role": "ts-ips" });
  const tsName = h("p", { "data-role": "ts-name" });
  const tsList = h("ul", { "data-role": "ts-list" });
  for (const e of [tsDetail, tsAdvice, tsIps, tsName]) e.hidden = true;
  ts.s.append(
    tsStatus, tsAdvice, tsIps, tsName, tsDetails,
    tsExplain,
    button("ts-probe", "Periksa Tailscale", () => act(() => ipc.invoke("tailscale_probe", {}))),
    tsList,
  );

  const ble = section("ble", "Bluetooth");
  const bleStatus = h("p", { "data-role": "ble-status", role: "status", "aria-live": "polite" });
  const bleError = h("p", { "data-role": "ble-error", role: "alert" });
  const bleList = h("ul", { "data-role": "ble-list" });
  bleStatus.hidden = true;
  bleError.hidden = true;
  const bleScan = button("ble-scan", "Cari perangkat", () => toggleBle());
  ble.s.append(
    h("p", { "data-role": "experimental" }, "Fitur eksperimental"),
    bleScan, bleStatus, bleError, bleList,
  );
  ble.s.hidden = true;

  const diagEl = h("div", { "data-role": "diagnosis", "aria-live": "polite" });
  diagEl.hidden = true;

  const head = h("div", { class: "connect-head" });
  head.append(h("h2", {}, "Koneksi"), commonSupport);
  const leftCol = h("div", { class: "connect-col" });
  leftCol.append(manual.s, diagEl, lan.s);
  const rightCol = h("div", { class: "connect-col" });
  rightCol.append(ts.s, ble.s);
  const grid = h("div", { class: "connect-grid" });
  grid.append(leftCol, rightCol);
  root.append(head, errorEl, statusEl, grid);

  // ---- aksi ----
  function showError(msg) { setText(errorEl, msg); }
  async function act(fn) {
    showError("");
    setText(statusEl, "");
    try {
      await fn();
    } catch (e) {
      if (alive) showError(errorText(e));
    }
  }

  function readManual() {
    const raw = String(portInput.value ?? "").trim();
    let port = DEFAULT_PORT;
    if (raw !== "") {
      port = parsePort(raw);
      if (port === null) return bad("BadPort");
    }
    // Port di kolom alamat ("host:port") menang atas kolom port, seperti parse_input.
    return parseManual(hostInput.value, port);
  }

  async function diagnose(canonical) {
    lastEndpoint = canonical;
    diagEl.replaceChildren(h("p", { "data-role": "diag-pending" }, `Memeriksa ${canonical}…`));
    diagEl.hidden = false;
    try {
      await ipc.invoke("diagnose", { endpoint: canonical }); // string, bukan objek (K-5)
    } catch (e) {
      lastEndpoint = null; // jangan biarkan "Memeriksa ..." menggantung; act menampilkan galatnya
      diagEl.hidden = true;
      throw e;
    }
  }

  async function pairEndpoint(endpoint, statusTarget = statusEl) {
    await ipc.invoke("pair_with", { endpoint });
    if (alive) setText(statusTarget, "Permintaan pemasangan dikirim.");
  }
  const pair = (canonical) => pairEndpoint({ type: "ip", value: canonical });

  // ---- BLE: pindai hanya selagi panel terlihat dan experimental.ble hidup ----
  let bleActive = false; // ble_browse(true) sudah diterima engine
  const bleEnabled = () => !!current?.settings?.experimental?.ble;
  function bleErrorText(e) {
    if (e?.code !== "belum_tersedia") return errorText(e);
    if (ble.support.textContent === LABEL_NOT_IN_BUILD) return "Versi Tetituts ini belum menyertakan Bluetooth.";
    return "Bluetooth belum tersedia. Setelah mengaktifkannya di Pengaturan, mulai ulang Tetituts.";
  }
  const visible = () => alive && !root.hasAttribute("hidden");
  function renderBleButton() {
    bleScan.textContent = bleActive ? "Hentikan pencarian" : "Cari perangkat";
    bleScan.setAttribute("aria-pressed", String(bleActive));
    setText(bleStatus, bleActive ? "Mencari perangkat Bluetooth…" : "");
  }
  async function setBle(on) {
    if (on === bleActive) return;
    bleActive = on;
    renderBleButton();
    try {
      await ipc.invoke("ble_browse", { on });
    } catch (e) {
      if (on) bleActive = false; // gagal menyala: engine tidak memindai
      if (alive) { if (on) setText(bleError, bleErrorText(e)); renderBleButton(); }
    }
  }
  function toggleBle() {
    setText(bleError, "");
    return setBle(!bleActive);
  }
  const stopBle = () => (bleActive ? setBle(false) : undefined);

  // ---- LAN: penemuan otomatis sejak panel dipasang, apa pun visibilitasnya; berhenti saat unmount ----
  let lanOn = false;
  function reportLanError(message) {
    discovery.error = message;
    setText(lanError, message);
    lanRetry.hidden = lanError.hidden;
    lanErrBox.hidden = lanError.hidden;
    lanEmpty.hidden = !current || lanList.children.length > 0 || !!message;
    discovery.dispatchEvent(new Event("change"));
  }
  function startLan() {
    lanOn = true;
    reportLanError("");
    ipc.invoke("lan_browse", { on: true }).catch((e) => {
      if (alive) reportLanError(`Pencarian jaringan lokal gagal. ${errorText(e)}`);
    });
  }
  discovery.retry = startLan;
  // Visibilitas hanya memengaruhi BLE (pindai Bluetooth berhenti saat panel tersembunyi atau experimental.ble mati).
  function syncVisibility() {
    if (!visible() || !bleEnabled()) {
      stopBle();
      setText(bleError, "");
    }
  }

  async function checkManual() {
    const p = readManual();
    if (!p.ok) return showError(p.message);
    await diagnose(p.canonical);
  }

  async function pairManual() {
    const p = readManual();
    if (!p.ok) return showError(p.message);
    const peer = (current?.peers ?? []).find((x) => x.id === peerSelect.value);
    if (peer && manualLimitReached(peer, p.canonical)) return showError(LIMIT_MESSAGE);
    await pair(p.canonical);
  }

  // Alamat kandidat -> bentuk kanonis; tidak sah = galat tanpa invoke.
  // Kandidat beralamat lebih dari satu: pengguna bisa memilih alamat lain bila yang pertama gagal.
  // sumber|nama -> alamat pilihan (satu per kandidat). Kandidat bernama sama (mis. HostName
  // Tailscale) punya alamat berbeda, jadi pilihan dipulihkan dari alamat yang masih ada di
  // daftar kandidat itu; alamat baru dari discovery tidak menghapus pilihan yang masih ada.
  // Saat diklik, nilai <select> baris itu sendiri yang dipakai.
  const chosenAddr = new Map();
  function addressPicker(c) {
    const list = sortAddresses(c.addresses);
    if (list.length < 2) return null;
    const key = `${c.source}|${c.name}`;
    const sel = h("select", { "data-field": "candidate-address", "aria-label": `Alamat untuk ${c.name}` });
    for (const a of list) { const o = h("option", { value: a }, a); sel.append(o); }
    sel.value = (chosenAddr.get(key) ?? []).find((a) => list.includes(a)) ?? list[0];
    sel.addEventListener("change", () => chosenAddr.set(key, [...(chosenAddr.get(key) ?? []).filter((a) => !list.includes(a)), sel.value]));
    return sel;
  }
  function candidateAddr(c, sel) {
    const list = sortAddresses(c.addresses);
    const first = sel && list.includes(sel.value) ? sel.value : list[0];
    if (!first) { showError("Perangkat ini belum punya alamat."); return null; }
    const p = parseManual(first, current?.me?.port || DEFAULT_PORT);
    if (!p.ok) { showError(`${first}: ${p.message}`); return null; }
    return p.canonical;
  }

  function bleRow(c) {
    const li = h("li", { "data-candidate": c.name, "data-cand-addrs": c.ble_id ?? "" });
    li.append(h("span", { "data-role": "name" }, c.name));
    if (c.rssi != null) li.append(h("span", { "data-role": "rssi" }, ` ${c.rssi} dBm`));
    if (c.paired_hint) li.append(h("span", { "data-role": "paired" }, "Sudah dipasangkan"));
    li.append(rowButton("pair", c.paired_hint ? "Pasangkan ulang" : "Pasangkan", () => {
      setText(bleError, "");
      return pairEndpoint({ type: "ble", value: c.ble_id }, bleStatus).catch((e) => { if (alive) setText(bleError, bleErrorText(e)); });
    }));
    return li;
  }

  // Daftar kandidat dibangun ulang saat discovery berubah: kembalikan fokus ke kontrol yang
  // sama pada kandidat yang sama (nama sama dan masih berbagi alamat/ID BLE, tepat satu).
  function keepFocus(list, rebuild) {
    const a = doc.activeElement;
    const row = a && list.contains(a) ? Array.from(list.children).find((r) => r.contains(a)) : null;
    const ctl = row && (a.getAttribute("data-action") ? ["data-action", a.getAttribute("data-action")]
      : a.getAttribute("data-field") ? ["data-field", a.getAttribute("data-field")] : null);
    rebuild();
    if (!ctl) return;
    const was = new Set((row.getAttribute("data-cand-addrs") ?? "").split(",").filter(Boolean));
    const hits = Array.from(list.children).filter((r) => r.getAttribute("data-candidate") === row.getAttribute("data-candidate")
      && (r.getAttribute("data-cand-addrs") ?? "").split(",").some((x) => was.has(x)));
    const next = hits.length === 1 ? hits[0].querySelector(`[${ctl[0]}="${ctl[1]}"]`) : null;
    (next && !next.hasAttribute("disabled") ? next : list.closest?.("section")?.querySelector("h3"))?.focus?.();
  }

  function candidateRow(c, withTry) {
    const li = h("li", { "data-candidate": c.name, "data-cand-addrs": sortAddresses(c.addresses).join(",") });
    li.append(h("span", { "data-role": "name" }, c.name), h("span", { "data-role": "addr" }, ` ${(c.addresses ?? []).join(", ")}`));
    const pickAddr = addressPicker(c);
    if (pickAddr) li.append(pickAddr);
    const addrOf = () => candidateAddr(c, pickAddr);
    if (c.paired_hint) li.append(h("span", { "data-role": "paired" }, "Sudah dipasangkan"));
    if (withTry) {
      li.append(rowButton("try", "Periksa koneksi", () => act(async () => { const a = addrOf(); if (a) await diagnose(a); })));
    }
    li.append(rowButton("pair", c.paired_hint ? "Pasangkan ulang" : "Pasangkan", () => act(async () => { const a = addrOf(); if (a) await pair(a); })));
    return li;
  }

  // ---- diagnosis bertahap ----
  function renderDiagnosis(steps) {
    const rows = (steps ?? []).map((s) => {
      const row = h("div", { "data-step": s.name, "data-status": s.status });
      row.append(
        h("span", { "data-role": "label" }, STEP_LABEL[s.name] ?? s.name),
        h("span", { "data-role": "result" }, ` ${STATUS_TEXT[s.status] ?? s.status}`),
      );
      if (s.status === "failed") {
        const { message, advice } = splitDetail(s.detail);
        row.append(h("p", { "data-role": "message" }, message));
        if (advice) row.append(h("p", { "data-role": "advice" }, advice));
      } else if (s.detail) {
        row.append(h("span", { "data-role": "detail" }, ` ${s.detail}`));
      }
      return row;
    });
    diagEl.replaceChildren(h("h3", {}, `Hasil pemeriksaan ${lastEndpoint}`), ...rows);
    diagEl.hidden = false;
  }

  const offDiag = ipc.listen(ipc.EVENTS.diagnosis, (p) => {
    if (!alive || lastEndpoint === null || p?.endpoint !== lastEndpoint) return;
    renderDiagnosis(p.steps);
  });

  // ---- render dari state ----
  function renderSupport(el, route) {
    const os = ctx.os ?? localOs();
    // Tanpa OS dikenal, supportFor mencocokkan semua OS; lebih aman anggap belum terverifikasi.
    setText(el, os ? supportFor(current?.support, { os, route }) : LABEL_UNVERIFIED);
  }

  function render() {
    const s = current;
    addresses.update(s?.me);
    renderSupport(lan.support, "lan");
    renderSupport(manual.support, "lan");
    renderSupport(ts.support, "tailscale");
    renderSupport(ble.support, "ble");
    ble.s.hidden = !bleEnabled();
    const shown = ble.s.hidden ? [lan, manual, ts] : [lan, manual, ts, ble];
    const label = lan.support.textContent;
    const shared = label && shown.every((part) => part.support.textContent === label);
    setText(commonSupport, shared ? label : "");
    if (shared) for (const part of shown) part.support.hidden = true;

    const cands = s?.candidates ?? [];
    const lanCandidates = cands.filter((c) => c.source === "lan");
    const nextLanSig = JSON.stringify(lanCandidates);
    if (nextLanSig !== lanSig) {
      lanSig = nextLanSig;
      keepFocus(lanList, () => lanList.replaceChildren(...lanCandidates.map((c) => candidateRow(c, false))));
      if (discovery.error && lanCandidates.length) reportLanError("");
    }
    lanEmpty.hidden = !s || lanCandidates.length > 0 || !lanError.hidden;
    const tsCandidates = cands.filter((c) => c.source === "tailscale");
    const nextTsSig = JSON.stringify(tsCandidates);
    if (nextTsSig !== tsSig) {
      tsSig = nextTsSig;
      keepFocus(tsList, () => tsList.replaceChildren(...tsCandidates.map((c) => candidateRow(c, true))));
    }
    const bleCandidates = cands.filter((c) => c.source === "ble" && c.ble_id);
    const nextBleSig = JSON.stringify(bleCandidates);
    if (nextBleSig !== bleSig) {
      bleSig = nextBleSig;
      keepFocus(bleList, () => bleList.replaceChildren(...bleCandidates.map(bleRow)));
    }
    syncVisibility();

    // pilihan perangkat: bangun ulang hanya bila daftar berubah, pertahankan pilihan.
    const peers = s?.peers ?? [];
    const key = peers.map((p) => `${p.id}|${p.name}`).join("\n");
    if (key !== peersKey) {
      peersKey = key;
      const prev = peerSelect.value;
      const opt = (v, t) => h("option", { value: v }, t);
      peerSelect.replaceChildren(opt("", "Perangkat baru"), ...peers.map((p) => opt(p.id, p.name)));
      peerSelect.value = peers.some((p) => p.id === prev) ? prev : "";
    }

    const t = s?.me?.tailscale;
    const st = t?.state ?? "unknown";
    tsExplain.hidden = st !== "running";
    tsStatus.textContent = TS_TEXT[st] ?? TS_TEXT.unknown;
    tsStatus.setAttribute("data-state", st);
    setText(tsDetail, typeof t?.detail === "string" ? t.detail : "");
    tsDetails.hidden = tsDetail.hidden;
    setText(tsAdvice, st === "absent" ? TS_ABSENT_ADVICE : "");
    const addrs = t?.addresses ?? [];
    const ips = addrs.filter(isIpLiteral);
    const names = addrs.filter((a) => !isIpLiteral(a));
    setText(tsIps, ips.length ? `IP Tailscale perangkat ini: ${ips.join(", ")}` : "");
    setText(tsName, names.length ? `Nama MagicDNS: ${names.join(", ")}` : "");
  }

  // Sinyal visibilitas: shell (app.js) menyembunyikan panel lewat atribut `hidden` pada root ini.
  let stopWatch;
  if (typeof globalThis.MutationObserver === "function") {
    const mo = new globalThis.MutationObserver(syncVisibility);
    mo.observe(root, { attributes: true, attributeFilter: ["hidden"] });
    stopWatch = () => mo.disconnect();
  } else {
    // Tanpa MutationObserver (DOM tiruan): bungkus setAttribute/removeAttribute pada root.
    for (const m of ["setAttribute", "removeAttribute"]) {
      const orig = root[m];
      root[m] = function (...a) { const r = orig.apply(this, a); syncVisibility(); return r; };
    }
    stopWatch = () => { delete root.setAttribute; delete root.removeAttribute; };
  }

  current = ctx.state?.get?.() ?? null;
  render();
  startLan();

  return {
    update(state) {
      if (!alive) return;
      current = state;
      render();
    },
    unmount() {
      if (!alive) return;
      const wasLan = lanOn;
      const wasBle = bleActive;
      alive = false;
      delete discovery.retry;
      stopWatch();
      offDiag();
      for (const [el, type, fn] of bound) el.removeEventListener(type, fn);
      bound.length = 0;
      if (wasLan) ipc.invoke("lan_browse", { on: false }).catch(() => {});
      if (wasBle) ipc.invoke("ble_browse", { on: false }).catch(() => {});
      root.replaceChildren();
    },
  };
}

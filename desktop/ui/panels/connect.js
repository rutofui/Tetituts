import { element } from "../lib/dom.js";
import { deviceLabel } from "../lib/device-label.js";
import { LABEL_NOT_IN_BUILD, LABEL_UNVERIFIED, availableBackends, localOs, supportFor } from "../lib/support.js";

// ---- Validasi alamat: port JS setia dari src/routes.rs (valid_host, RouteTarget::parse_input). ----
export const DEFAULT_PORT = 24832;
export const LIMIT_MESSAGE =
  "This device already has 8 manual addresses. Remove one before adding another.";

// Report each RouteParseError in terms of what the user can enter.
const PARSE_MESSAGES = {
  Empty: "Enter an address",
  MissingPort: "Include a port in host:port format",
  BadPort: "Enter a port from 1 to 65535",
  BadHost: "Enter a valid hostname. Put IPv6 addresses in square brackets, as in [::1]:24832",
  BadAddress: "Enter a valid IP address in square brackets",
  BadBleId: "Enter a BLE ID from 1 to 64 bytes without spaces or control characters",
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

// Teks saran persis netdiag::advice_for (src/netdiag.rs); tes menjaga kesamaannya dengan Rust.
const ADV_TS = "Make sure Tailscale is running on both devices and check the destination firewall and tailnet ACL for the app's port.";
const ADV_LAN = "Make sure Tetituts is running and listening on the destination device, the firewall allows the app's port, and the address and port are correct. Try using the IP address directly.";
const withTail = (head) => [`${head} ${ADV_LAN}`, `${head} ${ADV_TS}`];
export const NETDIAG_ADVICE = [
  "Invalid address. Enter an IP address or hostname, with a port if needed (for example, 192.168.1.10:24832).",
  "The name could not be resolved. Check the spelling, make sure MagicDNS is enabled for Tailscale names, or use the IP address.",
  "The name resolved to no addresses. Check the DNS records or use the IP address.",
  ...withTail("The connection timed out. The destination did not respond."),
  ...withTail("The destination refused the connection. Tetituts may be stopped or the port may be closed."),
  ...withTail("There is no route to the destination."),
  ...withTail("The destination reset the connection."),
  "A local policy or firewall blocked the connection. Check the app's network permissions and the firewall on this device.",
  "The secure handshake failed. Make sure a compatible version of Tetituts is listening on this port.",
  "The destination device's identity is unrecognized. Pair it, or pair it again if its identity changed.",
  ...withTail("Unknown error."),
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
  belum_tersedia: "This feature is unavailable in this version.",
};
export function errorText(e) {
  if (e && ERROR_TEXT[e.code]) return ERROR_TEXT[e.code];
  return String(e?.message ?? e ?? "Unknown error");
}

// Perangkat dan Koneksi mengamati satu pencarian LAN milik shell.
export function lanDiscovery(ctx) {
  return ctx.lanDiscovery ??= new EventTarget();
}

export function localAddressList(doc, notify) {
  const root = doc.createElement("div");
  root.setAttribute("class", "local-addresses");
  const title = doc.createElement("strong");
  title.textContent = "This computer’s addresses";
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
      input.setAttribute("aria-label", "This computer’s LAN address");
      input.value = address;
      const copy = doc.createElement("button");
      copy.setAttribute("type", "button");
      copy.setAttribute("aria-label", `Copy address ${address}`);
      copy.textContent = "Copy address";
      copy.addEventListener("click", async () => {
        try {
          await doc.defaultView.navigator.clipboard.writeText(address);
        } catch {
          input.focus();
          input.select();
          try {
            if (doc.execCommand?.("copy")) {
              notify?.("This computer’s address was copied.");
              return;
            }
          } catch { /* WebView membatasi akses papan klip; alamat tetap terpilih. */ }
          notify?.("Address selected. Use the Copy shortcut to copy it.");
          return;
        }
        notify?.("This computer’s address was copied.");
      });
      row.append(input, copy);
      root.append(row);
    }
  }
  return { root, update };
}

// ---- Tailscale ----
const TS_TEXT = {
  running: "Tailscale is running",
  stopped: "Tailscale is stopped or signed out",
  absent: "Tailscale was not found",
  unknown: "Tailscale status is unknown",
};
const TS_ABSENT_ADVICE = "Install Tailscale from tailscale.com/download, then sign in to your Tailscale network.";
const TS_EXPLAIN = "Connect both devices to the same Tailscale network, then pair them in Tetituts.";
const isIpLiteral = (s) => parseV4(s) !== null || parseV6(s) !== null;

const STEP_LABEL = { resolve: "Address lookup", tcp: "TCP connection", tls: "Secure connection (TLS)", trust: "Device identity" };
const STATUS_TEXT = { ok: "Succeeded", failed: "Failed", skipped: "Skipped" };
const OWN_ADDRESS = "That is this computer’s own address. Enter the other computer’s address.";
const PAIR_SENT = "Pairing request sent. If no code appears, select Allow pairing on the other computer and try again.";
const PAIR_CLOSED = "Select Allow pairing on the other computer, then select Pair again.";
export const PAIR_EXPIRED = "The pairing code expired. Select Allow pairing on the receiving device and compare the new code on both devices.";
const STEPS = [
  "Open Tetituts on both computers, on the same Wi-Fi or wired network.",
  "On the computer you want to add, select Allow pairing.",
  "Here, select Pair next to its name and check that both screens show the same code.",
];

export function mount(root, ctx) {
  const doc = root.ownerDocument;
  const { ipc } = ctx;
  const bound = []; // [el, type, fn] untuk dilepas saat unmount
  let alive = true;
  let current = null; // AppState terakhir
  let lastEndpoint = null; // endpoint diagnosis terakhir diminta
  let pairedSig = null;
  let lanSig = null;
  let tsSig = null;
  let bleSig = null;

  const h = element.bind(null, doc);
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
  const lan = section("lan", "Computers on this network");
  const discovery = lanDiscovery(ctx);
  const addresses = localAddressList(doc, ctx.notify);
  const lanError = h("p", { "data-role": "lan-error", role: "alert" });
  lanError.hidden = true;
  const lanRetry = button("lan-retry", "Try again", () => startLan());
  lanRetry.hidden = true;
  const lanErrBox = h("div", { class: "connect-lan-err" });
  lanErrBox.append(lanError, lanRetry);
  lanErrBox.hidden = true;
  const lanList = h("ul", { "data-role": "lan-list" });
  const lanEmpty = h("p", { "data-role": "lan-empty" },
    "Searching for computers on this network… Nothing yet? Connect both computers to the same Wi-Fi or wired network. On the target computer, open Tetituts and turn on “Accept incoming connections” in Settings.");
  const lanManual = button("show-manual", "Enter address instead", () => { showManual(); hostInput.focus?.(); });
  const showLanEmpty = (show) => { lanEmpty.hidden = lanManual.hidden = !show; };
  lan.s.append(lanErrBox, lanEmpty, lanManual, lanList);

  // Peer terpasang yang sedang luring: sambungkan lagi tanpa memasangkan ulang.
  const paired = h("section", { "data-section": "paired" });
  const pairedList = h("ul", { "data-role": "paired-list" });
  paired.append(h("h3", { tabindex: "-1" }, "Paired computers"), pairedList);
  paired.hidden = true;

  // Komputer ini: tanpa label dukungan, tidak ikut logika label bersama.
  const me = h("section", { "data-section": "me" });
  const meName = h("p", { "data-role": "me-name" });
  const meHint = h("p", { "data-role": "pairing-hint" }, "To add this computer from another one, select Allow pairing here first.");
  const meOpen = h("p", { "data-role": "pairing-open", role: "status" });
  const meOff = h("p", { "data-role": "listening-off" }, "Incoming connections are off.");
  const allowBtn = button("pairing-open", "Allow pairing", () => act(() => ipc.invoke("pairing_open", undefined)));
  const stopBtn = button("pairing-close", "Stop", () => act(() => ipc.invoke("pairing_close", undefined)));
  const settingsBtn = button("settings", "Open Settings", () => ctx.show("settings"));
  const meActions = h("div", { class: "connect-actions" });
  meActions.append(allowBtn, stopBtn, settingsBtn);
  me.append(h("h3", {}, "This computer"), meName, meHint, meOpen, meOff, meActions, addresses.root);

  // Alamat manual: tanpa <h3>; <summary> menjadi judulnya.
  const manual = { s: h("section", { "data-section": "manual" }), support: h("p", { "data-role": "support" }) };
  manual.support.hidden = true;
  const manualBox = h("details");
  const showManual = () => manualBox.setAttribute("open", "");
  const hostInput = h("input", {
    type: "text", "data-field": "host", placeholder: "192.168.1.20", spellcheck: "false", autocapitalize: "none",
    "aria-describedby": "connect-host-hint",
  });
  hostInput.value = "";
  on(hostInput, "keydown", (e) => { if (e.key === "Enter") { e.preventDefault?.(); act(pairManual, manualBox); } });
  on(hostInput, "input", () => hostInput.removeAttribute("aria-invalid"));
  const hostLabel = h("label", {}, "Address of the other computer");
  hostLabel.append(hostInput);
  const fields = h("div", { class: "connect-fields" });
  fields.append(hostLabel);
  const hostHint = h("p", { "data-role": "host-hint", id: "connect-host-hint" });
  const actions = h("div", { class: "connect-actions" });
  actions.append(
    button("pair", "Pair", () => act(pairManual, manualBox)),
    button("check", "Check connection", () => act(checkManual, manualBox)),
  );
  manualBox.append(h("summary", {}, "Not listed? Connect by address"), fields, hostHint, actions);
  manual.s.append(manual.support, manualBox);

  const ts = section("tailscale", "Tailscale");
  const tsStatus = h("p", { "data-role": "ts-status" });
  const tsDetail = h("p", { "data-role": "ts-detail" });
  const tsDetails = h("details");
  tsDetails.append(h("summary", {}, "Check details"), tsDetail);
  const tsAdvice = h("p", { "data-role": "ts-advice" });
  const tsExplain = h("p", { "data-role": "ts-explain" }, TS_EXPLAIN);
  const tsIps = h("p", { "data-role": "ts-ips" });
  const tsName = h("p", { "data-role": "ts-name" });
  const tsList = h("ul", { "data-role": "ts-list" });
  for (const e of [tsDetail, tsAdvice, tsIps, tsName]) e.hidden = true;
  ts.s.append(
    tsStatus, tsAdvice, tsIps, tsName, tsDetails,
    tsExplain,
    button("ts-probe", "Check Tailscale", () => act(() => ipc.invoke("tailscale_probe", {}))),
    tsList,
  );

  const ble = section("ble", "Bluetooth");
  const bleStatus = h("p", { "data-role": "ble-status", role: "status", "aria-live": "polite" });
  const bleError = h("p", { "data-role": "ble-error", role: "alert" });
  const bleList = h("ul", { "data-role": "ble-list" });
  bleStatus.hidden = true;
  bleError.hidden = true;
  const bleScan = button("ble-scan", "Find devices", () => toggleBle());
  ble.s.append(
    h("p", { "data-role": "experimental" }, "Experimental features"),
    bleScan, bleStatus, bleError, bleList,
  );
  ble.s.hidden = true;

  const diagEl = h("div", { "data-role": "diagnosis", "aria-live": "polite" });
  diagEl.hidden = true;

  const head = h("div", { class: "connect-head" });
  head.append(h("h2", {}, "Connections"), commonSupport);
  const steps = h("ol", { "data-role": "steps" });
  steps.append(...STEPS.map((t) => h("li", {}, t)));
  const leftCol = h("div", { class: "connect-col" });
  leftCol.append(lan.s, paired, diagEl, manual.s);
  const rightCol = h("div", { class: "connect-col" });
  rightCol.append(me, ts.s, ble.s);
  const grid = h("div", { class: "connect-grid" });
  grid.append(leftCol, rightCol);
  const messages = h("div", { class: "connect-messages" });
  messages.append(errorEl, statusEl);
  root.append(head, steps, messages, grid);

  // ---- aksi ----
  function showError(msg) { setText(errorEl, msg); }
  // Galat dan status tampil di atas kisi; aksi formulir manual (di dasar kolom) menampilkannya
  // di bawah tombolnya sendiri (`where`).
  async function act(fn, where = messages) {
    where.append(errorEl, statusEl);
    showError("");
    setText(statusEl, "");
    try {
      await fn();
    } catch (e) {
      if (alive) showError(errorText(e));
    }
  }

  /** Alamat kanonis dari kolom manual, atau null setelah menampilkan galat (tanpa invoke). */
  function manualTarget() {
    const self = current?.me;
    let p = parseManual(hostInput.value, self?.port || DEFAULT_PORT);
    const own = [...(self?.addresses ?? []), ...(self?.tailscale?.addresses ?? [])];
    if (p.ok && own.some((a) => parseManual(a, self.port || DEFAULT_PORT).canonical === p.canonical)) p = { ok: false, message: OWN_ADDRESS };
    if (p.ok) { hostInput.removeAttribute("aria-invalid"); return p.canonical; }
    hostInput.setAttribute("aria-invalid", "true");
    showError(p.message);
    return null;
  }

  async function diagnose(canonical) {
    lastEndpoint = canonical;
    diagEl.replaceChildren(h("p", { "data-role": "diag-pending" }, `Checking ${canonical}…`));
    diagEl.hidden = false;
    showManual();
    try {
      await ipc.invoke("diagnose", { endpoint: canonical }); // string, bukan objek (K-5)
    } catch (e) {
      lastEndpoint = null; // jangan biarkan "Memeriksa ..." menggantung; act menampilkan galatnya
      diagEl.hidden = true;
      throw e;
    }
  }

  // Percobaan pairing terakhir dari panel ini; hasilnya datang lewat event pairing_result.
  let pairing = null; // { attempt, address (null untuk BLE), statusTarget, errorTarget }
  let pairWait = 0; // pair_with yang belum dijawab
  const early = []; // hasil yang tiba sebelum jawaban pair_with membawa nomor percobaannya
  async function pairEndpoint(endpoint, statusTarget = statusEl, errorTarget = errorEl) {
    pairWait++;
    let reply;
    try {
      reply = await ipc.invoke("pair_with", { endpoint });
    } finally {
      pairWait--;
    }
    if (!alive) return;
    setText(statusTarget, PAIR_SENT);
    pairing = { attempt: reply?.attempt, address: endpoint.type === "ip" ? endpoint.value : null, statusTarget, errorTarget };
    const seen = early.find((ev) => ev.attempt === pairing.attempt);
    if (!pairWait) early.length = 0;
    if (seen) onPairing(seen);
  }
  const pair = (canonical) => pairEndpoint({ type: "ip", value: canonical });
  function onPairing(ev) {
    if (!alive || ev?.type !== "pairing_result") return;
    if (pairWait) early.push(ev);
    if (!pairing || ev.attempt !== pairing.attempt) return;
    const { address, statusTarget, errorTarget } = pairing;
    pairing = null;
    // Hasil untuk formulir manual yang sempat dilipat: buka lagi agar terlihat.
    if (manualBox.contains(statusTarget)) showManual();
    if (ev.ok) return setText(statusTarget, "Paired.");
    setText(statusTarget, "");
    if (ev.why === "target_window_closed") return setText(errorTarget, PAIR_CLOSED);
    if (ev.why === "expired") return setText(errorTarget, PAIR_EXPIRED);
    // Ditolak pengguna: jaringannya baik, diagnosis hanya akan menyesatkan.
    if (ev.why === "rejected") return setText(errorTarget, "Pairing was declined.");
    setText(errorTarget, address ? `Could not pair with ${address}.` : "Could not pair with this device.");
    if (address) diagnose(address).catch(() => {});
  }
  const offPairing = ipc.listen(ipc.EVENTS.pairing, onPairing);

  // ---- BLE: pindai hanya selagi panel terlihat dan experimental.ble hidup ----
  let bleActive = false; // ble_browse(true) sudah diterima engine
  const bleEnabled = () => !!current?.settings?.experimental?.ble && availableBackends(current?.support, ctx.os).ble;
  function bleErrorText(e) {
    if (e?.code !== "belum_tersedia") return errorText(e);
    if (ble.support.textContent === LABEL_NOT_IN_BUILD) return "This build of Tetituts does not include Bluetooth.";
    return "Bluetooth is unavailable. Turn it on in Settings, then restart Tetituts.";
  }
  const visible = () => alive && !root.hasAttribute("hidden");
  function renderBleButton() {
    bleScan.textContent = bleActive ? "Stop searching" : "Find devices";
    bleScan.setAttribute("aria-pressed", String(bleActive));
    setText(bleStatus, bleActive ? "Searching for Bluetooth devices…" : "");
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
    showLanEmpty(current && lanList.children.length === 0 && !message);
    if (message) showManual();
    discovery.dispatchEvent(new Event("change"));
  }
  function startLan() {
    lanOn = true;
    reportLanError("");
    ipc.invoke("lan_browse", { on: true }).catch((e) => {
      if (alive) reportLanError(`Local network discovery failed. ${errorText(e)}`);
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
    const a = manualTarget();
    if (a) await diagnose(a);
  }

  async function pairManual() {
    const a = manualTarget();
    if (a) await pair(a);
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
    const sel = h("select", { "data-field": "candidate-address", "aria-label": `Address for ${c.name}` });
    for (const a of list) { const o = h("option", { value: a }, a); sel.append(o); }
    sel.value = (chosenAddr.get(key) ?? []).find((a) => list.includes(a)) ?? list[0];
    sel.addEventListener("change", () => chosenAddr.set(key, [...(chosenAddr.get(key) ?? []).filter((a) => !list.includes(a)), sel.value]));
    return sel;
  }
  function candidateAddr(c, sel) {
    const list = sortAddresses(c.addresses);
    const first = sel && list.includes(sel.value) ? sel.value : list[0];
    if (!first) { showError("This device has no address yet."); return null; }
    const p = parseManual(first, current?.me?.port || DEFAULT_PORT);
    if (!p.ok) { showError(`${first}: ${p.message}`); return null; }
    return p.canonical;
  }

  function bleRow(c) {
    const li = h("li", { "data-candidate": c.name, "data-cand-addrs": c.ble_id ?? "" });
    li.append(h("span", { "data-role": "name" }, c.name));
    if (c.rssi != null) li.append(h("span", { "data-role": "rssi" }, ` ${c.rssi} dBm`));
    if (c.paired_hint) li.append(h("span", { "data-role": "paired" }, "Already paired"));
    li.append(rowButton("pair", c.paired_hint ? "Pair again" : "Pair", () => {
      setText(bleError, "");
      return pairEndpoint({ type: "ble", value: c.ble_id }, bleStatus, bleError).catch((e) => { if (alive) setText(bleError, bleErrorText(e)); });
    }));
    return li;
  }

  // Daftar kandidat dibangun ulang saat discovery berubah: kembalikan fokus ke kontrol yang
  // sama pada kandidat yang sama (nama sama dan masih berbagi alamat/ID BLE, tepat satu);
  // baris peer terpasang dikenali dari data-peer.
  function keepFocus(list, rebuild) {
    const a = doc.activeElement;
    const row = a && list.contains(a) ? Array.from(list.children).find((r) => r.contains(a)) : null;
    const ctl = row && (a.getAttribute("data-action") ? ["data-action", a.getAttribute("data-action")]
      : a.getAttribute("data-field") ? ["data-field", a.getAttribute("data-field")] : null);
    rebuild();
    if (!ctl) return;
    const was = new Set((row.getAttribute("data-cand-addrs") ?? "").split(",").filter(Boolean));
    const peer = row.getAttribute("data-peer");
    const hits = Array.from(list.children).filter((r) => (peer ? r.getAttribute("data-peer") === peer
      : r.getAttribute("data-candidate") === row.getAttribute("data-candidate")
        && (r.getAttribute("data-cand-addrs") ?? "").split(",").some((x) => was.has(x))));
    const next = hits.length === 1 ? hits[0].querySelector(`[${ctl[0]}="${ctl[1]}"]`) : null;
    (next && !next.hasAttribute("disabled") ? next : list.closest?.("section")?.querySelector("h3"))?.focus?.();
  }

  function candidateRow(c, withTry) {
    const li = h("li", { "data-candidate": c.name, "data-cand-addrs": sortAddresses(c.addresses).join(",") });
    const pickAddr = addressPicker(c);
    li.append(h("span", { "data-role": "name" }, c.name));
    // Pemilih alamat sudah menampilkan semua alamat: jangan cetak dua kali.
    li.append(pickAddr ?? h("span", { "data-role": "addr" }, ` ${(c.addresses ?? []).join(", ")}`));
    const addrOf = () => candidateAddr(c, pickAddr);
    if (c.paired_hint) li.append(h("span", { "data-role": "paired" }, "Already paired"));
    if (withTry) {
      li.append(rowButton("try", "Check connection", () => act(async () => { const a = addrOf(); if (a) await diagnose(a); })));
    }
    li.append(rowButton("pair", c.paired_hint ? "Pair again" : "Pair", () => act(async () => { const a = addrOf(); if (a) await pair(a); })));
    return li;
  }

  function pairedRow(p) {
    const li = h("li", { "data-peer": p.id });
    li.append(
      h("span", { "data-role": "name" }, p.name),
      h("span", { "data-role": "peer-status" }, p.connecting ? "Trying to connect…" : p.last_error || "Offline"),
    );
    // Alamat pertama yang bukan BLE; awalan "last:" (alamat ingatan) dibuang.
    const first = (p.addresses ?? []).map((a) => a.replace(/^last:/, "")).find((a) => !a.startsWith("ble://"));
    const addr = parseManual(first, current?.me?.port || DEFAULT_PORT);
    if (addr.ok) li.append(rowButton("try", "Check connection", () => act(() => diagnose(addr.canonical))));
    li.append(rowButton("connect", "Connect", () => act(() => ipc.invoke("peer_connect", { peer: p.id }))));
    for (const b of li.querySelectorAll("button")) b.setAttribute("aria-label", `${b.textContent} to ${p.name}`);
    return li;
  }

  // ---- diagnosis bertahap ----
  let recheckFocus = false; // "Check again" diklik: kembalikan fokus ke tombol hasil berikutnya
  function renderDiagnosis(steps) {
    steps = steps ?? [];
    const rows = steps.map((s) => {
      const row = h("div", { "data-step": s.name, "data-status": s.status });
      row.append(
        h("span", { "data-role": "label" }, STEP_LABEL[s.name] ?? s.name),
        h("span", { "data-role": "result" }, ` ${STATUS_TEXT[s.status] ?? s.status}`),
      );
      if (s.status === "failed") {
        const { message, advice } = splitDetail(s.detail);
        row.append(h("p", { "data-role": "message" }, message));
        if (advice) row.append(h("p", { "data-role": "advice" }, advice));
      } else if (s.detail && s.status !== "skipped") { // detail langkah dilewati hanya mengulang "Skipped"
        row.append(h("span", { "data-role": "detail" }, ` ${s.detail}`));
      }
      return row;
    });
    const endpoint = lastEndpoint;
    const failed = steps.find((s) => s.status === "failed");
    const kids = [h("p", { "data-role": "verdict", "data-state": failed ? "failed" : "ok" },
      failed ? `Could not reach ${endpoint}.` : `${endpoint} is reachable. You can pair.`)];
    const advice = failed ? splitDetail(failed.detail).advice : "";
    if (advice) kids.push(h("p", { "data-role": "verdict-advice" }, advice));
    const tech = h("details");
    tech.append(h("summary", {}, "Technical details"), ...rows);
    const again = rowButton("recheck", "Check again", () => { recheckFocus = true; return act(() => diagnose(endpoint)); });
    diagEl.replaceChildren(...kids, tech, again);
    diagEl.hidden = false;
    if (recheckFocus) again.focus?.();
    recheckFocus = false;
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

  // Jendela pairing komputer ini (cermin winOpen di devices.js). Kontrolnya tetap, hanya
  // disembunyikan bergantian, supaya fokus bisa dipindahkan ke tombol penggantinya.
  let openTimer = null;
  function renderMe() {
    const s = current;
    const until = s?.pairing?.open_until;
    const open = until != null && until > Date.now();
    const listening = s?.me?.listening !== false;
    const swap = doc.activeElement === (open ? allowBtn : stopBtn);
    setText(meName, s?.me?.name);
    const ready = open ? `Ready to pair. On the other computer, select Pair next to ${s?.me?.name || "this computer’s name"}.` : "";
    if (meOpen.textContent !== ready || meOpen.hidden !== !ready) setText(meOpen, ready);
    meHint.hidden = open || !listening;
    meOff.hidden = settingsBtn.hidden = open || listening;
    allowBtn.hidden = open;
    stopBtn.hidden = !open;
    if (listening) allowBtn.removeAttribute("disabled");
    else allowBtn.setAttribute("disabled", "");
    if (swap) (open ? stopBtn : allowBtn).focus?.();
    // Jendela berakhir tanpa snapshot baru: render ulang saat waktunya habis.
    clearTimeout(openTimer);
    openTimer = null;
    if (open) {
      openTimer = setTimeout(() => { if (alive) renderMe(); }, Math.min(until - Date.now() + 50, 2 ** 31 - 1));
      openTimer.unref?.();
    }
  }

  function render() {
    const s = current;
    addresses.update(s?.me);
    renderMe();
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
    showLanEmpty(s && lanCandidates.length === 0 && lanError.hidden);
    const offline = (s?.peers ?? []).filter((p) => !p.online).map((p) => ({ ...p, name: deviceLabel(s, p.id) }));
    const nextPairedSig = JSON.stringify(offline.map((p) => [p.id, p.name, !!p.connecting, p.last_error ?? "", p.addresses ?? [], s?.me?.port ?? 0]));
    if (nextPairedSig !== pairedSig) {
      pairedSig = nextPairedSig;
      keepFocus(pairedList, () => pairedList.replaceChildren(...offline.map(pairedRow)));
    }
    paired.hidden = offline.length === 0;
    // Baris terakhir hilang: fokus yang dipindah keepFocus ke judul kini tersembunyi.
    if (paired.hidden && paired.contains(doc.activeElement)) lan.s.querySelector("[tabindex]")?.focus?.();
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

    hostHint.textContent = `Shown under This computer on the other PC. Port ${s?.me?.port || DEFAULT_PORT} is used unless you add :port.`;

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
    setText(tsIps, ips.length ? `This device’s Tailscale IP addresses: ${ips.join(", ")}` : "");
    setText(tsName, names.length ? `MagicDNS names: ${names.join(", ")}` : "");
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
    showManual() {
      showManual();
      return hostInput;
    },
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
      offPairing();
      clearTimeout(openTimer);
      for (const [el, type, fn] of bound) el.removeEventListener(type, fn);
      bound.length = 0;
      if (wasLan) ipc.invoke("lan_browse", { on: false }).catch(() => {});
      if (wasBle) ipc.invoke("ble_browse", { on: false }).catch(() => {});
      root.replaceChildren();
    },
  };
}

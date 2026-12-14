import { utf8Length } from "./validation.js";

// ---- Validasi alamat: port JS setia dari src/routes.rs (valid_host, RouteTarget::parse_input). ----
export const DEFAULT_PORT = 24832;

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

/** ID kandidat BLE mengikuti routes::valid_ble_id. Batas dihitung dalam byte UTF-8. */
export function validBleId(id) {
  return typeof id === "string" && id.length > 0 && utf8Length(id) <= 64 &&
    !/[\p{White_Space}\p{Cc}]/u.test(id);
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
  return validPort(n) ? n : null;
}

/** Port bawaan sah = bilangan bulat 1..65535 (0 atau lainnya -> BadPort seperti nonzero_port). */
export const validPort = (p) => Number.isInteger(p) && p >= 1 && p <= 65535;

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
      if (!validPort(defaultPort)) return bad("BadPort");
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
    if (!validPort(defaultPort)) return bad("BadPort");
    return done(fmtV6(v6), defaultPort, `[${fmtV6(v6)}]:${defaultPort}`);
  }
  const v4whole = parseV4(input);
  if (v4whole) {
    if (!validPort(defaultPort)) return bad("BadPort");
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
    if (!validPort(defaultPort)) return bad("BadPort");
    port = defaultPort;
  }
  const v4 = parseV4(host);
  if (v4) return done(v4.join("."), port, `${v4.join(".")}:${port}`);
  if (!validHost(host)) return bad("BadHost");
  host = (host.endsWith(".") ? host.slice(0, -1) : host).toLowerCase();
  return done(host, port, `${host}:${port}`);
}

export const isIpLiteral = (s) => parseV4(s) !== null || parseV6(s) !== null;

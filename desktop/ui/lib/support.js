// Label AppState.support mengikuti hasil gerbang perangkat nyata.
export const LABEL_UNVERIFIED = "Not yet verified on real computers";
export const LABEL_NOT_BUILT = "No verified build for this operating system";
export const LABEL_NOT_DONE = "Unavailable on this operating system";
export const LABEL_NOT_IN_BUILD = "Unavailable in this build";

// While nothing has passed a hardware check, the same note on every control
// tells nobody what to do. Point out an unverified feature only once others
// have passed. Settings → Advanced always lists the full status.
export function supportNotice(support, label) {
  return label === LABEL_UNVERIFIED && !(support ?? []).some(c => c.status === "passed") ? null : label;
}

export function renderSupportLabel(node, label) {
  const pending = label === LABEL_UNVERIFIED;
  const text = pending ? "Not tested on this system yet" : label || "";
  if (node.textContent !== text) node.textContent = text;
  node.hidden = !label;
  if (pending) {
    const explanation = `${LABEL_UNVERIFIED}. Check this feature on both computers before relying on it.`;
    node.setAttribute("role", "note");
    node.setAttribute("tabindex", "0");
    node.setAttribute("aria-label", explanation);
    node.setAttribute("data-tooltip", explanation);
  } else {
    for (const attr of ["role", "tabindex", "aria-label", "data-tooltip"]) node.removeAttribute(attr);
  }
}
/** Status sel yang ditulis desktop bila fitur Cargo-nya tidak ikut dikompilasi. */
export const STATUS_NOT_IN_BUILD = "not-in-build";
const STATUS_LABEL = {
  [STATUS_NOT_IN_BUILD]: LABEL_NOT_IN_BUILD,
  "not-implemented": LABEL_NOT_DONE,
  "not-compiled": LABEL_NOT_BUILT,
  "adapter-compiled": LABEL_NOT_BUILT,
};
const RANK = { [LABEL_UNVERIFIED]: 1, [LABEL_NOT_BUILT]: 2, [LABEL_NOT_DONE]: 3, [LABEL_NOT_IN_BUILD]: 4 };

function supportLabel(status) {
  if (status === "passed") return null;
  return STATUS_LABEL[status] ?? LABEL_UNVERIFIED;
}

/** A missing input backend must not disable a working file route. Only
 *  consider continuous drag when that capability was requested explicitly. */
export function supportFor(support, match) {
  const matched = (support ?? []).filter(
    (c) =>
      Object.entries(match).every(([k, v]) => v == null || c[k] === v) &&
      (match.feature != null || c.feature !== "drag_native"),
  );
  const cells = matched.filter(c => c.status !== STATUS_NOT_IN_BUILD);
  if (matched.length && !cells.length && (match.route || match.feature)) return LABEL_NOT_IN_BUILD;
  if (cells.length === 0) return LABEL_UNVERIFIED;
  let worst = null;
  for (const c of cells) {
    const l = supportLabel(c.status);
    if (l && (!worst || RANK[l] > RANK[worst])) worst = l;
  }
  return worst;
}

/** Deteksi OS lokal untuk matriks dukungan karena MeView tidak membawa OS. */
export function localOs(nav = globalThis.navigator) {
  const p = `${nav?.userAgentData?.platform ?? ""} ${nav?.platform ?? ""} ${nav?.userAgent ?? ""}`.toLowerCase();
  if (p.includes("mac")) return "macos";
  if (p.includes("win")) return "windows";
  if (p.includes("linux")) return "linux";
  return null;
}

// XWayland WebViews also report "Linux". The session selected in Rust is
// authoritative. Keep the navigator fallback for older IPC snapshots.
export function matrixOs(backends, fallback = localOs()) {
  return ({ x11: "linux", wayland: "linux_wayland", headless: "linux", macos: "macos", windows: "windows" })[backends?.session] ?? fallback;
}

export function sessionOs(backends, fallback) {
  const os = matrixOs(backends, fallback);
  return os === "linux_wayland" ? "linux" : os;
}

export function availableBackends(support = [], os = localOs(), backends) {
  const cells = support ?? [];
  const local = matrixOs(backends, os);
  const built = c => ["passed", "pending-validation", "adapter-compiled"].includes(c.status);
  const radio = cells.filter(c => c.route === "ble" && (!local || c.os === local));
  const drop = cells.filter(c => c.os === local && c.feature === "drop_zone" && c.route === "lan");
  return {
    drag: ["macos", "windows", "x11", "wayland"].includes(backends?.session) &&
      (!drop.length || drop.some(built)),
    ble: radio.length ? radio.some(built) : !backends,
    wayland: (backends ? backends.session === "wayland" : os === "linux") && cells.some(c => c.os === "linux_wayland" &&
      c.route === "lan" && c.feature === "capture" &&
      built(c)),
  };
}

export function bleProblem(status, incoming = false) {
  const action = incoming ? "receive Bluetooth connections" : "search over Bluetooth";
  switch (status) {
    case "unsupported": return incoming
      ? "This adapter cannot receive Bluetooth connections. Try searching from this computer instead."
      : "Bluetooth LE scanning is unavailable. Check the adapter or search from the other computer.";
    case "permission_denied": return `Allow Bluetooth access in system settings to ${action}, then retry.`;
    case "unavailable": return `Turn on Bluetooth to ${action}, then retry.`;
    case "interrupted": return `Bluetooth stopped. Check the adapter and retry to ${action}.`;
    case "failed": return `Could not ${action}. Check Bluetooth and retry.`;
    default: return "";
  }
}

// Advertising and scanning are independent. Never suggest switching roles
// when the adapter has just reported that both operations are unavailable.
export function bluetoothHint(radio) {
  if (!radio) return "Bluetooth could not start. Check the adapter and Bluetooth access, then choose Find computers in Connect a computer to retry.";
  const incoming = bleProblem(radio.advertising, true);
  const search = bleProblem(radio.scan);
  if (incoming && search) {
    if ([radio.scan, radio.advertising].includes("permission_denied"))
      return "Allow Bluetooth access in system settings and retry, or use the local network.";
    if ([radio.scan, radio.advertising].includes("unavailable"))
      return "Turn on Bluetooth and retry, or use the local network.";
    return "Bluetooth cannot search or receive connections. Check the adapter or use the local network.";
  }
  if (incoming) return incoming;
  const visible = radio.advertising === "active" ? "Discoverable. " : "";
  return visible + (search || "Open Connect a computer to find other computers.");
}

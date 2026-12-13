// Label AppState.support mengikuti hasil gerbang perangkat nyata.
export const LABEL_UNVERIFIED = "Unverified on physical devices";
export const LABEL_NOT_BUILT = "No verified build for this operating system";
export const LABEL_NOT_DONE = "Unavailable on this operating system";
export const LABEL_NOT_IN_BUILD = "Unavailable in this build";

// The visible badge is short. Its full status is available on focus, hover and
// through aria-describedby on the corresponding settings switch.
export function renderSupportLabel(node, label) {
  const experimental = label === LABEL_UNVERIFIED;
  const text = experimental ? "Experimental" : label || "";
  if (node.textContent !== text) node.textContent = text;
  node.hidden = !label;
  if (experimental) {
    const explanation = `Experimental. ${LABEL_UNVERIFIED}.`;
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

/** Ambil status terburuk dari sel yang cocok dengan `match`. Drag native hanya ikut
 *  bila ditanya langsung. Status tanpa build hanya berlaku untuk inkuiri rute BLE. */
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

/** Deteksi OS lokal untuk matriks dukungan karena MeView tidak membawa OS. */
export function localOs(nav = globalThis.navigator) {
  const p = `${nav?.userAgentData?.platform ?? ""} ${nav?.platform ?? ""} ${nav?.userAgent ?? ""}`.toLowerCase();
  if (p.includes("mac")) return "macos";
  if (p.includes("win")) return "windows";
  if (p.includes("linux")) return "linux";
  return null;
}

// The desktop marks omitted backends in its matrix. Older snapshots only
// signalled BLE exclusion. Wayland needs positive evidence of an input backend.
export function availableBackends(support = [], os = localOs()) {
  const cells = support ?? [];
  return {
    ble: !cells.some(c => c.route === "ble" && c.status === STATUS_NOT_IN_BUILD),
    wayland: os === "linux" && cells.some(c => c.os === "linux_wayland" &&
      c.route === "lan" && c.feature === "capture" &&
      ["passed", "pending-validation", "adapter-compiled"].includes(c.status)),
  };
}

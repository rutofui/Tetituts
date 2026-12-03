// Label AppState.support mengikuti hasil gerbang perangkat nyata.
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

function supportLabel(status) {
  if (status === "lulus") return null;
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

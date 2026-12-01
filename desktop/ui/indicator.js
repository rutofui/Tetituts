import { invoke, listen, EVENTS } from "./lib/ipc.js";
import { KEY_LABELS } from "./lib/keyboard.js";

/** Label chord untuk manusia, mis. "Ctrl+Option+Shift+Esc" (mac) atau "Ctrl+Alt+Shift+Esc". */
export function chordLabel(chord, mac = false) {
  if (!chord?.key) return "";
  const key = KEY_LABELS.get(chord.key) ?? chord.key;
  const parts = [];
  if (chord.ctrl) parts.push("Ctrl");
  if (chord.alt) parts.push(mac ? "Option" : "Alt");
  if (chord.shift) parts.push("Shift");
  if (chord.meta) parts.push(mac ? "Cmd" : /linux/i.test(globalThis.navigator?.platform) ? "Super" : "Win");
  return [...parts, key].join("+");
}

const nameOf = (state, id) => state.peers?.find((p) => p.id === id)?.name ?? "perangkat lain";
const EDGE_SIDE = { left: "kiri", right: "kanan", top: "atas", bottom: "bawah" };

/**
 * Isi overlay dari AppState: { kind: "controlled" | "controlling" | "none", text, hint, canTakeOver }.
 * controlled = perangkat ini dikendalikan (Ambil alih tersedia); controlling = pengendali yang
 * fokusnya di peer (arah kembali di tata letak pengendali, atau pintasan).
 */
export function describe(state, mac = false) {
  const by = state?.controlled_by;
  if (by) {
    const hint = chordLabel(state.settings?.chord, mac);
    return {
      kind: "controlled",
      text: `Dikendalikan oleh ${nameOf(state, by.peer)}`,
      hint: hint ? `Pintasan ambil alih: ${hint}` : "",
      canTakeOver: true,
    };
  }
  const focus = state?.focus;
  if (focus?.mode === "remote") {
    const sides = new Set((state.layout?.routes ?? [])
      .filter(({ from, to }) => from[0] === focus.peer && to[0] === "self")
      .map(({ side }) => EDGE_SIDE[side])
      .filter(Boolean));
    const chord = chordLabel(state.settings?.chord, mac);
    const hint = sides.size
      ? `Kembali lewat tepi ${[...sides].join(" atau ")} layar tujuan`
      : chord ? `Kembali ke komputer ini dengan ${chord}` : "";
    return { kind: "controlling", text: `Mengendalikan ${nameOf(state, focus.peer)}`, hint, canTakeOver: false };
  }
  if (focus?.mode === "broadcast") {
    const n = focus.members?.length ?? 0;
    const chord = chordLabel(state.settings?.chord, mac);
    return {
      kind: "controlling",
      text: `Mengendalikan ${n} perangkat`,
      hint: chord ? `Kembali dengan ${chord}` : "",
      canTakeOver: false,
    };
  }
  return { kind: "none", text: "", hint: "", canTakeOver: false };
}

export function render(doc, state, mac = false) {
  const v = describe(state, mac);
  // Titik warna di indicator.html mengikuti jenis kendali (oranye = mengendalikan, biru = dikendalikan).
  doc.body?.setAttribute?.("data-kind", v.kind);
  const text = doc.getElementById("text");
  if (text.textContent !== v.text) text.textContent = v.text;
  // Overlay tidak bisa difokus, jadi tooltip hampir tak pernah muncul: petunjuk ditulis terlihat.
  const hint = doc.getElementById("hint");
  hint.textContent = v.hint;
  hint.hidden = !v.hint;
  doc.getElementById("take-over").hidden = !v.canTakeOver;
  return v;
}

export function mount(doc, mac = false) {
  let seen = false;
  const show = (state) => render(doc, state, mac);
  doc.getElementById("take-over").addEventListener("click", () => {
    invoke("take_over").catch((e) => console.error("take_over gagal", e));
  });
  const stop = listen(EVENTS.state, (s) => {
    seen = true;
    show(s);
  });
  invoke("app_state").then((s) => {
    if (!seen) show(s);
  }, () => {});
  return stop;
}

if (typeof document !== "undefined") {
  mount(document, /mac/i.test(globalThis.navigator?.platform ?? ""));
}

// Nilai yang disimpan mengikuti KeyboardEvent.code dan ports::key_name_usage.
export const KEY_LABELS = new Map([
  ["Escape", "Esc"], ["Enter", "Enter"], ["Backspace", "Backspace"], ["Tab", "Tab"], ["Space", "Space"],
  ...Array.from("ABCDEFGHIJKLMNOPQRSTUVWXYZ", (k) => [`Key${k}`, k]),
  ...Array.from("0123456789", (k) => [`Digit${k}`, k]),
  ...Array.from({ length: 24 }, (_, i) => [`F${i + 1}`, `F${i + 1}`]),
  ["ArrowUp", "Up Arrow"], ["ArrowDown", "Down Arrow"], ["ArrowLeft", "Left Arrow"], ["ArrowRight", "Right Arrow"],
  ["Home", "Home"], ["End", "End"], ["PageUp", "Page Up"], ["PageDown", "Page Down"],
  ["Insert", "Insert"], ["Delete", "Delete"], ["Pause", "Pause"], ["PrintScreen", "Print Screen"],
  ["CapsLock", "Caps Lock"], ["ScrollLock", "Scroll Lock"], ["Minus", "−"], ["Equal", "="],
  ["BracketLeft", "["], ["BracketRight", "]"], ["Backslash", "\\"], ["Semicolon", ";"], ["Quote", "'"],
  ["Backquote", "`"], ["Comma", ","], ["Period", "."], ["Slash", "/"],
]);

export function modifierLabels(os) {
  return { ctrl: "Ctrl", alt: os === "macos" ? "Option" : "Alt", shift: "Shift", meta: os === "macos" ? "Cmd" : os === "windows" ? "Win" : "Super" };
}

// Swap applies to the keys pressed here. The receiving OS determines
// which shortcut those physical positions produce in the target app.
export function peerKeyboard(source, target, swap) {
  const key = os => ["macos", "windows", "linux"].includes(os) ? modifierLabels(os).meta : "the system key";
  const from = key(source);
  const to = key(target);
  const mapping = swap ? `Ctrl sends ${to} and ${from} sends Ctrl.`
    : from === to ? `Ctrl and ${from} keep their usual functions.`
    : `Ctrl stays Ctrl and ${from} sends ${to}.`;
  return {
    label: `Swap Ctrl and ${from}`,
    hint: `${mapping} Text follows the receiving computer’s keyboard layout.`,
  };
}

export function formatChord(chord, os) {
  if (!KEY_LABELS.has(chord?.key)) return "";
  const mods = Object.entries(modifierLabels(os)).filter(([key]) => chord[key]).map(([, label]) => label);
  return mods.length ? [...mods, KEY_LABELS.get(chord.key)].join(" + ") : "";
}

// While another computer is controlled, the return shortcut never reaches its
// apps. It must not take over typing, a common command or a system shortcut.
const ONE_MODIFIER_IS_ENOUGH = /^(?:F\d{1,2}|Pause|ScrollLock|CapsLock)$/;
const SYSTEM_SHORTCUTS = {
  windows: /^(?:alt\+F4|ctrl\+alt\+Delete|ctrl\+shift\+Escape)$/,
  linux: /^(?:alt\+F4|ctrl\+alt\+(?:Delete|Backspace|F(?:[1-9]|1[0-2])))$/,
  macos: /^(?:alt\+meta\+Escape|(?:ctrl|shift)\+meta\+KeyQ|shift\+meta\+Digit[3-6])$/,
};

/** Why this shortcut can’t be used, or "" when it can. */
export function chordProblem(chord, os) {
  const modifiers = ["ctrl", "alt", "shift", "meta"].filter(key => chord?.[key] === true);
  if (!KEY_LABELS.has(chord?.key) || !modifiers.length) return "Choose Ctrl, Alt/Option, or Cmd/Win, plus one main key.";
  if (modifiers.join() === "shift") {
    return "Add Ctrl, Alt/Option, or Cmd/Win. Using Shift alone interferes with typing capital letters.";
  }
  const label = formatChord(chord, os);
  if (SYSTEM_SHORTCUTS[os]?.test([...modifiers, chord.key].join("+"))) return `The system uses ${label}. Choose another shortcut.`;
  if (modifiers.length === 1 && !ONE_MODIFIER_IS_ENOUGH.test(chord.key)) {
    return `Many apps use ${label}. Add another modifier, such as Shift.`;
  }
  return "";
}

// Some WebViews clear isComposing on the final keydown but still report
// the IME processing code (229). Leave that event to the input method.
export function isComposingKey(event) {
  return event.isComposing || event.keyCode === 229;
}

// An explicit confirmation or dismissal needs its own press. Arrow keys
// for navigation and positioning may still repeat.
export function isSinglePress(event, key) {
  return event.key === key && !event.defaultPrevented && !event.repeat && !isComposingKey(event);
}

// WebKitGTK can deliver an ordinary keydown after IBus has committed the
// text. Its timestamp still belongs to the press that finished the word.
// Keep this boundary on the edited field only. A key release, a newer
// press or leaving the field lets the user act immediately.
export function onTextKey(input, key, action, listen = (el, type, fn) => el.addEventListener(type, fn)) {
  let composing = false;
  let committedAt;
  listen(input, "compositionstart", () => { composing = true; });
  listen(input, "compositionend", e => {
    composing = false;
    committedAt = e.timeStamp;
  });
  listen(input, "keyup", () => { committedAt = undefined; });
  listen(input, "blur", () => { composing = false; committedAt = undefined; });
  listen(input, "keydown", e => {
    if (e.key !== key || composing || e.defaultPrevented || isComposingKey(e)) return;
    // A search field also clears itself on Escape without a click handler.
    if ((committedAt !== undefined && e.timeStamp <= committedAt) || (e.repeat && key === "Escape")) {
      e.preventDefault?.();
      return;
    }
    if (!e.repeat) action(e);
  });
}

// Use physical codes to match the shortcut used by native capture. An IME
// or an AltGr character must never be mistaken for a takeover request.
export function matchesReturnChord(event, chord) {
  if (!event.isTrusted || isComposingKey(event) || event.getModifierState?.("AltGraph")) return false;
  return KEY_LABELS.has(chord?.key) && event.code === chord.key &&
    !!(chord.ctrl || chord.alt || chord.meta) &&
    ["ctrl", "alt", "shift", "meta"].every(key => !!event[`${key}Key`] === !!chord[key]);
}

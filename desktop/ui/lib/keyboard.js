// Nilai yang disimpan mengikuti KeyboardEvent.code dan ports::key_name_usage.
export const KEY_LABELS = new Map([
  ["Escape", "Esc"], ["Enter", "Enter"], ["Backspace", "Backspace"], ["Tab", "Tab"], ["Space", "Spasi"],
  ...Array.from("ABCDEFGHIJKLMNOPQRSTUVWXYZ", (k) => [`Key${k}`, k]),
  ...Array.from("0123456789", (k) => [`Digit${k}`, k]),
  ...Array.from({ length: 24 }, (_, i) => [`F${i + 1}`, `F${i + 1}`]),
  ["ArrowUp", "Panah atas"], ["ArrowDown", "Panah bawah"], ["ArrowLeft", "Panah kiri"], ["ArrowRight", "Panah kanan"],
  ["Home", "Home"], ["End", "End"], ["PageUp", "Page Up"], ["PageDown", "Page Down"],
  ["Insert", "Insert"], ["Delete", "Delete"], ["Pause", "Pause"], ["PrintScreen", "Print Screen"],
  ["CapsLock", "Caps Lock"], ["ScrollLock", "Scroll Lock"], ["Minus", "−"], ["Equal", "="],
  ["BracketLeft", "["], ["BracketRight", "]"], ["Backslash", "\\"], ["Semicolon", ";"], ["Quote", "'"],
  ["Backquote", "`"], ["Comma", ","], ["Period", "."], ["Slash", "/"],
]);

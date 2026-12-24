export const CAPS = {
  control_target: "Receives remote input",
  control_source: "Controls other devices",
  pointer_absolute: "Absolute pointer",
  clip_text: "Text clipboard",
  clip_files: "File clipboard",
  file_receive: "Receives files",
  file_send: "Sends files",
  broadcast_target: "Receives broadcasts",
  drag_source: "Drag from this device",
  folder_drag: "Cross-screen file drag",
  drag_target: "Drop onto this device",
  layout_sync: "Layout sync",
  shared_pointer: "Shared pointer",
};
export const SOURCES = { lan: "LAN", tailscale: "Tailscale", ble: "Bluetooth" };
export const PLATFORMS = { windows: "Windows", macos: "macOS", linux: "Linux" };
export const HINT_CONTROLLER =
  "Turn on “Control other devices” in Settings to use your mouse and keyboard on another device.";

// Pointer bersama: mouse dan keyboard sudah lintas perangkat tanpa peran pengendali.
export const HINT_CONTROLLER_SHARED = "Shared pointer does not require the controller role. To switch to manual control, turn off shared pointer and enable “Control other devices” in Settings.";

export const THEIR = {
  // Izin milik lawan, dari sudut pandang komputer ini. files_send milik lawan = lawan boleh mengirim ke kita.
  control: (n) => `control ${n}`,
  broadcast: (n) => `broadcast mouse and keyboard input to ${n}`,
  clip_read: (n) => `read the clipboard on ${n}`,
  clip_write: (n) => `write to the clipboard on ${n}`,
  files_send: (n) => `receive files from ${n}`,
  files_receive: (n) => `send files to ${n}`,
};

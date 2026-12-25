export const CAPS = {
  control_target: "Receives remote input",
  control_source: "Controls other computers",
  pointer_absolute: "Absolute pointer",
  clip_text: "Text clipboard",
  clip_mesh: "Automatic text sharing",
  clip_files: "File clipboard",
  file_receive: "Receives files",
  file_send: "Sends files",
  broadcast_target: "Receives broadcasts",
  drag_source: "Drag files out",
  folder_drag: "Cross-screen file drag",
  drag_target: "Drop files in",
  layout_sync: "Layout sync",
  shared_pointer: "Shared pointer",
};

export const PLATFORMS = { windows: "Windows", macos: "macOS", linux: "Linux" };
export const HINT_CONTROLLER =
  "Turn on “Control other computers” in Settings to use your mouse and keyboard on another computer.";

// With a shared pointer, the mouse and keyboard already work across computers without the controller role.
export const HINT_CONTROLLER_SHARED = "Shared pointer does not require the controller role. To switch to manual control, turn off shared pointer and enable “Control other computers” in Settings.";

// One line per feature, in both directions. `own` is this computer's switch,
// `other` is the access the other computer has to give for the same direction.
export const ACCESS = [
  { title: "Mouse & keyboard", ways: [{ own: "control" }, { other: "control" }] },
  { title: "Broadcast", hint: "Input sent to several computers at once", ways: [{ own: "broadcast" }, { other: "broadcast" }] },
  { title: "Clipboard", ways: [{ own: "clip_write", other: "clip_read" }, { own: "clip_read", other: "clip_write" }] },
  { title: "Files", ways: [{ own: "files_receive", other: "files_send" }, { own: "files_send", other: "files_receive" }] },
];

// What the closed File shortcuts section says is on.
export const SHORTCUTS = {
  cross_screen: "Drag across screens",
  edge_send: "Send at the screen edge",
  allow_drop: "Drop into folders",
  accept_direct: "Accept automatically",
};

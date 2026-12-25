// Keep the native text role. With role="status"/"alert" on the text
// itself, WebKitGTK can expose an empty AT-SPI object for descriptions and
// validation errors, even while the message is visible.
export const liveStatus = Object.freeze({ "aria-live": "polite", "aria-atomic": "true" });
export const liveError = Object.freeze({ "aria-live": "assertive", "aria-atomic": "true" });

export function element(doc, tag, attrs = {}, text) {
  const node = doc.createElement(tag);
  // A dialog can close or move focus before the user releases Enter.
  // Protect each action at creation time, including dynamically rebuilt rows.
  if (tag === "button" || tag === "summary") node.addEventListener("keydown", preventRepeatedEnter);
  // WebKitGTK can expose native summary text as an unnamed role in AT-SPI.
  // Keep the browser's disclosure behavior and announce its actual state,
  // including programmatic opens for validation and keyboard focus.
  if (tag === "summary") {
    node.setAttribute("role", "button");
    node.setAttribute("aria-expanded", "false");
  } else if (tag === "details") {
    node.addEventListener("toggle", () => {
      node.querySelector("summary")?.setAttribute("aria-expanded", String(node.hasAttribute("open")));
    });
  }
  for (const [key, value] of Object.entries(attrs)) node.setAttribute(key, value);
  if (text !== undefined) node.textContent = text;
  return node;
}

// For subscriptions that live as long as the panel. Keep listeners on rows
// that are replaced during rendering local to the rows so they can be collected.
export function listenerScope() {
  const cleanups = [];
  function add(unsubscribe) {
    if (typeof unsubscribe === "function") cleanups.push(unsubscribe);
  }
  function on(node, type, listener, options) {
    node.addEventListener(type, listener, options);
    add(() => node.removeEventListener(type, listener, options));
  }
  function clear() {
    for (const unsubscribe of cleanups.splice(0)) unsubscribe();
  }
  return { add, on, clear };
}

// A held Enter must not activate the next control after a focus change.
export function preventRepeatedEnter(event) {
  if (event.key === "Enter" && event.repeat) event.preventDefault();
}

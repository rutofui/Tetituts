export function element(doc, tag, attrs = {}, text) {
  const node = doc.createElement(tag);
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
  function on(node, type, listener) {
    node.addEventListener(type, listener);
    add(() => node.removeEventListener(type, listener));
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

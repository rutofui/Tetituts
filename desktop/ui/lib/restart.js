// Only the WebView knows about work that has not been submitted yet.
// The engine independently checks live sessions before it can shut down.
export function guardRestarts(doc, panels, sections, notify) {
  let active = false, pending = false;
  const events = ["pointerdown", "keydown", "input", "wheel", "click"];
  function stop() {
    for (const event of events) doc.removeEventListener(event, markActive, true);
  }
  function markActive() {
    active = true;
    stop();
  }
  for (const event of events) doc.addEventListener(event, markActive, true);

  const editors = [
    ["settings", "Open Settings"],
    ["layout", "Review layout"],
    ["transfer", "Review selection"],
  ];
  async function run(invoke) {
    if (pending) throw new Error("A restart is already in progress.");
    for (const [panel, label] of editors) {
      const reason = panels[panel]?.restartBlock?.();
      if (!reason) continue;
      if (sections[panel].hidden) notify(reason, { panel, label });
      throw new Error(reason);
    }

    // A download can take time. Do not accept fresh drafts on other
    // screens during the handoff. Emergency controls stay accessible.
    const locked = editors.map(([panel]) => sections[panel])
      .filter(el => el?.hidden && !el.hasAttribute("inert"));
    const progress = doc.querySelector("[data-restart-pending]");
    pending = true;
    for (const el of locked) el.setAttribute("inert", "");
    if (progress) progress.hidden = false;
    try {
      return await invoke();
    } finally {
      pending = false;
      for (const el of locked) el.removeAttribute("inert");
      if (progress) progress.hidden = true;
    }
  }

  return { run, stop, markActive, idle: () => !active && !pending, pending: () => pending };
}

import { liveStatus } from "../../lib/dom.js";

const ACTIONS = [
  ["copy_diagnostics", "Copy diagnostics", "Copying diagnostics…",
    "Diagnostics copied to the clipboard.", "Could not copy diagnostics. Try again."],
  ["open_log_folder", "Open log folder", "Opening log folder…",
    "Log folder opened.", "Could not open the log folder."],
];

// Adds the log actions below the diagnostics switch.
export function addDiagnosticActions(section, ctx, { el, on, alive }) {
  const status = el("p", { class: "settings-hint", ...liveStatus, "data-role": "diagnostics-status" });
  const actions = el("div", { class: "settings-folder settings-log-actions" });
  // Both commands can be pending. Only the latest request owns the shared status.
  let latest = 0;
  for (const [cmd, label, pending, success, failure] of ACTIONS) {
    const button = el("button", { type: "button", "data-action": cmd }, label);
    on(button, "click", async e => {
      if (!alive() || e.detail > 1 || button.hasAttribute("aria-busy")) return;
      const request = ++latest;
      button.setAttribute("aria-busy", "true");
      button.setAttribute("aria-disabled", "true");
      status.textContent = pending;
      try {
        await ctx.ipc.invoke(cmd, {});
        if (alive() && request === latest) status.textContent = success;
      } catch {
        if (alive() && request === latest) status.textContent = failure;
      } finally {
        button.removeAttribute("aria-busy");
        button.removeAttribute("aria-disabled");
      }
    });
    actions.append(button);
  }
  section.append(actions, status);
}

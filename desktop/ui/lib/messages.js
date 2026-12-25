import { element } from "./dom.js";
import { helpButton } from "./help.js";

const clock = when => when.toLocaleTimeString([], { hour: "2-digit", minute: "2-digit" });

// Everything the app announced since it started, newest first. A notice can
// disappear while someone looks at the other computer. This list lives in
// memory only: messages can name computers and files.
export function mountMessages(doc, sheet, notices, show, openHelp) {
  const entry = doc.querySelector("[data-messages]");
  const rows = new Map();
  let list = null;
  function row(item) {
    let made = rows.get(item);
    if (!made) {
      const root = element(doc, "li"), time = element(doc, "time"), text = element(doc, "p");
      root.append(time, text);
      if (item.panel) {
        const open = element(doc, "button", { type: "button", "data-action": "message-open" });
        open.addEventListener("click", () => {
          // An old offer may be answered or gone. Show the list, not the offer.
          const { offer, ifIdle, ...opts } = item.opts;
          if (show(item.panel, true, opts)) sheet.close(false);
        });
        root.append(open);
        made = { root, time, text, open };
      } else {
        if (item.opts.help) root.append(helpButton(doc, { help: openHelp }, item.opts.help));
        made = { root, time, text };
      }
      rows.set(item, made);
    }
    const when = clock(item.time);
    if (made.time.textContent !== when) made.time.textContent = when;
    if (made.text.textContent !== item.message) made.text.textContent = item.message;
    if (made.open) made.open.textContent = item.opts.label || "Open";
    return made.root;
  }
  // Rows that stay keep their nodes, so an arriving message cannot take the
  // focus from a button in the list.
  function render() {
    if (entry) entry.hidden = !notices.past().length;
    if (!list) return;
    const past = notices.past();
    for (const [item, { root }] of rows) if (!past.includes(item)) { root.remove(); rows.delete(item); }
    past.forEach((item, i) => {
      const node = row(item);
      if (list.children[i] === node || node.contains(doc.activeElement)) return;
      node.remove();
      list.insertBefore(node, list.children[i] ?? null);
    });
  }
  function open() {
    list = element(doc, "ol", { class: "message-list", "aria-label": "Recent messages, newest first" });
    entry.setAttribute("aria-expanded", "true");
    render();
    sheet.open("messages", "Recent messages", [
      list, element(doc, "p", { class: "message-note" }, "This list is cleared when Tetituts closes."),
    ], { closed() { list = null; rows.clear(); entry.setAttribute("aria-expanded", "false"); } });
  }
  const toggle = () => sheet.owner() === "messages" ? sheet.close() : open();
  entry?.setAttribute("aria-expanded", "false");
  entry?.addEventListener("click", toggle);
  notices.onPast(render);
  return { stop() { entry?.removeEventListener("click", toggle); } };
}

import { liveStatus } from "../../lib/dom.js";
import { setAriaFlag, setText, transferElements } from "./view.js";

const PAGE_SIZE = 25;
const MAX_PATHS = 10_000;
const encoder = new TextEncoder();

// Check native drop payloads before replacing a reviewed draft. The runtime
// independently validates paths and keeps the one-use selection grants.
export function selectionError(paths) {
  if (paths.length > MAX_PATHS) return "Choose up to 10,000 files or folders at a time.";
  for (const path of paths) {
    if (typeof path !== "string" || path.includes("\0") || path.length > 4096 ||
        (path.length > 1365 && encoder.encode(path).length > 4096))
      return "A path is missing or too long. Choose the files again.";
    const windows = /^[a-z]:[\\/]/i.test(path);
    const parts = windows ? path.slice(3).split(/[\\/]/) : path.slice(1).split("/");
    if ((!windows && !path.startsWith("/")) || path.startsWith("//") ||
        parts.includes("..") || !parts.some(p => p && p !== "."))
      return "Choose local files or folders below the drive root.";
  }
  return "";
}

// Keep the complete selection in memory but only mount one page of rows.
// Filtering is for review only. The count on Send always covers every page.
export function createSelectionList(doc, removeFile) {
  const { h, text, btn } = transferElements(doc);
  let paths, entries = [], matches = [], offset = 0, busy, revision, page = 0;
  let conflicts = 0, conflictsOnly = false;
  const list = h("ul", { class: "send-files", "aria-label": "Files to send" });
  const filter = h("input", { type: "search", placeholder: "Find a selected file", "aria-label": "Find a selected file",
    "data-fk": "send|filter", "aria-describedby": "tr-filter-note", autocomplete: "off" });
  const previous = btn("Previous", () => move(-PAGE_SIZE), { "data-fk": "send|previous", "aria-label": "Previous files" });
  const next = btn("Next", () => move(PAGE_SIZE), { "data-fk": "send|next", "aria-label": "Next files" });
  const status = text("span", { ...liveStatus, "data-selection-range": "" }, "");
  const nav = h("div", { class: "send-page" }, previous, status, next);
  const note = text("p", { id: "tr-filter-note", class: "send-filter-note" }, "Search only changes this list. Sending includes every selected item.");
  const tools = h("div", { class: "send-filter" }, filter, note, nav);
  const warning = text("p", { id: "tr-name-conflicts", ...liveStatus }, "");
  const resolve = btn("Show matching names", () => {
    if (!conflicts) return;
    conflictsOnly = !conflictsOnly;
    offset = 0;
    filter.value = "";
    find();
  }, { "data-fk": "send|conflicts" });
  const conflictRow = h("div", { class: "send-conflicts" }, warning, resolve);
  const element = h("div", {}, conflictRow, tools, list);

  function move(step) {
    if (offset + step < 0 || offset + step >= matches.length) return;
    offset += step;
    draw();
  }

  function draw() {
    const current = ++page;
    const batch = paths;
    const lastPage = Math.floor(Math.max(0, matches.length - 1) / PAGE_SIZE);
    offset = Math.min(offset, lastPage * PAGE_SIZE);
    conflictRow.hidden = conflicts === 0;
    setText(warning, conflicts ? `${conflicts} items share a name with another item. Remove duplicates or send them separately.` : "");
    setText(resolve, conflictsOnly ? "Show all items" : "Show matching names");
    tools.hidden = batch.length <= PAGE_SIZE && !filter.value;
    note.hidden = !filter.value;
    const end = Math.min(matches.length, offset + PAGE_SIZE);
    setText(status, matches.length ? `${offset + 1}–${end} of ${matches.length}` : "No matches");
    setAriaFlag(previous, "aria-disabled", offset === 0);
    setAriaFlag(next, "aria-disabled", end >= matches.length);
    list.replaceChildren(...matches.slice(offset, end).map(({ path, name, display, index, conflict }, row) => {
      const remove = btn("×", () => {
        if (busy || current !== page || batch !== paths) return;
        if (!removeFile(batch, index, name) || !paths.length) return;
        const successor = list.children[Math.min(row, list.children.length - 1)]?.querySelector("button");
        (successor ?? filter).focus?.();
      }, { "data-fk": `send|remove|${index}`, "data-action": "remove-file", "data-tooltip": "Remove from selection",
        "aria-label": `Remove ${display} from selection, item ${index + 1} of ${batch.length}`, "aria-disabled": busy ? "true" : null });
      return h("li", { "data-name-conflict": conflict }, text("bdi", { "data-tooltip": display === path ? null : path }, display), remove);
    }));
    list.scrollTop = 0;
  }

  function find() {
    const query = (filter.value || "").trim().normalize("NFC").toLowerCase();
    matches = entries.filter(entry => (!conflictsOnly || entry.conflict) &&
      (!query || entry.path.normalize("NFC").toLowerCase().includes(query)));
    draw();
  }

  filter.addEventListener("input", () => { offset = 0; find(); });

  function update(files, sending, selection) {
    if (paths === files && busy === sending) return;
    busy = sending;
    if (revision !== selection || !files.length) {
      revision = selection;
      conflictsOnly = false;
      filter.value = "";
      offset = 0;
    }
    if (paths !== files) {
      paths = files;
      const counts = new Map();
      // The sender normalizes each name to NFC before validating the
      // case-insensitive top-level namespace. The original paths stay intact.
      const names = paths.map(path => {
        const parts = path.split(/^[a-z]:[\\/]/i.test(path) ? /[\\/]/ : "/");
        return parts.filter(part => part && part !== ".").at(-1) ?? path;
      });
      const keys = names.map(name => name.normalize("NFC").toLowerCase());
      for (const key of keys) counts.set(key, (counts.get(key) ?? 0) + 1);
      conflicts = 0;
      entries = paths.map((path, index) => {
        const name = names[index];
        const conflict = counts.get(keys[index]) > 1;
        if (conflict) conflicts++;
        return { path, index, name, conflict, display: conflict ? path : name };
      });
      if (!conflicts) conflictsOnly = false;
    }
    find();
  }

  return { element, update, large: () => !tools.hidden, conflicted: () => conflicts > 0 };
}

import { liveStatus } from "../../lib/dom.js";
import { setAriaFlag, setText, transferElements } from "./view.js";

export const CONFLICT_PAGE_SIZE = 8;
const PAGE_SIZE = 25;
const fold = name => name.normalize("NFC").toLowerCase();

// Keep only the visible rows in the DOM. The query and offset live on the
// transfer card, so a command reply can rebuild controls without losing them.
export function reviewList(doc, {
  container, list, items, view, key, label, names, row, current,
  size = PAGE_SIZE, leavePage, unsaved, note,
}) {
  if (items.length <= size) {
    delete view.query;
    delete view.offset;
    delete view.onlyUnsaved;
    for (const item of items) list.appendChild(row(item));
    container.appendChild(list);
    return;
  }

  const { h, text, btn } = transferElements(doc);
  const fk = name => `${key}|${name}`;
  const search = h("input", { type: "search", "data-fk": fk("filter"), autocomplete: "off",
    placeholder: `Find in ${label}`, "aria-label": `Find in ${label}` });
  search.value = view.query ?? "";
  const previous = btn("Previous", () => move(-size), { "data-fk": fk("previous"), "aria-label": `Previous ${label}` });
  const next = btn("Next", () => move(size), { "data-fk": fk("next"), "aria-label": `Next ${label}` });
  const range = text("span", { ...liveStatus, "data-review-range": "" }, "");
  const tools = h("div", { class: "review-tools" }, search);
  const other = unsaved && items.filter(unsaved);
  if (other?.length && other.length < items.length) {
    const toggle = btn(`Not saved (${other.length})`, () => {
      if (!current()) return;
      view.onlyUnsaved = !view.onlyUnsaved;
      toggle.setAttribute("aria-pressed", String(view.onlyUnsaved));
      search.value = "";
      find();
    }, { "data-fk": fk("unsaved"), "aria-pressed": String(!!view.onlyUnsaved) });
    tools.appendChild(toggle);
  } else view.onlyUnsaved = false;
  tools.appendChild(h("div", { class: "review-page" }, previous, range, next));
  if (note) {
    const id = `review-note-${key}`;
    tools.appendChild(text("p", { id, class: "review-note" }, note));
    search.setAttribute("aria-describedby", id);
  }
  list.setAttribute("data-paged", "");
  list.setAttribute("aria-label", label);
  list.setAttribute("tabindex", "0");
  list.setAttribute("data-fk", fk("list"));
  container.append(tools, list);

  let matches;
  function draw(offset) {
    leavePage?.();
    const last = Math.floor(Math.max(0, matches.length - 1) / size) * size;
    view.offset = Math.min(offset, last);
    const end = Math.min(view.offset + size, matches.length);
    setAriaFlag(previous, "aria-disabled", view.offset === 0);
    setAriaFlag(next, "aria-disabled", end >= matches.length);
    setText(range, matches.length ? `${view.offset + 1}–${end} of ${matches.length}` : "No matches");
    if (list.tagName === "OL") list.setAttribute("start", String(view.offset + 1));
    list.replaceChildren(...matches.slice(view.offset, end).map(row));
    list.hidden = !matches.length;
    list.scrollTop = 0;
  }
  function move(step) {
    if (!current() || view.offset + step < 0 || view.offset + step >= matches.length) return;
    draw(view.offset + step);
  }
  function find(offset = 0) {
    view.query = search.value;
    const query = fold(view.query.trim());
    const pool = view.onlyUnsaved ? other : items;
    matches = query ? pool.filter(item => names(item).some(name => name && fold(name).includes(query))) : pool;
    draw(offset);
  }
  search.addEventListener("input", () => { if (current()) find(); });
  find(view.offset ?? 0);
  return index => {
    if (!current()) return;
    search.value = "";
    find(Math.floor(index / size) * size);
  };
}

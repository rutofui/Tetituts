import { liveStatus } from "../../lib/dom.js";
import { onTextKey } from "../../lib/keyboard.js";
import { publishNameIssue } from "../../lib/validation.js";
import { CONFLICT_PAGE_SIZE, reviewList } from "./review.js";
import { setAriaFlag, setText, transferElements } from "./view.js";

// Names and choices belong to one transfer, not a particular page. Only the
// visible inputs may change drafts, including on WebViews that miss an event.
export function conflictChoices(doc, li, {
  offer, entries, view, locked, current, clearNote, refresh, error, submit,
}) {
  const { h, text, btn } = transferElements(doc);
  const choices = view.choices ??= new Map();
  const drafts = view.drafts ??= new Map();
  const invalid = view.invalid ??= new Set();
  const inputs = new Map();
  const paged = entries.length > CONFLICT_PAGE_SIZE;
  const list = h("ul", { "data-conflicts": "" });
  const fk = key => `t:${offer}|${key}`;
  const editable = () => !locked && current();
  const lock = attrs => locked ? { ...attrs, "aria-disabled": "true" } : attrs;
  const totalsId = `conflict-totals-${offer}`;
  const pending = text("span", { id: totalsId, ...liveStatus, "data-remaining": "" }, "");
  const unresolved = btn("Find unresolved", () => {
    if (!editable()) return;
    capture();
    const index = entries.findIndex(entry => !choices.has(entry));
    if (index === -1) return;
    jump(index);
    inputs.get(entries[index])?.focus?.();
  }, { "data-fk": fk("unresolved") });
  const apply = btn("Apply choices", () => {
    if (!editable()) return;
    capture();
    if (!entries.length || entries.some(entry => {
      const action = choices.get(entry);
      return !action || (action.type === "rename" && (action.name !== drafts.get(entry) || publishNameIssue(action.name)));
    })) {
      error("Choose an action for each conflicting name.");
      return;
    }
    delete view.undo;
    submit(entries.map(entry => ({ entry, action: choices.get(entry) })));
  }, { "data-fk": fk("apply"), "aria-busy": locked ? "true" : null,
    "aria-describedby": paged ? totalsId : null, "data-apply-choices": "" });

  const untouched = entry => !choices.has(entry) && !drafts.get(entry);
  function updateCount() {
    const counts = { rename: 0, retry: 0, skip: 0 };
    let left = 0;
    for (const entry of entries) {
      const action = choices.get(entry);
      if (action) counts[action.type]++;
      else left++;
    }
    const summary = [
      left && `${left} of ${entries.length} unresolved`,
      counts.rename && `Rename ${counts.rename}`,
      counts.retry && `Retry ${counts.retry}`,
      counts.skip && `Skip ${counts.skip}`,
    ];
    setText(pending, summary.filter(Boolean).join(" · "));
    unresolved.hidden = !left;
    setAriaFlag(unresolved, "aria-disabled", locked || !left);
    setAriaFlag(apply, "aria-disabled", locked || !entries.length || left > 0);
    if (paged) {
      const available = entries.some(untouched);
      for (const el of bulk) setAriaFlag(el, "aria-disabled", locked || !available);
    }
  }

  function capture() {
    if (!editable()) return;
    let changed = false;
    for (const [entry, input] of inputs) {
      if (input.value === (drafts.get(entry) ?? "")) continue;
      drafts.set(entry, input.value);
      invalid.delete(entry);
      choices.delete(entry);
      changed = true;
    }
    if (changed) updateCount();
  }

  function row(entry) {
    const item = h("li", { "data-entry": entry });
    const nameId = `conflict-${offer}-${inputs.size}`;
    const input = h("input", { type: "text", "aria-label": `New name for ${entry}`, placeholder: "New name",
      "data-fk": fk(`name|${entry}`), readonly: locked });
    input.value = drafts.get(entry) ?? "";
    inputs.set(entry, input);
    const canEdit = () => editable() && inputs.get(entry) === input;
    const draftText = () => input.value ? "Select Rename or press Enter to confirm the new name." : "No action selected";
    const choice = choices.get(entry);
    const summary = text("span", { id: `${nameId}-choice`, "data-choice": "", "aria-live": "polite" }, choice
      ? `Choice: ${choice.type === "rename" ? `rename to ${choice.name}` : choice.type === "skip" ? "skip" : "retry with the same name"}`
      : draftText());
    const showError = () => {
      input.setAttribute("aria-invalid", "true");
      input.setAttribute("aria-describedby", `${nameId}-choice`);
      summary.setAttribute("data-name-error", "");
      setText(summary, `Enter a valid new name for ${entry}. ${publishNameIssue(input.value)}`);
    };
    if (!choice && invalid.has(entry)) showError();
    input.addEventListener("input", () => {
      if (!canEdit()) return;
      // Do not rebuild this row during IME composition.
      invalid.delete(entry);
      input.removeAttribute("aria-invalid");
      input.removeAttribute("aria-describedby");
      summary.removeAttribute("data-name-error");
      const hadDraft = !!drafts.get(entry);
      drafts.set(entry, input.value);
      const cleared = choices.delete(entry);
      if (cleared) for (const button of item.querySelectorAll("button")) button.setAttribute("aria-pressed", "false");
      if (cleared || hadDraft !== !!input.value) updateCount();
      setText(summary, draftText());
      clearNote();
    });
    const pick = type => {
      if (!canEdit()) return;
      capture();
      if (type === "rename" && publishNameIssue(input.value)) {
        choices.delete(entry);
        invalid.add(entry);
        clearNote();
        for (const button of item.querySelectorAll("button")) button.setAttribute("aria-pressed", "false");
        showError();
        updateCount();
        input.focus?.();
        return;
      }
      choices.set(entry, type === "rename" ? { type, name: input.value } : { type });
      refresh();
    };
    onTextKey(input, "Enter", e => {
      e.preventDefault?.();
      pick("rename");
    });
    const action = (type, label, tooltip) => btn(label, () => pick(type), lock({
      "data-fk": fk(`${type}|${entry}`), "aria-pressed": String(choice?.type === type),
      "aria-describedby": nameId, "data-tooltip": tooltip,
    }));
    item.append(text("span", { id: nameId, dir: "auto" }, entry), input,
      action("rename", "Rename"), action("skip", "Skip"),
      action("retry", "Retry save", "Try saving with the same name after moving the existing file"), summary);
    return item;
  }

  li.appendChild(text("p", { class: "conflict-help" },
    "Retry save keeps the same name. Move the existing file first to free up that name. Tetituts preserves existing files."));
  const bulk = [];
  if (entries.length > 1) {
    const all = type => {
      if (!editable()) return;
      capture();
      // Never decide for an off-screen draft. A shared object lets Undo
      // distinguish this batch from a later, explicit choice of the same type.
      const applied = { type };
      const previous = new Map();
      for (const entry of entries) {
        if (paged && !untouched(entry)) continue;
        previous.set(entry, choices.get(entry));
        choices.set(entry, applied);
      }
      if (previous.size) {
        view.undo = { previous, applied };
        refresh();
      }
    };
    bulk.push(
      btn(paged ? "Skip remaining" : "Skip all", () => all("skip"), lock({ "data-fk": fk("skip-all") })),
      btn(paged ? "Retry remaining saves" : "Retry all saves", () => all("retry"), lock({ "data-fk": fk("retry-all") })));
    const group = h("div", { class: "conflict-bulk", role: "group",
      "aria-label": paged ? "Actions for untouched names on all pages" : "Actions for all conflicting names" }, ...bulk);
    if (view.undo) group.appendChild(btn("Undo bulk choice", () => {
      if (!editable()) return;
      capture();
      const { previous, applied } = view.undo;
      for (const [entry, old] of previous) {
        if (choices.get(entry) !== applied) continue;
        if (old) choices.set(entry, old);
        else choices.delete(entry);
      }
      delete view.undo;
      refresh();
    }, lock({ "data-fk": fk("undo-bulk") })));
    li.appendChild(group);
  }
  if (paged) li.appendChild(h("div", { class: "review-page conflict-review" }, pending, unresolved, apply));
  const jump = reviewList(doc, {
    container: li, list, items: entries, view, key: fk("conflicts"), label: "conflicting names", names: name => [name],
    row, current, size: CONFLICT_PAGE_SIZE, leavePage() { capture(); inputs.clear(); },
    note: "Actions cover all pages. Skip remaining and Retry remaining saves keep your choices and drafts.",
  });
  updateCount();
  if (!paged) li.appendChild(apply);
}

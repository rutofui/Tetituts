import { liveStatus } from "../../lib/dom.js";
import { onTextKey } from "../../lib/keyboard.js";
import { foldName, keepBothName, publishNameIssue } from "../../lib/validation.js";
import { CONFLICT_PAGE_SIZE, reviewList } from "./review.js";
import { setAriaFlag, setText, transferElements } from "./view.js";

// Names and choices belong to one transfer, not a particular page. Only the
// visible inputs may change drafts, including on WebViews that miss an event.
export function conflictChoices(doc, li, {
  offer, entries, view, tried, locked, current, clearNote, refresh, error, submit,
}) {
  const { h, text, btn } = transferElements(doc);
  const choices = view.choices ??= new Map();
  const drafts = view.drafts ??= new Map();
  const invalid = view.invalid ??= new Set();
  const kept = view.kept ??= new Set(); // Entries renamed by "Keep both", not by hand.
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
    for (const entry of entries) {
      const action = choices.get(entry);
      if (action.type === "rename") tried?.add(action.name);
    }
    submit(entries.map(entry => ({ entry, action: choices.get(entry) })));
  }, { "data-fk": fk("apply"), "aria-busy": locked ? "true" : null,
    "aria-describedby": paged ? totalsId : null, "data-apply-choices": "" });

  // Reserve the names already chosen for this offer, including suggestions
  // the destination has rejected before.
  function reservedNames(except) {
    const used = new Set([...entries, ...(tried ?? [])].map(foldName));
    for (const [entry, action] of choices) if (entry !== except && action.type === "rename") used.add(foldName(action.name));
    return used;
  }
  const suggestion = entry => keepBothName(entry, reservedNames(entry));
  const untouched = entry => !choices.has(entry) && !drafts.get(entry);
  function updateCount() {
    const counts = { keep: 0, rename: 0, retry: 0, skip: 0 };
    let left = 0;
    for (const entry of entries) {
      const action = choices.get(entry);
      if (action) counts[kept.has(entry) ? "keep" : action.type]++;
      else left++;
    }
    const summary = [
      left && `${left} of ${entries.length} unresolved`,
      counts.keep && `Keep both ${counts.keep}`,
      counts.rename && `Rename ${counts.rename}`,
      counts.retry && `Same name ${counts.retry}`,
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
      kept.delete(entry);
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
      ? `Choice: ${choice.type === "rename" ? `rename to ${choice.name}` : choice.type === "skip" ? "skip" : "try the same name again"}`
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
      kept.delete(entry);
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
      kept.delete(entry);
      refresh();
    };
    const suggested = kept.has(entry) ? choices.get(entry)?.name : suggestion(entry);
    const keep = btn("Keep both", () => {
      if (!canEdit()) return;
      capture();
      const name = suggestion(entry);
      if (!name) return;
      keepBoth(entry, name);
      refresh();
    }, lock({
      "data-fk": fk(`keep|${entry}`), "aria-pressed": String(kept.has(entry)), "aria-describedby": nameId,
      "data-tooltip": suggested ? `Save the new file as ${suggested}` : null,
      ...(!suggested && { "aria-disabled": "true" }),
    }));
    onTextKey(input, "Enter", e => {
      e.preventDefault?.();
      pick("rename");
    });
    const action = (type, label, tooltip) => btn(label, () => pick(type), lock({
      "data-fk": fk(`${type}|${entry}`), "aria-pressed": String(choice?.type === type && !kept.has(entry)),
      "aria-describedby": nameId, "data-tooltip": tooltip,
    }));
    item.append(text("span", { id: nameId, dir: "auto" }, entry), keep, action("skip", "Skip"),
      action("retry", "Try same name again", "Use after moving or renaming the existing file"),
      h("div", { class: "conflict-rename" }, input, action("rename", "Rename")), summary);
    return item;
  }

  function keepBoth(entry, name) {
    const action = { type: "rename", name };
    drafts.set(entry, name);
    invalid.delete(entry);
    choices.set(entry, action);
    kept.add(entry);
    return action;
  }

  li.appendChild(text("p", { class: "conflict-help" },
    "Keep both saves the new file with a number after its name. Existing files are never replaced."));
  const bulk = [];
  if (entries.length > 1) {
    const all = type => {
      if (!editable()) return;
      capture();
      // Never decide for an off-screen draft. Object identity lets Undo
      // distinguish this batch from a later, explicit choice of the same type.
      const previous = new Map();
      const used = type === "keep" && reservedNames();
      for (const entry of entries) {
        if (paged && !untouched(entry)) continue;
        const before = { choice: choices.get(entry), draft: drafts.get(entry), kept: kept.has(entry) };
        if (type === "keep") {
          const name = keepBothName(entry, used);
          if (!name) continue;
          used.add(foldName(name));
          before.applied = keepBoth(entry, name);
        } else {
          before.applied = { type };
          choices.set(entry, before.applied);
          kept.delete(entry);
        }
        previous.set(entry, before);
      }
      if (previous.size) {
        view.undo = previous;
        refresh();
      }
    };
    bulk.push(
      btn(paged ? "Keep remaining" : "Keep all", () => all("keep"), lock({ "data-fk": fk("keep-all"),
        "data-tooltip": "Save every new file with a number after its name" })),
      btn(paged ? "Skip remaining" : "Skip all", () => all("skip"), lock({ "data-fk": fk("skip-all") })),
      btn(paged ? "Try remaining names again" : "Try same names again", () => all("retry"), lock({ "data-fk": fk("retry-all") })));
    const group = h("div", { class: "conflict-bulk", role: "group",
      "aria-label": paged ? "Actions for untouched names on all pages" : "Actions for all conflicting names" }, ...bulk);
    if (view.undo) group.appendChild(btn("Undo bulk choice", () => {
      if (!editable()) return;
      capture();
      for (const [entry, before] of view.undo) {
        if (choices.get(entry) !== before.applied) continue;
        if (before.choice) choices.set(entry, before.choice);
        else choices.delete(entry);
        if (before.draft === undefined) drafts.delete(entry);
        else drafts.set(entry, before.draft);
        if (before.kept) kept.add(entry);
        else kept.delete(entry);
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
    note: "Actions cover all pages and keep the choices and names you already entered.",
  });
  updateCount();
  if (!paged) li.appendChild(apply);
}

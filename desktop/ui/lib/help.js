import { element, liveStatus } from "./dom.js";

// The in-app help is docs/troubleshooting.md itself, built into the app, so it
// matches this version and works without a network. "##" starts a topic and
// "###" starts one problem in it. Each value below is the anchor of a heading.
export const HELP = Object.freeze({
  connect: "connect-two-computers",
  pairing: "pairing-codes-and-requests",
  offline: "a-computer-stays-offline-or-disconnects",
  listening: "incoming-connections-cant-start",
  access: "access-and-saved-changes",
  control: "mouse-and-keyboard-control",
  regain: "regain-control-of-this-computer",
  permissions: "system-permissions",
  transfers: "recover-a-file-transfer",
  conflicts: "a-name-already-exists",
  edge: "send-at-a-screen-edge-on-windows",
  clipboard: "clipboard-sharing",
  displays: "switch-between-display-arrangements",
  experimental: "bluetooth-wayland-and-the-tray",
});

// The same rule as GitHub, so that links work in both places.
export const anchor = text => text.trim().toLowerCase().replace(/[^\p{L}\p{N}\s_-]/gu, "").replace(/\s/g, "-");

export function parseHelp(source) {
  const topics = [];
  let target = null, paragraph = null, list = null;
  const heading = title => ({ id: anchor(title), title, blocks: [] });
  for (const line of String(source).split(/\r?\n/)) {
    const [, marks, title] = /^(#{1,3})\s+(.+)$/.exec(line) ?? [];
    if (marks) {
      paragraph = list = null;
      if (marks.length === 1) target = null;
      else if (marks.length === 2) topics.push(target = { ...heading(title), problems: [] });
      else if (topics.length) topics.at(-1).problems.push(target = heading(title));
      continue;
    }
    if (!line.trim()) { paragraph = list = null; continue; }
    if (!target) continue;
    const item = /^- (.+)$/.exec(line)?.[1];
    if (item) {
      if (!list) target.blocks.push({ items: list = [] });
      list.push(item);
      paragraph = null;
    } else if (paragraph) paragraph.text += " " + line.trim();
    else target.blocks.push(paragraph = { text: line.trim() });
  }
  return topics;
}

export function findHelp(topics, id) {
  for (const topic of topics) {
    if (topic.id === id) return { topic, problem: null };
    const problem = topic.problems.find(p => p.id === id);
    if (problem) return { topic, problem };
  }
  return null;
}

// Bold, code and links are the only inline marks in the guide. A link to a
// heading opens it here. The app does not open web pages, so an address is
// shown as text and a link to another file keeps only its label.
function inline(doc, node, text, open) {
  let rest = text;
  while (rest) {
    const mark = /\*\*(.+?)\*\*|`([^`]+)`|\[([^\]]+)\]\(([^)]+)\)/.exec(rest);
    const plain = mark ? rest.slice(0, mark.index) : rest;
    if (plain) node.append(doc.createTextNode(plain));
    if (!mark) return;
    const [, bold, code, label, href] = mark;
    if (bold) node.append(element(doc, "strong", {}, bold));
    else if (code) node.append(element(doc, "code", {}, code));
    else if (href.startsWith("#")) {
      const link = element(doc, "button", { type: "button", class: "link-button", "data-help-link": href.slice(1) }, label);
      link.addEventListener("click", () => open(href.slice(1)));
      node.append(link);
    } else node.append(doc.createTextNode(/^https:/.test(href) ? `${label} (${href.slice(8)})` : label));
    rest = rest.slice(mark.index + mark[0].length);
  }
}

function blocks(doc, list, open) {
  return list.map(({ text, items }) => {
    if (!items) {
      const p = element(doc, "p");
      inline(doc, p, text, open);
      return p;
    }
    const ul = element(doc, "ul");
    ul.append(...items.map(item => {
      const li = element(doc, "li");
      inline(doc, li, item, open);
      return li;
    }));
    return ul;
  });
}

export function mountHelp(doc, sheet, read) {
  const entry = doc.querySelector("[data-help]");
  let topics = null, request = 0;
  const closed = () => {
    request++;
    entry?.setAttribute("aria-expanded", "false");
  };
  function place(title, nodes, opts) {
    entry?.setAttribute("aria-expanded", "true");
    sheet.open("help", title, nodes, { closed, ...opts });
  }
  function index(focusOn) {
    const list = element(doc, "ul", { class: "help-topics" });
    for (const topic of topics) {
      const row = element(doc, "li");
      const choose = element(doc, "button", { type: "button", "data-help-topic": topic.id }, topic.title);
      choose.addEventListener("click", () => showTopic(topic));
      row.append(choose);
      list.append(row);
      if (topic.id === focusOn) queueMicrotask(() => choose.focus?.());
    }
    place("Help", [list]);
  }
  function showTopic(topic, problem) {
    let first;
    const problems = topic.problems.map(item => {
      const box = element(doc, "details", { "data-help-problem": item.id });
      const summary = element(doc, "summary", {}, item.title);
      if (item === problem) {
        box.setAttribute("open", "");
        summary.setAttribute("aria-expanded", "true");
        first = summary;
      }
      box.append(summary, ...blocks(doc, item.blocks, show));
      return box;
    });
    place(topic.title, [...blocks(doc, topic.blocks, show), ...problems],
      { back: () => index(topic.id), backLabel: "All topics", focus: !first });
    first?.focus?.({ preventScroll: true });
    first?.scrollIntoView?.({ block: "start" });
  }
  function show(id) {
    const found = id && findHelp(topics, id);
    if (found) showTopic(found.topic, found.problem);
    else index();
  }
  async function open(id) {
    if (!topics) {
      place("Help", [element(doc, "p", { ...liveStatus }, "Loading help…")]);
      const mine = ++request;
      let loaded;
      try { loaded = parseHelp(await read()); } catch { /* Reported below. */ }
      if (loaded?.length) topics = loaded;
      if (mine !== request) return;
      if (!topics) {
        const again = element(doc, "button", { type: "button", "data-action": "help-retry" }, "Try again");
        again.addEventListener("click", () => open(id));
        place("Help", [element(doc, "p", { ...liveStatus }, "Could not open help. Try again."), again]);
        return;
      }
    }
    show(id);
  }
  const toggle = () => sheet.owner() === "help" ? sheet.close() : open();
  entry?.setAttribute("aria-expanded", "false");
  entry?.addEventListener("click", toggle);
  return {
    open: name => open(HELP[name] ?? name),
    stop() { request++; entry?.removeEventListener("click", toggle); },
  };
}

// Engine notices that report a failure but have no screen of their own.
export const NOTICE_HELP = Object.freeze({
  belum_tersedia: "clipboard",
  tidak_diizinkan: "clipboard",
  bukan_pengendali: "clipboard",
  peer_tidak_dikenal: "clipboard",
  files_skipped: "transfers",
  files_publish_unsupported: "transfers",
  file_too_large: "transfers",
  invalid_name: "transfers",
  nothing_to_send: "transfers",
  source_changed: "transfers",
  transfer_queue_full: "transfers",
  transfer_protocol_violation: "transfers",
  files_no_permission: "access",
  files_peer_offline: "offline",
  pairing_tidak_tuntas: "pairing",
  versi_tidak_cocok: "connect",
  alamat_manual_penuh: "connect",
  tautan_macet: "control",
  lease_berakhir: "control",
  remote_button_interrupted: "regain",
  fokus_tidak_tersedia: "control",
  capture_pemulihan: "control",
  edge_failed: "control",
  edge_send_failed: "edge",
  gagal_simpan: "displays",
});

// The button used next to a failure. Panels can be mounted without the shell.
export function helpButton(doc, ctx, name, about = "") {
  const button = element(doc, "button", { type: "button", class: "link-button", "data-get-help": name }, "Get help");
  if (about) button.setAttribute("aria-label", `Get help · ${about}`);
  button.addEventListener("click", () => ctx.help?.(name));
  return button;
}

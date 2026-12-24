import { validPort } from "./addresses.js";
import { KEY_LABELS } from "./keyboard.js";
import { utf8Length } from "./validation.js";

const MAX_NAME_BYTES = 63; // proto::MAX_NAME_BYTES

/** Port `Chord::is_valid` + aturan desktop (cmd_settings::validate_for): key dikenal dan minimal
 *  satu dari Ctrl, Alt/Option, atau Meta aktif. Shift saja ditolak karena akan memakan ketikan
 *  huruf besar dan simbol di perangkat yang sedang dikendalikan. */
export function chordValid(chord) {
  return !!chord && KEY_LABELS.has(chord.key) && ["ctrl", "alt", "meta"].some((m) => chord[m] === true);
}

/** Validasi Settings (port boleh berupa string dari kontrol). -> { ok, errors: { <bidang>: pesan } } */
export function validateSettings(s) {
  const errors = {};
  const rawName = typeof s?.name === "string" ? s.name : "";
  const name = rawName.trim();
  if (!name) errors.name = "Enter a device name.";
  else if (/[\p{Cc}\u00ad\u061c\u180e\u200b\u200e\u200f\u2028-\u202e\u2060-\u2069\ufeff\ufff9-\ufffb]/u.test(rawName)) {
    errors.name = "Remove control or directional characters from the device name.";
  } else if (utf8Length(name) > MAX_NAME_BYTES) errors.name = `Keep the device name to ${MAX_NAME_BYTES} bytes or less.`;
  const raw = typeof s?.port === "string" ? s.port.trim() : s?.port;
  const port = typeof raw === "string" ? (/^\d+$/.test(raw) ? Number(raw) : NaN) : raw;
  if (!validPort(port)) errors.port = "Enter a whole number from 1 to 65535 for the port.";
  if (!chordValid(s?.chord)) {
    errors.chord = KEY_LABELS.has(s?.chord?.key) && s?.chord?.shift
      ? "Add Ctrl, Alt/Option, or Cmd/Win. Using Shift alone interferes with typing capital letters."
      : "Choose Ctrl, Alt/Option, or Cmd/Win, plus one main key.";
  }
  return { ok: Object.keys(errors).length === 0, errors };
}

// Keep the canonical path for IPC. Only ordinary Windows drives and UNC shares
// have a shorter equivalent. Other device namespaces must stay intact.
export function displayFolder(path, os) {
  if (os !== "windows") return path;
  return path.replace(/^\\\\\?\\(?=[a-z]:\\)/i, "").replace(/^\\\\\?\\UNC\\/i, "\\\\");
}

// Nilai tersimpan satu kontrol, dalam bentuk yang sama dengan read().
function savedValue(field, src) {
  const s = src ?? {};
  if (field === "diagnostics") return s.diagnostics !== false;
  if (field === "receive_dir") return s.receive_dir ?? "";
  if (field === "name") return s.name ?? "";
  if (field === "port") return String(s.port ?? "");
  if (field === "chord_key") return s.chord?.key ?? "";
  if (field.startsWith("chord_")) return !!s.chord?.[field.slice(6)];
  if (field.startsWith("exp_")) return !!s.experimental?.[field.slice(4)];
  return !!s[field];
}

// A chord is one atomic setting even though the form has several controls.
export const patchKey = field => field.startsWith("chord_") ? "chord" : field;

function patchValue(key, settings) {
  return key === "chord" || key === "port" ? settings[key] : savedValue(key, settings);
}

function setField(settings, field, value) {
  if (field.startsWith("chord_")) settings.chord[field.slice(6)] = value;
  else if (field.startsWith("exp_")) settings.experimental[field.slice(4)] = value;
  else settings[field] = value;
}

// Compare display strings in their saved form, retaining the exact folder path.
function normalize(field, value) {
  if (typeof value !== "string" || field === "receive_dir") return value;
  const trimmed = value.trim();
  return field === "port" && /^\d+$/.test(trimmed) ? String(Number(trimmed)) : trimmed;
}

const revision = value => Number.isFinite(value) ? value : null;

// read(field) supplies the current control value, including edits made while
// settings_set is in flight. The model never holds DOM nodes or mutates snapshots.
export function createSettingsDraft(read, enabled = () => true) {
  let latest = null;
  let latestRev = null;
  const touched = new Set();
  const originals = new Map();
  // Locally confirmed controls stay pinned until the matching snapshot arrives.
  let pinned = null;

  const baseValue = f => pinned?.fields.has(f) ? pinned.fields.get(f) : savedValue(f, latest);
  const same = f => normalize(f, read(f)) === normalize(f, baseValue(f));
  const changed = f => enabled(f) && !same(f);
  const hasChanges = () => latest ? [...touched].some(changed) : touched.size > 0;
  const editing = key => [...touched].some(f => patchKey(f) === key);

  function observe(settings, settingsRev, saving = false) {
    const rev = revision(settingsRev);
    if (!settings || (latestRev !== null && (rev === null || rev < latestRev))) return false;
    latest = settings;
    latestRev = rev;
    if (pinned && !saving) {
      const { threshold, exact } = pinned;
      // Older engines provide only a pre-save revision, or no revision at all.
      if (rev === null || threshold === null || (exact ? rev >= threshold : rev > threshold)) pinned = null;
    }
    // A tray action can save the same setting as the draft. Release that
    // exact match so it cannot reappear as an edit on the next snapshot.
    // During Save the snapshot may still describe the pre-save value.
    if (!saving) for (const field of touched) edit(field);
    return true;
  }

  function effective() {
    const out = { ...latest, chord: { ...latest?.chord }, experimental: { ...latest?.experimental } };
    if (pinned) {
      for (const [field, value] of pinned.fields) setField(out, field, field === "port" ? Number(value) : value);
    }
    return out;
  }

  function edit(field, saving = false) {
    const key = patchKey(field);
    // Whitespace being typed is still a draft, even if it would save unchanged.
    if (!saving && latest && read(field) === baseValue(field)) {
      touched.delete(field);
      if (!editing(key)) originals.delete(key);
    } else {
      touched.add(field);
      if (latest && !originals.has(key)) originals.set(key, patchValue(key, effective()));
    }
  }

  function prepare() {
    const before = latest;
    // A reply can pin a value before the corresponding snapshot is published.
    // A state older than that reply must never confirm the next save.
    const sendRev = pinned?.threshold == null ? latestRev : Math.max(latestRev ?? 0, pinned.threshold);
    const fields = new Set(touched);
    const values = effective();
    for (const field of fields) {
      if (enabled(field)) setField(values, field, normalize(field, read(field)));
    }
    const validation = validateSettings(values);
    if (!validation.ok) return validation;
    values.port = Number(values.port);

    const base = effective();
    const patch = {};
    for (const field of fields) {
      if (!changed(field)) continue;
      const key = patchKey(field);
      patch[key] = { before: originals.get(key) ?? patchValue(key, base), after: patchValue(key, values) };
    }
    // Only a newer revision can confirm this operation from an event. When
    // older desktops supplied no initial revision, a separate status check
    // may verify the saved values, without attributing them to this write.
    function confirmed(checked) {
      if (sendRev === null) {
        if (checked !== latest || latest === before) return null;
      } else if (latestRev === null || latestRev <= sendRev) return null;
      const changes = Object.entries(patch);
      if (!changes.length) return null;
      for (const [key, { after }] of changes) {
        if (key === "chord") {
          if (!["ctrl", "alt", "shift", "meta", "key"].every(k => latest.chord?.[k] === after[k])) return null;
        } else {
          const value = key.startsWith("exp_") ? latest.experimental?.[key.slice(4)] : latest[key];
          if (value !== after) return null;
        }
      }
      const result = { settings: latest, settings_rev: latestRev };
      if (sendRev === null) result.matched = true;
      return result;
    }
    return { ok: true, patch, confirmed, accept: reply => accept(reply, { before, sendRev, fields, values }) };
  }

  function accept(reply, { before, sendRev, fields, values }) {
    const rev = revision(reply?.settings_rev);
    if (rev !== null && latestRev !== null && latestRev >= rev) {
      // A newer snapshot may have arrived before the reply.
      pinned = null;
    } else if (reply?.settings && rev !== null) {
      latest = reply.settings;
      latestRev = rev;
      pinned = null;
    } else {
      if (latest === before) latest = values;
      const confirmed = pinned?.fields ?? new Map();
      for (const field of fields) confirmed.set(field, savedValue(field, values));
      pinned = { fields: confirmed, threshold: rev ?? sendRev, exact: rev !== null };
    }

    // Keep edits made after sending and rebase them on the submitted values.
    for (const field of touched) {
      const draft = read(field);
      const submitted = fields.has(field) && normalize(field, draft) === savedValue(field, values);
      if (draft === baseValue(field) || submitted) touched.delete(field);
    }
    for (const field of fields) {
      const key = patchKey(field);
      if (editing(key)) originals.set(key, patchValue(key, values));
    }
    // A control first edited and then reverted during IPC is absent from fields.
    for (const key of originals.keys()) if (!editing(key)) originals.delete(key);
    return rev;
  }

  return {
    get latest() { return latest; },
    observe, effective, edit, prepare, same, hasChanges,
    touched: field => touched.has(field),
    discard() { touched.clear(); originals.clear(); },
    rebase() { originals.clear(); },
  };
}

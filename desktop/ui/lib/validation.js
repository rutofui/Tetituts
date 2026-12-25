// Match the engine's UTF-8 byte limits independently of UTF-16 string length.
const encoder = new TextEncoder();
export const utf8Length = text => encoder.encode(text).length;

// Early feedback for common invalid names. The desktop and storage both
// enforce validate_publish_name, including the UTF-8 component limit.
export function publishNameIssue(name) {
  if (!name) return "Type a name before choosing Rename.";
  if (utf8Length(name) > 255) return "Use a shorter name.";
  if (/[. ]$/.test(name)) return "Remove the space or period at the end.";
  const forbidden = name.match(/[\\/:<>"|?*]/)?.[0];
  if (forbidden) return `Remove “${forbidden}” from the name.`;
  if (/[\p{Cc}\u061c\u200e\u200f\u2028-\u202e\u2066-\u2069]/u.test(name)) return "Remove control or directional characters.";
  const stem = name.split(".", 1)[0].replace(/ +$/, "");
  if (/^\.tetituts-/i.test(name) || /^(con|prn|aux|nul|conin\$|conout\$|(com|lpt)[0-9¹²³])$/i.test(stem)) {
    return "This name is reserved. Choose a different name.";
  }
  return "";
}

export const foldName = name => name.normalize("NFC").toLowerCase();

// Suggest "report (2).pdf" for a name that is already taken. The storage
// layer still refuses to replace files, so a stale suggestion only returns
// as another conflict. `used` holds folded names to skip.
export function keepBothName(entry, used = new Set()) {
  const extension = entry.match(/(?:\.tar)?\.[^. ]{1,12}$/i)?.[0] ?? "";
  // A name such as ".gitignore" is all stem.
  const suffix = extension.length < entry.length ? extension : "";
  const base = entry.slice(0, entry.length - suffix.length);
  const numbered = base.match(/^(.+) \((\d{1,6})\)$/);
  const stem = Array.from(numbered ? numbered[1] : base);
  const first = numbered ? Number(numbered[2]) + 1 : 2;
  for (let n = first; n <= first + used.size + 1; n++) {
    const tail = ` (${n})${suffix}`;
    while (stem.length > 1 && utf8Length(stem.join("") + tail) > 255) stem.pop();
    const name = stem.join("").trimEnd() + tail;
    if (name !== entry && !used.has(foldName(name))) return publishNameIssue(name) ? "" : name;
  }
  return "";
}

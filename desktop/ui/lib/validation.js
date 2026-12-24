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

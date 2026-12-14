// Match the engine's UTF-8 byte limits independently of UTF-16 string length.
const encoder = new TextEncoder();
export const utf8Length = text => encoder.encode(text).length;

// Early feedback for common invalid names. The desktop and storage both
// enforce validate_publish_name, including the UTF-8 component limit.
export function invalidPublishName(name) {
  const stem = name.split(".", 1)[0].replace(/ +$/, "");
  return !name || utf8Length(name) > 255 || /[. ]$/.test(name)
    || /^\.tetituts-/i.test(name) || /[\\/:<>"|?*\p{Cc}\u061c\u200e\u200f\u2028-\u202e\u2066-\u2069]/u.test(name)
    || /^(con|prn|aux|nul|conin\$|conout\$|(com|lpt)[0-9¹²³])$/i.test(stem);
}

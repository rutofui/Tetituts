// Fixture UI. Menerima fixture mentah HANYA dari harness.mjs (objek) atau perintah dev_fixtures.
// Tidak mengimpor berkas di luar desktop/ui/ dan tidak memakai fs.
// Bentuk mentah (kontrak D-a): { state, events: { "<nama berkas tanpa .json>": isi, ... } }.
import { invoke } from "./ipc.js";

function body(reply) {
  if (!reply || typeof reply !== "object") return reply;
  const { type, ...rest } = reply; // eslint-disable-line no-unused-vars
  return rest;
}

/** Ubah fixture mentah menjadi { state, handlers, events } untuk useFake. */
export function toFake(raw) {
  const ev = raw?.events ?? {};
  const handlers = {};
  const reply = (name) => () => structuredClone(body(ev[name]));
  // Enough of docs/troubleshooting.md to open the panel. The real guide has its own test.
  handlers.help_text = () => "# Help\n\n## Connect two computers\n\nSelect **Connect a computer** on both.\n\n### No computers appear\n\nCheck the network.\n";
  if (ev.settings) {
    handlers.settings_get = () => structuredClone(ev.settings);
    handlers.settings_set = () => undefined;
  }
  if (ev.reply_attempt) handlers.pair_with = reply("reply_attempt");
  if (ev.reply_offer) handlers.files_send = reply("reply_offer");
  if (ev.reply_layout) {
    handlers.layout_get = reply("reply_layout");
    handlers.layout_apply = reply("reply_layout");
  }
  return { state: raw?.state, handlers, events: ev };
}

/** Event contoh dari fixture mentah, mis. event("event_pairing_prompt"). */
export function event(raw, name) {
  return raw?.events?.[name];
}

/** Ambil fixture mentah dari perintah dev_fixtures (hanya build dev-hooks). */
export async function load() {
  return toFake(await invoke("dev_fixtures"));
}

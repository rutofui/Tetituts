import { KEY_LABELS, chordProblem, formatChord, isComposingKey, modifierLabels } from "./keyboard.js";

const MODIFIER_KEY = /^(?:Control|Alt|Shift|Meta|OS)(?:Left|Right)?$/;
const MODIFIERS = ["ctrl", "alt", "shift", "meta"];

/**
 * Reads a shortcut from the keyboard after the button is chosen. It never
 * traps the keyboard: Tab, Escape on its own and leaving the window all end it.
 * `show(held)` previews the modifiers being held, or null when nothing is.
 * `take(chord)` receives a shortcut that chordProblem accepts and returns the
 * sentence to announce.
 */
export function shortcutRecorder({ doc, button, status, os, listen, excluded, show, take }) {
  const names = modifierLabels(os);
  let recording = false;
  button.textContent = "Record shortcut";

  function say(text, problem = false) {
    if (status.textContent !== text) status.textContent = text;
    if (problem) status.setAttribute("data-state", "error");
    else status.removeAttribute("data-state");
  }
  function start() {
    recording = true;
    button.setAttribute("data-recording", "");
    button.textContent = "Press the keys…";
    say(`Hold ${names.ctrl}, ${names.alt} or ${names.meta}, then press another key. Esc cancels.`);
    // WebKit does not focus a button that is clicked with the mouse.
    button.focus?.({ preventScroll: true });
  }
  function stop(message = "") {
    if (!recording) return;
    recording = false;
    button.removeAttribute("data-recording");
    button.textContent = "Record shortcut";
    say(message);
    show(null);
  }

  const pressed = event => Object.fromEntries(MODIFIERS.map(key => [key, !!event[`${key}Key`]]));
  function problemWith(event, chord) {
    if (isComposingKey(event)) return "The keyboard’s input method used that key. Turn it off, or choose the keys below.";
    // AltGr reports Ctrl and Alt, but it types characters.
    if (event.getModifierState?.("AltGraph")) return "AltGr types characters on this keyboard. Use the left Alt key.";
    if (!KEY_LABELS.has(chord.key)) return "Tetituts can’t use that key. Press another one.";
    if (excluded().includes(chord.key)) return `${KEY_LABELS.get(chord.key)} isn’t available in this session. Press another key.`;
    return chordProblem(chord, os);
  }
  function onKey(event) {
    if (!recording) return;
    const held = pressed(event);
    const bare = !MODIFIERS.some(key => held[key]);
    if (event.key === "Tab" && (bare || (held.shift && !held.ctrl && !held.alt && !held.meta))) return stop();
    // Nothing pressed here may also run a shortcut of the window or of this page.
    event.preventDefault?.();
    event.stopImmediatePropagation?.();
    if (event.type === "keyup") {
      show(bare ? null : held);
      return;
    }
    if (event.repeat) return;
    if (event.key === "Escape" && bare) return stop("Recording canceled. The shortcut hasn’t changed.");
    show(bare ? null : held);
    if (MODIFIER_KEY.test(event.code)) return;
    const chord = { ...held, key: event.code };
    const problem = problemWith(event, chord);
    if (problem) return say(problem, true);
    stop(take(chord, formatChord(chord, os)));
  }

  listen(button, "click", () => recording ? stop() : start());
  listen(button, "blur", () => stop());
  // On the document, before any other shortcut of the app sees the key.
  listen(doc, "keydown", onKey, true);
  listen(doc, "keyup", onKey, true);
  // The result was saved or dropped, so its announcement no longer applies.
  return { stop, clear() { if (recording) stop(); else say(""); } };
}

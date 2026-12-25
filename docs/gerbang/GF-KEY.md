# GF-KEY — Keyboard layouts, IMEs, dead keys, AltGr, and Ctrl/Cmd swapping

Gate status is pending. No hardware runs are recorded. Leave capability-matrix cell statuses pending when only local evidence is available.

## Objective

Verify keyboard behavior when the controller and target use different layouts. The controller sends physical key positions as HID usages with press or release state. The active layout on the target determines the characters that appear. Ctrl/Cmd swapping is a per-target option. See the plan's item 10 under “Out of scope” and section 5 of the original plan.

The plan does not define special handling for IMEs, dead keys, or AltGr. This gate measures their limits. Mark a case `passed` when it follows the expected semantics. Otherwise mark it `failed` and record one of the following:

- **Limitation.** The feature has limited behavior without corrupting input state. An IME that does not compose is one example.
- **Deviation.** Characters follow the controller's layout, keystrokes disappear or repeat, keys or modifiers stick, or composition interferes with another target. These are defects. Stuck keys are P1.

Documenting a limitation does not advance a matrix row under rule 4. An `X-KEY-*` row can advance only when all required cases pass.

## Devices and prerequisites

| Item | Requirement |
|---|---|
| Devices | Test at least three directed OS pairings, with a different layout on the controller and the target in each pairing. Cover macOS ↔ Windows, macOS ↔ Linux (X11 and Wayland where available), and Windows ↔ Linux. You may also test two devices on the same OS with different layouts, such as a US Mac controlling a German Mac. Use two devices on the same LAN for each pairing. Devices may be reused. |
| Layouts | Use at least US QWERTY, German QWERTZ (AltGr, `@` `€` `\|`, dead key), French AZERTY, and a layout with a dead key (US-International or German `´` `^` `` ` ``). For IME testing, use Japanese Hiragana/Kana, Mandarin pinyin, or Korean on the target. Record the IME used on each OS. Before each step, record the active layout and IME on both devices. |
| Gates | Confirm basic control works on the OS under test. Use GF-MAC2, GF-WIN, GF-X11, or GF-WL on the same build. At minimum, step GF-XXX.2 of the applicable runbook must pass. This establishes whether a later failure is specific to keyboard layout or IME behavior. |
| Tools | Use a plain text editor and a password field or raw keystroke viewer on the target. Examples include `xev` on X11, Keyboard Viewer on macOS, and `showkey` or a documented alternative for viewing input on Windows. Keep a second session available to terminate the process if a key sticks (R-2). |
| Build | Use the normal build without `dev-hooks` on each device. Follow Step 0 of the relevant OS runbook. |

## Step 0. Build and launch

Follow Step 0 of GF-MAC2, GF-WIN, GF-X11, or GF-WL for the participating devices and compositor. Build the desktop app without `dev-hooks` and launch it through the normal path for the OS. Verify native adapters selected using the `CONTROL_SOURCE` and `CONTROL_TARGET` flags. Neither a null nor a mock component qualifies, and `dev-hooks-active.json` must be absent. UI capability reporting is tracked under WS-40 and WS-53.

Record the active layout and IME on each device. On macOS, use System Settings > Keyboard > Input Sources. On Windows, use Settings > Time & language > Language & region. On X11, use `setxkbmap -query`. On Wayland, record the input sources shown in the desktop settings.

## Test steps

Repeat the following block for each direction, from controller to target. Record the controller layout (Lp) and target layout (Lt) for every run.

- **GF-KEY.1. Characters follow the target layout (X-KEY-LAYOUT).** With Lp = US and Lt = DE, press the physical keys labeled Y and Z on the US controller. The target should type `z` and `y`. Repeat with the number and symbol keys (`-`, `=`, `[`, `]`, `;`, `'`, `\`, `/`) and the extra ISO key (`<` `>` `|`), including with Shift. Also test DE → US, FR → US and DE, and US → FR. Characters must match the physical key positions on the target layout. Type 200 random characters and compare the result against a table of expected characters by key position prepared before the test.
- **GF-KEY.2. Matching-layout control.** Use US on both sides, or another shared layout. Verify the characters are identical. Use this result to attribute differences in the other steps to layout changes.
- **GF-KEY.3. Shortcuts on different layouts.** Try common Ctrl/Cmd and Alt shortcuts for copy, paste, cut, undo, select all, find, and save. The controller sends physical key positions. If Lt places a different letter in that position, record whether the target OS acts on its own layout. Verify no modifier sticks.
- **GF-KEY.4. Per-target Ctrl/Cmd swapping (X-KEY-CTRLCMD).** Test a Mac controller with a Windows or Linux target, then a Windows or Linux controller with a Mac target. With swapping off, Cmd+C from a Mac arrives as Win/Super+C. On the controller, open **Workspace → Devices**, select that target and open **Connection and keyboard**. Enable **Swap Ctrl and Cmd**, **Swap Ctrl and Win** or **Swap Ctrl and Super** according to the controller OS. Check the displayed mapping for the receiving OS. This swaps left and right HID Ctrl with the corresponding GUI/Cmd keys. Cmd+C/V/X/A/Z/F/S should arrive as Ctrl+C/V/X/A/Z/F/S, and native Mac Ctrl should arrive as Win/Super. Confirm the setting applies independently to two targets configured differently, and turning it off restores the original behavior without a restart. Change the setting with Ctrl or the system key held during active control. Verify the held chord keeps its original mapping through release, the next press uses the new mapping and no modifier sticks. If it only takes effect with the next session or lease, record the limitation.
- **GF-KEY.5. AltGr (X-KEY-ALTGR).** Use a DE, PL, or other AltGr layout on the target. Press the physical right Alt key (HID RightAlt) on the controller with `Q`, `E`, `7`, `8`, `9`, `0`, and `<`/`>`/`|`. Check the layout's expected symbols, such as `@`, `€`, `{`, `[`, `]`, `}`, and `|`. On Windows, AltGr synthesizes left Ctrl+Alt. Check for a stuck Ctrl or unintended shortcut. macOS uses right Option, while X11 and Wayland use ISO_Level3_Shift (xkb). Test right Option from a Mac controller to a Windows DE target, and AltGr from a Windows DE controller to a Mac target. Record a limitation if the character is unavailable, for example if Windows sends Ctrl+Alt and the target produces no character. Check that Ctrl and Alt release on both ends.
- **GF-KEY.6. Dead keys (X-KEY-DEADKEY).** Use a target layout with dead keys. Test German `´` then `e`, `^` then `a`, and `` ` `` then `o`, plus US-International `'` then `e` and `~` then `n`. Expected examples are `é`, `â`, `ò`, and `ñ`. Also test a dead key followed by Space, which produces the standalone symbol, a double dead key, and a dead key followed by a non-letter. Press a dead key and cross a layout edge before completing the sequence. Record whether composition ends or carries over to the other target. Complete sequences on one target should produce the correct characters. Record any limitation and check whether interrupted composition interferes with another target.
- **GF-KEY.7. IME (X-KEY-IME).** Activate an IME on the target, such as Hiragana or pinyin. From the controller, press the physical keys that produce a composition, for example `n`, `i`, `h`, `o`, `n`, `g`, `o`. Use Space and Enter to convert and confirm, and Escape to cancel. Send the target's IME toggle shortcut from the controller. Record the shortcut per OS, such as Ctrl+Space, Cmd+Space, Win+Space, Caps Lock, or Eisu/Kana. Composition and conversion should happen on the target, with the candidate window shown there. Record limitations such as composition ending when focus moves, or unmapped IME-specific keys. Verify that only physical key positions are sent, the controller's IME does not act during remote control, and unmapped keys are reported as a count.
- **GF-KEY.8. Caps Lock, Num Lock, and special keys.** Compare the controller's Caps Lock with the target's lock state. Test the number pad with Num Lock, media keys, function keys and Fn, Super/Win/Cmd, and PrintScreen. Record each outcome. Check that keys with no target mapping are reported in the unmapped HID list and cause no crash.
- **GF-KEY.9. Stuck modifiers.** After each step, type in a text editor and check a raw keystroke viewer on both devices to confirm no key or modifier is stuck. Repeat by disconnecting while a modifier plus a dead key or AltGr is held. For AP, use the disconnect as the start event and check raw input on the target. All keys must release with measured time + 200 ms ≤ 2 seconds. See [Measuring release timing](README.md#measuring-release-timing-ap).

## Measurements to record

| Measurement | Format | Step |
|---|---|---|
| Directed pairing with OS version and active layout/IME on both devices | Text | All |
| Physical key positions, expected characters, and actual characters per target layout | Table | 1, 2 |
| Character deviations | List and count | 1 |
| Shortcut outcomes on different target layouts | Text | 3 |
| Ctrl/Cmd mapping observed per target | Table | 4 |
| AltGr characters and synthetic modifiers per target OS | Table | 5 |
| Dead key sequences, actual results, and disconnect behavior | Table | 6 |
| IME, composition and conversion, toggle shortcuts, and limitations | Table | 7 |
| Unmapped HID keys and lock or number pad behavior | List | 8 |
| Stuck modifiers or keys, and release time | Count and seconds | 9 |
| Summary of known limitations by pairing | Text | All |

## Pass criteria

For each directed pairing and applicable check:

- GF-KEY.1 and .2 (X-KEY-LAYOUT). All characters follow the target layout, with zero deviations from the reference key-position table across 200 random characters per layout combination. No character follows the controller layout. The layouts in .2 produce identical results.
- GF-KEY.4 (X-KEY-CTRLCMD). Swapping works per target for 7 of 7 shortcuts, toggles without a restart, and does not affect other targets configured differently. Zero modifiers stick.
- GF-KEY.5, .6, and .7 (X-KEY-ALTGR, X-KEY-DEADKEY, and X-KEY-IME). Advance the row only after every case passes with correct characters or composition for the target layout and IME. Record any failed case with a limitation in the Evidence column, with its description, target OS, and layout or IME. Keep the row `pending-validation`. A deviation is a defect and requires a ticket.
- GF-KEY.3 and .8. Record each case. Zero modifiers stick, unmapped keys are reported as a count, and there are zero crashes.
- GF-KEY.9. Zero keys or modifiers stick. After disconnection, the AP-adjusted time to release is measured time + 200 ms ≤ 2 seconds.
- Record all limitations by pairing in the Evidence column for the applicable `X-KEY-*` rows in [the capability matrix](../matriks-kemampuan.md). Limitations do not count as support.
- Pure `keymap` mapping tests do not count as gate evidence. For pairings or items that cannot be run, mark `not-implemented` and leave the related Table B item open.

## Matrix cells covered

This gate closes no grid cells directly. The OS and route gates cover each `os/role/feature/route` cell. When the applicable cases pass, this gate covers Table B items `X-KEY-LAYOUT` (GF-KEY.1 and .2), `X-KEY-IME` (GF-KEY.7), `X-KEY-DEADKEY` (GF-KEY.6), `X-KEY-ALTGR` (GF-KEY.5), and `X-KEY-CTRLCMD` (GF-KEY.4). Record results and limitations in the Evidence column of Table B. Mark a row `validation-passed GF-KEY <date>` only when all of its cases pass for the three required pairings. Name the tested pairings in the evidence and limit claims to those pairings.

## If a test fails

Record the pairing, both OS versions, the active layout and IME on each side, the exact sequence of physical keys, expected and actual characters, a screen recording or raw keystroke viewer output, and whether modifiers stuck. Mark the check `failed` on the results sheet. Keep the Table B row `pending-validation` with evidence “GF-KEY failed <date>, results sheet,” under matrix rule 5. Make no partial claims.

File stuck keys, stuck modifiers, or leaked input at the highest priority (P1) with the adapter owner (WS-20/WS-70/WS-71/WS-72) or the router owner (WS-13, Ctrl/Cmd swapping). Mark a feature limitation `failed` with a “limitation” note. Record it in Evidence, keep the row pending, and reserve P1 for defects.

## Results sheet

```
GF-KEY results
Date:                    Tester:
Commit (git rev-parse HEAD):
Tested pairs (controller OS/version/layout/IME -> target OS/version/layout/IME), one line per pair:
 1.
 2.
 3.
Step 0 by device: build without dev-hooks [ ]  native adapter selected [ ]  layout and IME recorded [ ]
Result per step and pair (passed | failed with note "limit: …" or "deviation: …" | blocked-on-manual-step (H-n) | not-implemented):
 .1  .2  .3  .4  .5  .6  .7  .8  .9
Attach a table of key positions and characters, including AltGr, dead keys, IME, and Ctrl/Cmd swapping:
Supported limits (summary):
Evidence and logs (file paths, recordings):
Release time for .9 by trial (AP; raw / +200 ms):
Table B items (validation-passed | pending-validation with limits in Evidence): X-KEY-LAYOUT = ___  X-KEY-IME = ___  X-KEY-DEADKEY = ___  X-KEY-ALTGR = ___  X-KEY-CTRLCMD = ___
Notes:
```

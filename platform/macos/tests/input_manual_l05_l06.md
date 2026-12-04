# Manual checklist for L-05 and L-06

These checks require physical keys, macOS permissions, and an interactive graphical session. Run them as manual step **H-3** in WS-60. The read-only script `platform/macos/tests/input_manual_l05_l06.sh` checks prerequisites.

- **L-05** tests native macOS capture in Suppress mode. The recorder for profile `b` receives physical input while the local app does not. Verify left and right modifiers, confirm that the emergency shortcut and watchdog restore local input, and check that a held letter delays switching screens until the key is released.
- **L-06** tests the full path from capture in profile `a` through TLS to injection in profile `b`. TextEdit should receive one character per keystroke.

## Prerequisites

Check all boxes before starting. Run the prerequisite script for checks it can automate.

- [ ] **H-1a** The `Tetituts Local Dev` signing identity exists. Create it once in Terminal with `desktop/packaging/create-dev-identity.sh`. Confirm that `security find-identity -v -p codesigning` lists `Tetituts Local Dev`.
- [ ] **H-1b** Install the bundle at `~/Applications/Tetituts-dev/Tetituts.app` with that signing identity and bundle identifier `local.tetituts.desktop`. Run `sh desktop/packaging/install-dev.sh <executable> --identity "Tetituts Local Dev" --replace`. `install-dev.sh` should run without an ad-hoc signing warning.
- [ ] **H-1b (manual)** In System Settings → Privacy & Security, grant **Accessibility** and **Input Monitoring** to `local.tetituts.desktop`. Checking these automatically would prompt for permission.
- [ ] Reserve the GUI session (D-22) so other tests do not use it during this check.
- [ ] The desktop runtime from WS-30 and WS-40 is built with `dev-hooks`. Profiles `a` and `b` can run.
- [ ] TextEdit is available on this Mac. Accessibility and Input Monitoring are enabled for the bundle.

## L-05 — Suppression, recording, emergency shortcut, watchdog, and held keys at screen edges

Start both profiles from the repository root. Choose ports that fit the test setup.

```sh
sh desktop/packaging/run-profile.sh a <port-a> TETITUTS_SINK=record TETITUTS_RECORD_PATH=<recording-a> TETITUTS_RECORD_DETAIL=1 TETITUTS_CAPTURE_MAX_SECS=20 TETITUTS_REQUIRE_TCC=1
sh desktop/packaging/run-profile.sh b <port-b> TETITUTS_SINK=record TETITUTS_RECORD_PATH=<recording-b> TETITUTS_RECORD_DETAIL=1 TETITUTS_CAPTURE_MAX_SECS=20 TETITUTS_REQUIRE_TCC=1
sh platform/macos/tests/input_manual_l05_l06.sh <profile-dir-a> <profile-dir-b>
```

Expect the prerequisite script to exit with status 0 and `dev-hooks-active.json` to be present in both profile directories. `TETITUTS_REQUIRE_TCC=1` turns a missing permission into a test failure.

1. [ ] Open a new blank document in TextEdit and make it the frontmost app. TextEdit should have focus.
2. [ ] Start controlling profile `b` from profile `a`. Pair the profiles once. In profile `a`'s **Layout**, place `b`'s display against the right edge of this Mac's display (D-09 uses pointer movement to detect edge crossing). Release all keys and buttons because the router waits until `any_held` clears. Move the pointer past the right edge. Pairing and layout control names come from WS-40/WS-50. Confirm them in WS-60 before H-3. The local pointer should stop at the edge and hide, and capture on `a` should enter Suppress mode.
3. [ ] Press and release `a`, `b`, and `c` individually. TextEdit should receive no letters. The recorder on `b` should capture each press and release with its key code (`TETITUTS_RECORD_DETAIL=1`).
4. [ ] Press left Shift with `a`, then right Shift with `a`. Repeat with left and right Control, Option, and Command. The recorder on `b` should report the correct key codes for each side and TextEdit should receive no input.
5. [ ] Press the emergency shortcut (**Ctrl+Option+Shift+Escape** by default). Input should return to this Mac. Press `x` and confirm it appears in TextEdit and is absent from the recording on `b`.
6. [ ] Enter Suppress mode again (step 2) and record when it starts. Leave the emergency shortcut alone. Press `q` every two seconds and watch TextEdit. Input should return to this Mac about 20 seconds after suppression starts. TextEdit should receive no `q` before then.
7. [ ] Test crossing the edge with a held key. Return to Suppress mode, hold `h` on the physical keyboard, and move the pointer toward `b`'s edge while holding `h`. Expect the following.
   - The focus switch waits for `h` to be released.
   - Local TextEdit receives a complete press-release pair for `h` after release.
   - The recorder on `b` shows the switch after the release.
8. [ ] Press and release each modifier once after step 7. Confirm that no modifier continues to be sent or stays held on either side.

L-05 passes when steps 3 through 8 produce the expected results. Keep `<recording-b>` and `<recording-a>` with timestamps and keystroke counts.

## L-06 — Full keyboard path to TextEdit

Run profiles `a` and `b` as in L-05. Open a new blank document in TextEdit and make its window the injection target for profile `b` on this Mac.

1. [ ] Start controlling `b` from `a` (see L-05, step 2). Capture on `a` should enter Suppress mode and send keystrokes to `b`.
2. [ ] Type each test character once in `abcdefghijklmnopqrstuvwxyz`, then `0123456789`, then `.,;'/-=`. TextEdit should show the same sequences without missing or duplicate characters. The character count should equal the number of keys pressed.
3. [ ] Use either Shift key to type `a` and `z` in uppercase. TextEdit should contain one `A` and one `Z`.
4. [ ] Hold down `k` for about one second. TextEdit should show the usual automatic repeat without additional duplicates.
5. [ ] Try the same key with the left and right modifier, for example Option+`e` followed by `e` for an accent. The character should match local typing, with no extra characters.
6. [ ] Compare the character count in TextEdit (Edit → Select All, then check the word or character count) with the count of forwarded key-down events in `a`'s recording. The counts should agree and each forwarded keystroke should arrive once.
7. [ ] Save a copy of the TextEdit document as evidence. Close the original without saving if it is no longer needed.

L-06 passes when steps 2 through 6 are correct and no keys are duplicated, dropped, or stuck.

## Emergency recovery

- Try **Ctrl+Option+Shift+Escape** first. The emergency shortcut returns input to this Mac and ends Suppress mode.
- `TETITUTS_CAPTURE_MAX_SECS=20` makes the watchdog restore local input 20 seconds after Suppress mode starts.
- Once input is local, exit each profile using **Tetituts → Quit** or the menu bar icon, if available. If a profile is unresponsive, force quit it from Activity Monitor and record what happened. Physically press and release every modifier afterward to check for stuck keys.
- If a key remains stuck and the emergency shortcut fails, stop testing and record a **P1 failure** for lost or stuck input.

## Record results

Copy this table to the report or [local test results](../../../docs/uji-lokal.md) (WS-60). Use one row per check.

| Check | Steps | Pass / Fail / Blocked | Notes (counts and timings) | Recording path |
|---|---|---|---|---|
| L-05 | 1 through 8 | | | |
| L-06 | 1 through 7 | | | |

- Mark any check that required manual execution but did not run as `blocked-manual`.
- Record the test time and the tested bundle hash by running `shasum -a 256` on the executable inside the bundle.
- File a ticket for the responsible code owner for each failure, with priority P1 through P3 as defined in WS-60 subtask 10.

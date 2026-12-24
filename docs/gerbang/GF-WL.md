# GF-WL: Linux Wayland on GNOME and KDE, both roles and clipboard capabilities

Gate status: Pending. This gate requires physical devices. Local evidence alone cannot advance a matrix cell.

## Objective

Verify the Wayland adapter on a physical Linux PC (`platform/linux/src/wayland/`, Cargo feature `wayland`, code status `app-compiled`). Test control through the InputCapture portal with edge barriers and compositor activation, target input through RemoteDesktop and libei, and clipboard behavior according to each compositor's reported capabilities. Run GNOME and KDE Plasma separately with separate results sheets. A pass on one applies only to that compositor. Use LAN under the criteria in Sections 4 (Linux Wayland), 5, 6, and 8 of the original building plan. The plan excludes native Wayland drag and drop under item 8 because it has no supported third-party app path. Use the drop zone for file transfers.

## Devices and prerequisites

| Item | Requirement |
|---|---|
| Devices | Use Linux PC L in separate GNOME Wayland and KDE Plasma Wayland sessions. You can use the same hardware or two PCs. Companion P can run a known-good build on any OS, including a second Linux PC, on the same LAN. Choose P to cover the [directional pairs](README.md#directional-pairs). GF-WL.3 requires a third device C for Broadcast to subsets. Use L first as target and then as controller under each compositor. GF-LAN.9 (`X-MULTI-3`) covers multiple targets and hub relay. |
| OS | Record distribution, version, kernel, compositor and version (GNOME Shell/Mutter or KWin/Plasma), `xdg-desktop-portal` and backend versions (`-gnome` or `-kde`), libei/EIS, and file manager. Confirm that `echo $XDG_SESSION_TYPE` prints `wayland`, record `echo $XDG_CURRENT_DESKTOP`, and use the portal probe below to record the available interfaces and versions. |
| Build packages | Install Linux Tauri 2 development dependencies (webkit2gtk 4.1, GTK 3, appindicator, and rsvg) and the Rust toolchain. |
| Session | Use a logged-in, unlocked desktop session. Portal permission prompts are compositor UI, and the tester must respond to them. |
| Recovery session | Prepare SSH or another TTY for `kill` if input gets stuck. Record how to stop capture through the compositor if the app shortcut fails. |
| Firewall | Allow the app port (`--port`) on LAN and record changes. |
| Git | Record the built commit hash. |

Use the portal probe in the logged-in test session.

```sh
busctl --user introspect org.freedesktop.portal.Desktop /org/freedesktop/portal/desktop | grep -E "InputCapture|RemoteDesktop|Clipboard"
```

## Step 0. Build and launch

On L, open the repository root. Complete these steps separately for each compositor, in either order.

1. Build the default desktop app without `dev-hooks`. It includes both the X11 and Wayland backends.

   ```sh
   cargo build --locked --release --manifest-path desktop/Cargo.toml
   ```
2. Launch with separate profiles, `gf-gnome` and `gf-kde`. Launch the GNOME profile with the following command.

   ```sh
   desktop/target/release/tetituts-desktop --profile gf-gnome --port 47100
   ```
3. Enable **Settings → General → Device integrations → Wayland**, save and choose **Restart Tetituts**. Verify that the same profile reopens. Record the input, target and clipboard status under the switch before and after each permission prompt. Enable control of other computers too. When both roles request access, verify that each dialog opens on its own in front of the app. Cancel the first prompt and check that the other role still works. Repeat with the opposite decision.
4. Verify native Wayland adapter selection.
   - **a.** Record `XDG_SESSION_TYPE`, `WAYLAND_DISPLAY`, and `DISPLAY`. In `platform/linux/src/lib.rs`, `XDG_SESSION_TYPE=wayland` selects Wayland. When the session type is absent, a nonempty `WAYLAND_DISPLAY` selects it. In the absence of the `wayland` feature, a Wayland session uses a null component without falling back to XWayland, as tested in GF-WL.9.
   - **b.** Check that `dev-hooks-active.json` is absent from the profile directory and that there are no `TETITUTS_*` variables at launch.
   - **c.** After pairing in GF-WL.1, verify reported `Hello.caps` on P. Wayland should report `CONTROL_SOURCE` (controller, `SourceCaps { pointer_observe: false, barriers: true }`) and `CONTROL_TARGET`. It reports `POINTER_ABSOLUTE`, `CLIP_TEXT`, and `CLIP_FILES` only when available. Record the actual `AppState.backends` session and capabilities. Missing grants or an unavailable portal can limit one role while the other continues working. A role cannot pass without the corresponding capability.
   - **d.** The separate Linux `--features dev-hooks` WebView run uses fixtures. It checks UI interactions and cannot establish compositor support.
   - **e.** Record each prompt and response. Check C1 data-control (`ext_data_control_v1` or `zwlr_data_control_v1`) first. In its absence check C2 through the Clipboard portal in the same RemoteDesktop session. Require an explicit `clipboard_enabled` response from Start. Denial or missing support gives C3 with no background clipboard access.
   - **f.** Record the InputCapture, RemoteDesktop, and Clipboard interface versions for each compositor and backend release (`-gnome` or `-kde`) using the non-interactive portal probe. RemoteDesktop's ConnectToEIS requires version ≥ 2. An older portal can advertise v2 while its backend lacks `ConnectToEIS`. Check that remote input is unavailable in both cases, that Settings explains the EIS requirement, and that there is no repeated prompt. Verify startup when InputCapture advertises additional capability bits. Probe InputCapture on startup with `xdg-desktop-portal` initially stopped. `SourceCaps.barriers` may become true only after the portal answers. Check that a late barrier capability updates the running control state and the next peer handshake. Verify recovery after portal availability changes.

## Test steps

Complete all steps on GNOME and then on KDE, with separate results. L → P uses L's InputCapture controller. P → L tests L as a target through RemoteDesktop and libei.

- **GF-WL.1. Pairing and permissions.** Pair with P using a six-digit code and confirm it on both devices. Set directional control, Broadcast, clipboard, and file permissions. Both devices should see each other online.
- **GF-WL.2. Controller edge activation (L → P).** Select P so the target or group prepares capture. In the layout, put P alongside L. Verify barriers for compositor zones. When the pointer reaches the edge, the compositor should activate capture (`Activated`) and forwarding should start. Confirm that no input is sent before activation. Type 200 random characters into an app on P, check that each arrives exactly once, and test clicking and scrolling. Cross back to L and confirm that `release` with a position restores local input. Record the following for each compositor (WS-72).
  1. Record `barrier_id`, `activation_id` and `cursor_position` in `Activated`. Test all four edges, a split edge with two destinations, adjacent monitors on the same machine and a negative monitor origin. On Plasma with InputCapture v1, also check a crossing whose signal omits `barrier_id`. Only a position outside the local zones that matches a single installed segment should select a destination.
  2. Check ordering of `Activated` and the EIS `StartEmulating` sequence. With a nonzero activation ID the two must match before the app can request control. Verify that a missing start releases the pointer and exposes retry after one second. Count any dropped events.
  3. With a position passed to `release`, verify that the cursor returns within 1 px and that a subsequent `Deactivated` does not trigger `ForceLocal`.
  4. Activate repeatedly in quick succession and verify that release using an old `activation_id` does not release the current activation.
  5. Record the libei handshake and `SeatAdded` and `DeviceAdded`. Check whether devices are recreated each time, since capture binds capabilities once at `SeatAdded`.
  6. Record the units of relative libei deltas. Check whether they are unaccelerated logical pixels. If the units differ, `MOTION_SCALE` needs adjustment. Record simultaneous discrete and delta scroll, calibrate `PX_PER_NOTCH`, and verify scroll direction on each compositor against the libinput sign convention.
  7. Open a second portal session. Its activation, closure, clipboard and zone events must leave the Tetituts session unchanged. Verify filtering by session path. Use `top` or `pidstat` to check that `tetituts-wl-ei` uses close to 0% CPU while the session is active and idle, and confirm that event delivery has no additional delay.
- **GF-WL.3. Manual focus and Broadcast (requires C).** With L as controller and P and C as targets, (a) select P with the device picker without crossing an edge and type 100 random characters, (b) broadcast 100 characters to P alone and verify P gets each character once while C gets none, then (c) broadcast to P and C and verify that each receives 100 identical characters. Record each compositor's behavior and UI messages. The portal offers no client-side activation under R-11 and T-8 (Section 5 of `docs/kontrak/kecocokan-port.md`). Manual focus and Broadcast may require prior compositor activation or be reported unavailable. If either is limited, mark the step `failed` with “limit: T-8” and leave the Broadcast cell pending. Treat it as P1 only if the UI leaves the limit unexplained or input is trapped. Without C, mark (b) and (c) `not-implemented`. Record that `Suppress` without activation returns `Unsupported` and the engine hides that path because `SourceCaps.barriers` is true.
- **GF-WL.4. Release and permission denial.**
  - **a.** Decline InputCapture access. Check that local input remains available and that **Settings → Mouse and keyboard → Retry input capture** allows a new request. Verify the other role keeps its grant.
  - **b.** Revoke permission or end the session from compositor settings during capture. Expect `ForceLocal(CompositorReleased)` or `Stopped` and recovery of local input.
  - **c.** Test Ctrl+Alt+Shift+Escape on the controller. In a separate session, give the Tetituts window keyboard focus on the Wayland receiver and use the receiver's own keyboard. A partial chord must leave control active. The full chord must end incoming control once, including on a compositor that delivers only the release of Escape. Set a custom shortcut and confirm the old combination no longer takes back control. Verify **Take back control** with the tray unavailable. If the desktop reserves a combination, document the limitation and verify the compositor's own exit command.
  - **d.** Hold Ctrl and a mouse button while disconnecting. Test termination of L and network disconnection of L. Time P's release of all held input.
  - **e.** Activate in quick succession and verify that a release for an old activation is ignored.
  - **f.** Test `ForceLocal(CompositorReleased)` by pressing the compositor's shortcut, for example Escape, locking the screen, and receiving `Deactivated` or `Disabled` during capture. Verify that `Enable` succeeds again afterward.
  - **g.** Test the T-18 escape path by freezing the client with `kill -STOP` during capture. Record whether the compositor provides its own release, such as Escape or a timeout. The app shortcut and watchdog run in the frozen process, and `Release` on the portal thread can wait behind another portal call.
  - **h.** A portal stall must not freeze the engine. Verify `set_barriers` and `release` return `TimedOut` within 3 seconds and the portal thread does not block app exit.
  - **i.** Test the T-9 limit that `any_held` tracks only observed events. Hold a key before activation and cross the edge. Record any stuck keys on P.
- **GF-WL.5. Monitor changes.** Change layout, resolution, or scale on L while connected, or disconnect and reconnect a display. Cross toward P ten times. Expect barriers installed with a new `rev`, routes active only in valid zones, and zero input sent using old barriers. For each compositor, record:
  - **a.** On desktops that support reconfiguration within a grant, after `ZonesChanged` verify that Tetituts fetches the current zone set, installs the entire set of valid edges with capture disabled and enables capture only when at least one edge is present. Check the new `rev` when the monitor layout changes. Reject one barrier and verify the app drops the partial set and reports the failure.
  - **b.** Stability of monitor IDs. Check `name` in wl_output v4 or xdg_output, for example “DP-1” or “eDP-1.” The make/model and position fallback is unstable (T-11).
  - **c.** Whether fractional scale 1.5 is reported as 1500. `wl_output.scale` alone is integer-only.
  - **d.** Whether the xdg_output logical space exactly agrees with `GetZones` coordinates and dimensions on multiple monitors and at non-unit scales.
  - **e.** Whether each hot-plug `done` produces a distinct snapshot, and how mirrored, overlapping displays are represented (D-11).
  - **f.** Rotation at transforms 90 and 270.
- **GF-WL.6. Target through RemoteDesktop and libei (P → L).** Control L from P. Type 200 random characters into an editor and test click, double-click, scrolling, drag selection, and modifiers. Each keystroke should arrive once and relative motion should work. Test absolute `MoveTo` at four corners and center only when `POINTER_ABSOLUTE` is reported, with error ≤ 1 px. Otherwise verify the UI label and record relative behavior. Record RemoteDesktop consent prompts, token persistence, and app restart behavior. Check the separate UI states for declined consent, a stopped session and an unsupported desktop. For each compositor, record these WS-72 details.
  1. Whether the RemoteDesktop prompt appears during `Start`, requests keyboard and pointer access without screen access, and appears each session with no restore token. On denial, expect `PermissionDenied` and capabilities disabled. Use **Request remote input access** to grant access again. Check that a second click cannot start an overlapping dialog, that a Settings draft survives and that no new prompt appears automatically after a denial.
  2. For KT-2, whether EIS provides `ei_pointer_absolute` without ScreenCast, which the adapter does not open. Do `regions` cover all monitors in the same logical space as `MonitorInfo`, one region per output (A1–A4)? With relative-only motion, measure initial cursor position at lease start because the target cannot place it at the entry edge (T-4).
  3. Units and acceleration of relative motion. Record the ratio of incoming delta to cursor travel.
  4. Record evdev keycodes, `BTN_LEFT/RIGHT/MIDDLE`, `BTN_SIDE/EXTRA`, the target keymap and whether keyboard, pointer, scroll and buttons appear on separate or combined devices. In each direction check F13 through F24, Pause, the application key, and keypad and language keys present on the physical layout. Require one press and release per key or side button. Check that a side button never scrolls.
     - Test both axes and signs. Each wheel notch should arrive once. Eight quarter steps in one direction should add up to two notches. Record physical direction, smooth deltas, discrete events (120 units per notch) and any compositor acceleration. End control after a half step. A new session must start with no leftover fraction.
  5. Verify that the target receives motion, scrolling, buttons and keyboard input with monotonic `frame` timestamps on Mutter and KWin.
  6. Close a session, revoke access and stop the portal in separate trials with a key held. Repeat while also holding the primary mouse button over a test surface. Verify release, local control and the peer's unavailable status. Record release times separately in the receiving app and in the compositor trace. Keep the local mouse still until both are recorded or the observation times out. If the app still shows a drag, check for recovery instructions, then move the receiving computer's pointer slightly without clicking. Record any recovery that needed local motion separately from automatic releases. File transfers should continue when both peers support live availability changes. Check that copies made while clipboard access was unavailable stay private. Request consent again, cross and send a fresh key and copy. Verify that no old input reappears. Repeat with a peer that requires reconnection to update its capabilities.
  7. When the compositor emits `Paused`, for example on lock or VT switch, and what happens on `Resumed`. The adapter calls `start_emulating` again.
  8. Time from `arm()` to valid capabilities including prompt and handshake (T-1). Also test a delayed response to the prompt.
  9. Client key repeat (T-6). Hold a key 2 seconds and record whether the target repeats it. The adapter does not generate repeats itself.
  10. Pending writes after `WouldBlock` flush within 50 ms. Confirm input continues without stalls.
  11. Calibration of `PX_PER_NOTCH`.
- **GF-WL.7. Clipboard capabilities (X-WL-CLIPCAPS).** Record reported `CLIP_TEXT` and `CLIP_FILES` and the backend used. Use selection change signals from C1 or C2. Verify that C3 never reports clipboard access. Test Unicode text (accented Latin, CJK, emoji, and 1 MiB) in both directions without feedback. If `CLIP_FILES` is reported, paste a multi-file selection, nested folders, and Unicode names in L's file manager and compare hashes. Reported capabilities must match what the tests prove. If the compositor lacks a feature, verify that it is shown as unavailable in the UI and that explicit file sending is available. Complete the capabilities table for each compositor.

  On GNOME/Mutter without data-control, try granting and denying Clipboard access separately from input. Copy different Unicode text in both directions at least three times. Copy on each machine while locked. Check that neither private copy is replayed after unlocking, then make a new copy on each side. On a compositor with both `ext` and `wlr` data-control, prefer `ext`. Verify that revoking the session drops C2 capabilities and aborts any pending selection transfers, including a stalled reader. A replacement session must receive its own grant. Verify the change token increments on copy, `peek` reports the correct type, text and file reads work, and another app can paste written content. Verify that an echo `selection` event arrives after the app's own write without incrementing the token twice. Verify data-control protocol availability on each compositor.
  - **a.** Test pasting files from `text/uri-list` and `x-special/gnome-copied-files` in Nautilus, Dolphin, and Thunar. Record results per file manager. Remove `CLIP_FILES` from the reported capabilities if the path fails.
  - **b.** T-13. Check that data the app owns disappears when it exits and whether Klipper takes ownership on KDE.
  - **c.** Test `sensitive` with `x-kde-passwordManagerHint` from KeePassXC, Bitwarden, or Klipper. Test `ours`. Another Tetituts profile in the same session is considered `ours`, and a foreign selection just after a write can be swallowed if there is no echo.
  - **d.** Measure the T-12 check-then-write race window.
  - **e.** Check startup with an unresponsive compositor. Verify that registry discovery times out, the app remains responsive and stale clipboard and monitor capabilities disappear on disconnection.
- **GF-WL.8. Sleep and lock (X-SLEEPLOCK-linux_wayland).** (a) Lock L as target while control is active with Ctrl held, then unlock. Verify release, no remote input on the lock screen, and recovery. Record whether the portal session survives or asks for permission again. (b) Sleep and wake L as target and apply the same checks. (c) Lock or sleep L as controller during control, then verify return to local control and zero stuck keys on P. Move against the edge repeatedly while locked. No input may reach P. On Mutter 46–48, check that any activation on the retained edges is released locally. Other desktops should disarm the edges. After unlocking, verify a new crossing, motion and a fresh key press and release. Repeat with a changed layout. On older Mutter, verify that a new grant restores capture. (d) Record logout and login behavior. (e) On lock, check whether EIS devices report `Paused` and then `Resumed`. Require no stuck input and record any renewed permission prompt when injection resumes.
- **GF-WL.9. No XWayland fallback.** Run a reduced build (`--no-default-features --features ble`) in a Wayland session, then run a build with the feature but with **Settings → General → Device integrations → Wayland** disabled after saving and restarting. In both cases, the app must launch with no control capabilities and a matching UI label. Verify that there is no XWayland capture or injection and the app does not claim input support limited to XWayland windows.
- **GF-WL.10. File transfer and drop zone.** Drop files from the file manager into the Tetituts panel in both directions. Test multiple files, nested directories, empty files, Unicode names, name conflicts, and cancellation. Send a 1 GiB file over IP and compare SHA-256. Record whether the compositor supports dropping from its file manager into the app window and document limitations. Try the [two-step copy](GF-DRAG.md#two-step-copy) to a chosen folder. The continuous gesture is outside the Wayland gate.
- **Three computers.** Put one destination on each side. Check the edge with each destination offline in turn, then reconnect it. Verify the other edge remains usable, each key reaches only the selected destination and no new prompt appears for an unchanged edge. Change a physical edge in the layout and record any request to renew capture access.
- **GF-WL.11. Both roles for each compositor.** Summarize GF-WL.2 through .10 by role for that compositor. This supplies evidence for `X-WL-GNOME` or `X-WL-KDE`.

## Measurements to record

| Measurement | Units or format | Step |
|---|---|---|
| Commit hash, distribution, kernel, compositor and version, portal and backend versions, libei, file manager, and P's OS and model | Text | 0 |
| `XDG_SESSION_TYPE`, `WAYLAND_DISPLAY`, `DISPLAY`, and `XDG_CURRENT_DESKTOP` | Text | 0 |
| L capabilities from `Hello.caps` by compositor | List | 0, 7 |
| Portal permission prompt text, responses, and token persistence | Text | 0, 6 |
| Missing or duplicate key events out of 200 in both directions | Count | 2, 6 |
| Edge activation, manual focus, and Broadcast behavior | Text | 2, 3 |
| Absolute cursor position error, when `POINTER_ABSOLUTE` is reported | Pixels | 6 |
| Release and return to local control for the shortcut or compositor stop, Take back control, process termination, network disconnection, sleep, and lock. Record raw and +200 ms timings under AP with `wev` or a test page. | ms | 4, 8 |
| Characters delivered per target in manual focus and Broadcast (a), (b), and (c) | Count | 3 |
| Successful edge crossings after a monitor change and input forwarded via an obsolete barrier | Count/10 and count | 5 |
| Stale input applied after lease expiry | Count, target 0 | 4, 8 |
| Reported and verified text and file clipboard capabilities and backend path | Table | 7 |
| SHA-256 and 1 GiB transfer time | Hex and seconds | 10 |

## Pass criteria

Score both roles separately on GNOME and on KDE.

- Step 0 requires a build with `wayland` and no test hooks, a verified native Wayland adapter, and populated capabilities.
- GF-WL.2 and .6 require zero missing or duplicate keys, zero input leaking to the controller's local apps after activation, and zero input forwarded before compositor activation. Require position error ≤ 1 px when `POINTER_ABSOLUTE` is reported.
- GF-WL.4 and .8 must release all session keys and buttons and return the controller to local control within measured time + 200 ms ≤ 2 seconds in each trial under AP. Require zero stale inputs after lease invalidation and local input recovery after permission denial, revocation, and compositor release. Record a verified release method. [Measuring release timing (AP)](README.md#measuring-release-timing-ap)
- GF-WL.3 requires (a) 100/100 characters on P through manual focus, (b) 100/100 on P and none on C, (c) identical 100/100 on P and C, and zero stuck keys. Mark a T-8 compositor limitation `failed` with a “limit:” note and leave the cell pending. Reporting a limit is sufficient to avoid P1 if local input remains usable.
- GF-WL.5 requires 10/10 successful activations from valid zones after each monitor change, zero events via old barriers, zero crashes, and zero trapped-input incidents. Mark a compositor that does not reinstall barriers `failed` with a “limit:” note.
- GF-WL.6 requires zero missing or duplicate keystrokes out of 200, correct click, scroll, and modifier behavior, and ≤ 1 px error at all four corners and the center if `POINTER_ABSOLUTE` is reported. Record “Absolute input: yes/no” per compositor in Evidence for `linux_wayland/target/inject/lan`.
- GF-WL.7 (X-WL-CLIPCAPS) requires zero clipboard capabilities reported without evidence from that compositor. Advance `linux_wayland/both/clipboard_text/lan` only when both compositors preserve identical 1 MiB Unicode text with no feedback. Advance `…/clipboard_files/lan` only when both report `CLIP_FILES` and paste files with identical hashes. Correctly reporting unavailable clipboard passes `X-WL-CLIPCAPS`, and affected clipboard grid cells stay pending with the limitation in Evidence.
- GF-WL.9 requires no XWayland fallback.
- GF-WL.10 requires matching hashes for the 1 GiB file and multi-file, directory, and Unicode cases, zero partial files, and destination files only in the receive folder. Both compositors must accept drops from the file manager into the Tetituts panel. If a compositor does not pass the drop to the app, mark `failed` with a “limit:” note and leave the drop zone cell pending.
- A cross-check with `--features wayland`, pure tests, or skipped tests cannot pass the physical gate. Mark unexecuted steps `not-implemented` and leave their cells pending. A compositor result applies only to that compositor.

## Matrix cells covered

The OS identifier for a Wayland session is `linux_wayland`. A cell requires every listed step to pass on both GNOME and KDE. If only one passes, retain `pending-validation` and name the passing compositor in Evidence. GF-LAN must also pass with at least one Linux Wayland PC participating as Device 1 or 2 in GF-LAN.1–.5. An X11 session on the same PC or participation only in GF-LAN.9 does not qualify. GF-WL runs the functional tests over LAN, so GF-LAN does not repeat them. Record compositor limitations without advancing the affected cells. [Capability matrix rule 3](../matriks-kemampuan.md#rules)

| Grid cell | Required steps |
|---|---|
| `linux_wayland/controller/capture/lan` | GF-WL.2, .3, .4, .5 |
| `linux_wayland/target/inject/lan` | GF-WL.6 |
| `linux_wayland/both/clipboard_text/lan` | GF-WL.7 |
| `linux_wayland/both/clipboard_files/lan` | GF-WL.7 |
| `linux_wayland/both/file_transfer/lan` | GF-WL.10 |
| `linux_wayland/both/drop_zone/lan` | GF-WL.10 |
| `linux_wayland/controller/broadcast/lan` | GF-WL.3 (b) and (c), with a third device. A T-8 limitation fails the step and leaves the cell pending. |
| `linux_wayland/both/drag_native/lan` | Verify [two-step copy](GF-DRAG.md#two-step-copy) on each compositor. A single held drag across desktops remains `not-implemented` and `pending-validation`. |

Table B items are `X-WL-GNOME` (GF-WL.11 on GNOME), `X-WL-KDE` (GF-WL.11 on KDE), `X-WL-CLIPCAPS` (GF-WL.7 on both), and `X-SLEEPLOCK-linux_wayland` (GF-WL.8). GF-TS and GF-BLE repeat a subset of the features with a Wayland participant for `linux_wayland/*/*/tailscale` and `linux_wayland/*/*/ble`.

## If a test fails

Record the compositor, step, portal and backend version, build hash, video, and whether input was trapped. Capture app and portal logs with `journalctl --user -u xdg-desktop-portal*`, omitting clipboard data, keystrokes, and private file names. Mark the gate item `failed` for that compositor and retain `pending-validation` on affected cells. In Evidence, record “GF failed <date>” and the results sheet. Open highest-priority P1 issues for trapped, stuck, or leaked input and file corruption, and repeat the relevant steps after fixing them. Document compositor limits such as unavailable background clipboard and absolute pointer input in Evidence and leave affected cells pending.

## Results sheet

```
GF-WL results (one sheet per compositor)
Date:                    Tester:
Compositor: GNOME | KDE    Version:
Commit (git rev-parse HEAD):
Linux PC L: distribution / kernel / portal and backend (version) / libei / file manager / monitor:
XDG_SESSION_TYPE=   WAYLAND_DISPLAY=   DISPLAY=   XDG_CURRENT_DESKTOP=
Device P: OS/version / build:
Third device C (required for .3 (b)–(c)): OS / build:
Route: lan   Network:
Step 0:  default desktop build [ ]  Wayland enabled under Device integrations after restart [ ]  no dev-hooks [ ]  L capabilities populated [ ]  portal prompt answered [ ]
Result per step (passed | failed | blocked-on-manual-step (H-n) | not-implemented), L->P / P->L:
 .1  .2  .3  .4(a-i)  .5  .6  .7  .8(a-e)  .9  .10  .11
Clipboard capabilities (reported and verified):
Measurements (see the Measurements to record table):
Evidence and logs (file paths, recordings):
Table B items: X-WL-GNOME = ___  X-WL-KDE = ___  X-WL-CLIPCAPS = ___  X-SLEEPLOCK-linux_wayland = ___
Grid: each corresponding cell = validation-passed | pending-validation (requires both compositors to pass and GF-LAN to pass with L in a Wayland session as device 1 or 2 in GF-LAN.1–.5; include any observed limits in Evidence)
Release time by trial (AP; raw / +200 ms):
Notes or limits:
```

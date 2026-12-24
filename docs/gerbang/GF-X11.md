# GF-X11: Linux X11 in both roles, with clipboard text and files

Gate status: Pending. This gate requires physical devices. Local evidence alone cannot advance a matrix cell.

## Objective

Verify the X11 adapter under `platform/linux/src/x11/`, initially classified as `adapter-compiled`, on a physical Linux PC running an X11 session in both roles. Test controller capture with pointer and keyboard grabs and raw XInput2 motion, target injection through XTest, RandR monitoring, logind session and power events, clipboard text (`UTF8_STRING`), and file lists (`text/uri-list` and file-manager copy formats). Use LAN under the criteria in Sections 4, 5, 6 (input recovery), and 8 of the original building plan. [Wayland runbook](GF-WL.md)

## X11 mechanism under test (WS-71 correction)

WS-71 subtask B observed the following in Xvfb in Docker. GF-X11.2 must confirm these behaviors on physical hardware running Xorg.

- **Raw XI2 and grabs.** While `GrabKeyboard`, `GrabPointer`, or `XIGrabDevice` holds a grab on the master device, the server suppresses XI2 raw events from the master. Raw events from slave devices (`deviceid == sourceid`) continue. Capture selects `XIAllDevices` on the root window and in both `Observe` and `Suppress` consumes only slave copies to avoid duplicates. This must preserve raw motion at screen edges and detection of the emergency shortcut during the grab.
- **Filtering the app's own XTEST injection.** Reading slave events includes the Virtual core XTEST pointer and keyboard (the `inject::Sink` path). The adapter filters XTEST slave events while this process's injection marker is active, for up to 200 ms after the last injection. It marks each Down or Up before sending it. Holding a key or button does not extend the marker. GF-X11.2 therefore tests filtering in the adapter. Known limits: (i) XTEST events from other clients such as `xdotool` or `onboard` are filtered in the same window, (ii) the adapter identifies the XTEST slave only once at startup and does not handle `XI_HierarchyChanged`, (iii) if the capture thread falls behind by more than 200 ms under load, it can recapture its own injected event, and (iv) physical input from other slave devices is unaffected.
- **Capture limits in `Suppress`.** `GrabKeyboard` consumes media keys such as `XF86Audio*`, but they have no K-1 HID usage mapping and are not sent to the target. XI2 gesture and multitouch events are not captured. Only the master pointer is captured, including touchscreen pointer emulation. Record these as limitations.

## Devices and prerequisites

| Item | Requirement |
|---|---|
| Devices | Use Linux X11 PC L and companion P on the same LAN. P can run any known-good build, including a second Linux PC. Record the OS and version. Choose P to cover the [directional pairs](README.md#directional-pairs). GF-X11.11 requires any third device C for Broadcast to a subset. Use L first as target and then as controller. GF-LAN.9 (`X-MULTI-3`) covers multiple targets and hub relay. Use two monitors for the dual-display test if available and record when the second monitor is unavailable. |
| OS | Record distribution, version, kernel, desktop environment, and file manager, such as Nautilus, Dolphin, Thunar, Nemo, or PCManFM. Verify that `echo $XDG_SESSION_TYPE` prints `x11` and check `loginctl show-session "$XDG_SESSION_ID" -p Type`. Run in native X11. |
| Build packages | Install the Tauri 2 Linux development dependencies (webkit2gtk 4.1, GTK 3, appindicator, rsvg, and OpenSSL), the Rust toolchain, and a C compiler. Record the packages used. |
| Session | Use a logged-in, unlocked desktop session. GF-X11.9 uses logind to test lock and sleep. |
| Recovery session | Open SSH or another TTY (Ctrl+Alt+F3) for `kill` in case the input grab locks the session (R-2). |
| Firewall | Allow the app port (`--port`) on the LAN. Record any `ufw` or `firewalld` rule changes. |
| Git | Record the build commit hash. |

## Step 0. Build and launch

On L, open the repository root.

1. Build without `dev-hooks` or the `wayland` feature.

   ```sh
   cargo build --locked --release --manifest-path desktop/Cargo.toml
   ```
2. Use a separate profile. `--profile` and `--port` are available in regular builds.

   ```sh
   desktop/target/release/tetituts-desktop --profile gf --port 47100
   ```
3. Verify the native X11 adapter.
   - **a.** Backend selection in `platform/linux/src/lib.rs` uses `XDG_SESSION_TYPE=x11` for X11. When the session type is empty, `WAYLAND_DISPLAY` takes precedence for Wayland, followed by `DISPLAY` for X11. A Wayland session without the `wayland` feature uses a null component. It does not fall back to XWayland. Record `XDG_SESSION_TYPE`, `DISPLAY`, and `WAYLAND_DISPLAY` at launch.
   - **b.** Confirm that the `gf` profile directory contains no `dev-hooks-active.json` and the launch environment has no `TETITUTS_*` variables.
   - **c.** After pairing in GF-X11.1, check that L reports `CONTROL_SOURCE`, `CONTROL_TARGET`, `POINTER_ABSOLUTE`, `CLIP_TEXT`, `CLIP_FILES`, `FILE_RECEIVE`, `FILE_SEND`, and `BROADCAST_TARGET` (`Hello.caps` and the support labels on P). Empty capabilities indicate a null component and fail Step 0. WS-40 covers `runtime.rs` calling `platform_linux::adapters()`, and WS-53 covers support labels. Use the WS-40 diagnostic log to prove the selected adapter if the UI viewer is pending. The log path depends on WS-40.
   - **d.** K-9 defines `--self-test` only on macOS. If WS-71/WS-40 adds a Linux self-test, record the tested mode on the results sheet.
   - **e.** Verify X access with `xdpyinfo | head` and `xinput list`. Require XTEST, XInputExtension, and RANDR in `xdpyinfo -ext all | grep -E "XTEST|XInputExtension|RANDR"`.
   - **f.** In GF-X11.2, confirm that the grab suppresses physical mouse and keyboard input to local apps on L as soon as remote control starts.

## Test steps

L → P means L controls P. In P → L, swap roles.

- **GF-X11.1. Pairing and permissions.** Pair with P using the six-digit code and confirm on both devices. Configure control, Broadcast, clipboard, and file permissions by direction. Verify that each device shows the other online.
- **GF-X11.2. Capture and control (L → P).** Cross the edge and type 200 random characters into an app on P. Test click, double-click, scroll, drag selection, extra buttons, and Shift, Ctrl, Alt, Super, and AltGr if available. L's grab must suppress local input during control without leaking keystrokes, and P must receive exactly one copy of each input. Confirm that raw relative XInput2 motion continues past L's screen edge and that the emergency shortcut works during the grab, as expected from the slave event mechanism. Verify that L filters its own injected XTEST events while L is controlling and receiving injected input, for example using alternating control sessions. Repeat under high CPU load and record any echo. As a control, inject with another process, using `xdotool key a` outside the 200 ms marker window, and check that capture receives the input. Record the known limitations that `Suppress` consumes media keys such as `XF86AudioMute` without forwarding them and that gesture and multitouch events are not captured.
- **GF-X11.3. XTest injection (P → L).** Control L from P. Type 200 random characters into a text editor. Test click, double-click, scrolling in the correct direction, and absolute `MoveTo` at the four corners and center, starting with one monitor. Require exactly one event per keystroke, correct modifiers, and absolute position error ≤ 1 px using `xdotool getmouselocation` or a screenshot with pixel markers. Unmapped keys must be reported in a count and must not crash the app. In a mixed environment, record what happens in XWayland and native Wayland windows. Preserve XWayland rejection.
- **GF-X11.4. Modifiers and key repeat.** Hold Shift, Ctrl, Alt, or Super while crossing the edge, then release. Check for zero stuck keys on both devices. Key repeat must follow the target's system delay and repeat rate and stop on `Up`. Record `xset q` and `xinput` observations after the test and verify that no buttons or keys remain held.
- **GF-X11.5. Input release.**
  - **a.** While controlling P with Ctrl and a mouse button held, press the default emergency shortcut Ctrl+Alt+Shift+Escape. Verify that L returns to local control and P releases all held input. Measure timing.
  - **b.** Choose **Take back control** on the target.
  - **c.** Terminate the process on L with `kill -9` while Ctrl and the mouse button are held. Verify that P releases all held input and the X server frees the grab when the client exits, restoring local input on L. Measure timing.
  - **d.** Disconnect L from the network with the app still open. Verify the same release and recovery.
  - **e.** Exercise an unresponsive X path, for example with `kill -STOP` on the app process or under heavy load. Record whether recovery follows the design (grab release or `ForceLocal`) and whether local input remains usable.
  - **f.** Verify the `held.rs` tracking on target L. After cleanup, no keys or buttons may remain held.
- **GF-X11.6. RandR monitoring.** Verify that monitor identification highlights the correct monitor, identified by RandR output name, and that layout matches `xrandr`. With a second monitor, verify that crossing is limited to active edge segments. Change display resolution or position with `xrandr` while connected and verify a layout refresh. Disconnect and reconnect an output and verify no crash. Record HiDPI scaling.
- **GF-X11.7. Clipboard text.** In both directions, copy Unicode with accents, CJK, and emoji, including a 1 MiB sample. Copy quickly in succession. Verify no feedback loop and no announcement of sensitive content. Close the source app and check whether the `CLIPBOARD` selection remains readable. Record behavior with the desktop clipboard manager enabled and disabled. Paste text from P into GTK, Qt, and terminal apps on L.
- **GF-X11.8. Clipboard files.** Before the run, record the target file managers, at least one and preferably the desktop environment's default. Copy from each on L and paste on P, then copy from P and paste on L. Cover multiple files, nested folders, empty files, Unicode names, and naming conflicts. The UI must show **Preparing files. You can still use your local clipboard.** followed by **Ready to paste**. Verify that each tested file manager reads `text/uri-list` and its own offered formats, such as `x-special/gnome-copied-files` or `application/x-kde-cutselection`. Record results by file manager, such as Nautilus, Dolphin, and Thunar. URLs on L must point to its cache and pasted files must match source hashes. A new copy during transfer cancels the earlier one. Revoking permission must clean up.
- **GF-X11.9. Sleep and lock (X-SLEEPLOCK-linux).** (a) With L as target and Ctrl held during control, lock it (for example `loginctl lock-session`), then unlock it. The target must release held input, ignore remote input on the lock screen, and recover according to design. (b) Repeat by suspending L with `systemctl suspend` and waking it. Verify that permissions persist. (c) Lock or suspend L while it controls P. L must return to local control, P must have no stuck keys, and the grab must work again after wake. (d) With the MIT-SCREEN-SAVER extension present, activate the screen saver on L while Ctrl and a mouse button are down on P. Check that P releases them, the locker can acquire both grabs, and Tetituts cannot take the grabs back until the saver stops. Check a fresh crossing and the emergency shortcut after unlock. (e) Record what happens after logout and login.
- **GF-X11.10. File transfer and drop zone.** Use the drop zone on L and P by dropping files from their file managers into the app. Record the file managers used. Cover multiple files, nested folders, empty files, Unicode names, rename and skip conflict handling, cancellation, and sources that change during transfer. Send a 1 GiB file over IP and compare SHA-256 with `sha256sum`. Record behavior for file names sent from Windows that contain characters invalid on other operating systems.
- **GF-X11.11. Broadcast to subsets (controller role, requires C).** With L as controller and P and C as targets, (a) Broadcast only to P and type 100 random characters into an editor. P must receive all 100 exactly once and C must receive none. (b) Broadcast to P and C and verify identical 100-character input. (c) Stop Broadcast and verify zero stuck keys with `xev` or another raw input viewer. Without C, mark the step `not-implemented`.

## Measurements to record

| Measurement | Units or format | Step |
|---|---|---|
| Commit hash, distribution, kernel, desktop environment, file manager, X server version, and P's OS and model | Text | 0 |
| `XDG_SESSION_TYPE`, `DISPLAY`, and `WAYLAND_DISPLAY` | Text | 0 |
| L capabilities from `Hello.caps` | List | 0 |
| Missing or duplicate key events out of 200 in each direction | Count | 2, 3 |
| Absolute position error at four corners and center | Pixels | 3, 6 |
| Held keys and buttons after the test | Count, target 0 | 4, 5 |
| Echoes from the app's injection at idle and under load, whether capture saw the other process's injection, and whether media keys in `Suppress` reached P (a known limit) | Count and yes/no | 2 |
| Release and return to local control after emergency shortcut, Take back control, process termination, network disconnection, unresponsive X, sleep, or lock. Record raw and +200 ms under AP. | ms | 5, 9 |
| RandR identification, per-monitor position error, and `xrandr` changes | Table | 6 |
| Characters received per target in Broadcast (a) and (b) | Count | 11 |
| Stale inputs applied after lease expiry | Count, target 0 | 5, 9 |
| Clipboard formats read and results per file manager | Table | 8 |
| SHA-256, time for 1 GiB, and clipboard status | Hex and seconds | 8, 10 |

## Pass criteria

- Step 0 verifies a build without test hooks, a native X11 adapter, populated capabilities, and an X11 session.
- GF-X11.2–.4 have zero missing or duplicate keystrokes, no local leakage, absolute position error ≤ 1 px, and zero stuck keys. In GF-X11.2, require zero echoes from the app's own injection while idle or under CPU load, capture of injection from a different process outside the marker window, and detection of the emergency shortcut with the grab active. Record echoes that occur only under load as XTEST limitation (iii) and leave affected cells pending.
- GF-X11.5 and .9 release every session key and button and return the controller to local control with measured time + 200 ms ≤ 2 seconds under AP in each trial. Require zero stale inputs after lease invalidation, a working emergency shortcut and Take back control, and recovery of local input on L after an X crash or stall. [Measuring release timing (AP)](README.md#measuring-release-timing-ap)
- GF-X11.6 highlights the correct monitor for every output, matches `xrandr --listmonitors`, and verifies `MoveTo` corner error ≤ 1 px on each monitor. Require zero crossings outside active segments, layout updates within 5 seconds after changing resolution or position with `xrandr`, and zero crashes during output reconnection. With no second monitor, mark the multi-monitor test `not-implemented` and leave `linux/target/inject/lan` pending.
- GF-X11.7, .8, and .10 require identical text without feedback, matching file hashes, and zero partial files. Every file manager targeted in the GF-X11.8 results sheet must paste files with matching hashes in both directions. Name each verified manager in Evidence for `linux/both/clipboard_files/lan`. Record failures for additional tested file managers as limitations.
- GF-X11.11 requires P to receive 100/100 characters and C none in (a), both targets to receive identical 100/100 in (b), and zero stuck keys in (c).
- `cargo test`, Xvfb, cross-compilation, and skipped tests provide separate evidence. Mark any steps that cannot run `not-implemented` and leave their cells and items pending.

## Matrix cells covered

All listed steps must pass on the `lan` route in GF-X11, and GF-LAN must pass with a Linux X11 PC as Device 1 or 2 in GF-LAN.1–.5. Participation only in GF-LAN.9 does not qualify. GF-LAN does not repeat the functional tests. Record limitations without advancing affected cells. The matrix OS for X11 is `linux`. [Capability matrix rule 3](../matriks-kemampuan.md#rules)

| Grid cell | Required steps |
|---|---|
| `linux/controller/capture/lan` | GF-X11.2, .4, .5 |
| `linux/target/inject/lan` | GF-X11.3, .4, .5, .6 |
| `linux/both/clipboard_text/lan` | GF-X11.7 |
| `linux/both/clipboard_files/lan` | GF-X11.8 |
| `linux/both/file_transfer/lan` | GF-X11.10 |
| `linux/both/drop_zone/lan` | GF-X11.10 |
| `linux/controller/broadcast/lan` | GF-X11.11 with a third device |
| `linux/both/drag_native/lan` | GF-DRAG per direction. Initially `not-implemented`. |

The Table B item is `X-SLEEPLOCK-linux` (GF-X11.9). GF-TS and GF-BLE repeat a subset of features with a Linux X11 participant for `linux/*/*/tailscale` and `linux/*/*/ble`. GF-BLE also requires the Linux BLE adapter in `platform/ble`.

## If a test fails

Record the step, distribution, desktop environment, file manager, X server version, session variables, build hash, app logs without clipboard content, keystrokes, or private file names, screen recording, and whether input was stuck. Mark the item `failed` and retain `pending-validation` for the affected cells. In Evidence, record “GF failed <date>” and the results sheet. Treat leaked or stuck input, file corruption, and data disclosure as highest-priority P1 defects, and rerun the affected steps after a fix.

## Results sheet

```
GF-X11 results
Date:                    Tester:
Commit (git rev-parse HEAD):
Linux PC L: distribution / kernel / desktop environment / file manager / X server / monitor:
XDG_SESSION_TYPE=      DISPLAY=      WAYLAND_DISPLAY=
Device P: OS/version / build:
Third device C (required for .11): OS / build:
Target file manager (record it before the run):
Route: lan   Network:
Step 0:  build without dev-hooks [ ]  dev-hooks-active.json absent [ ]  L capabilities populated [ ]  XTEST/XI2/RANDR available [ ]  grab suppresses local input [ ]
Result per step (passed | failed | blocked-on-manual-step (H-n) | not-implemented), L->P / P->L:
 .1  .2  .3  .4  .5(a-f)  .6  .7  .8 (by file manager: )  .9(a-d)  .10  .11
Measurements (see the Measurements to record table):
Evidence and logs (file paths, recordings):
Table B item: X-SLEEPLOCK-linux = ___
Grid: each corresponding cell = validation-passed | pending-validation (a pass also requires GF-LAN to pass with L in an X11 session as device 1 or 2 in GF-LAN.1–.5; include any observed limits in Evidence)
Release time by trial (AP; raw / +200 ms):
Notes or limits:
```

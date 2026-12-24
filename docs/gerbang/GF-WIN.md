# GF-WIN: Windows as controller and target

Gate status: Pending. This gate requires physical devices. Local evidence alone cannot advance a matrix cell.

## Objective

Verify the `platform/windows` adapter, initially classified as `adapter-compiled`, on a physical Windows PC in both roles. Test low-level hooks and suppression on the controller, `SendInput` on the target, mixed DPI, UIPI restrictions, clipboard text and file lists, the file receiver's staging and no-overwrite moves and rejection of reparse points, and sleep and lock. Use the `lan` route. Criteria come from Sections 4, 5, 6 (input recovery), and 8 of the original building plan.

## Devices and prerequisites

| Item | Requirement |
|---|---|
| Devices | Use Windows PC W and companion P on the same LAN. P can run any OS, including a second Windows installation, with a known-good build. Record the companion OS and version. Choose P to cover the [directional pairs](README.md#directional-pairs). GF-WIN.11 requires a third device C running any OS. Use W first as target and then as controller. GF-LAN.9 (`X-MULTI-3`) covers multiple targets and relaying through the hub. Mixed DPI requires two monitors with different scales on W, such as 100% and 150% or 200%. X-WIN-UIPI and file receiver tests need an administrator account to open elevated windows. |
| OS | Use Windows 10 or 11, record the version and build from `winver`, and install the WebView2 runtime required by Tauri. |
| Build tools | Use Rust `stable-x86_64-pc-windows-msvc` and the Visual Studio Build Tools C++ workload. Build natively on W. Cross-compilation only establishes `adapter-compiled` status. |
| Session | Use a logged-in, unlocked desktop session. GF-WIN.8 tests the login screen and UAC secure desktop as OS limitations. |
| Recovery session | Arrange a way to terminate the process before testing capture, using RDP, SSH, another PowerShell session, or Ctrl+Alt+Del followed by Task Manager if local input gets stuck. |
| Firewall | Allow the app on private networks. Record the Windows Defender Firewall prompt and the chosen response. |
| Git | Record the build's commit hash. |

## Step 0. Build and launch

On W, open PowerShell at the repository root.

1. Build the desktop app without `dev-hooks`. This gate uses the built executable. GF-DIST covers the signed installer.

   ```powershell
   cargo build --locked --release --manifest-path desktop\Cargo.toml
   ```
2. Launch with a separate profile. `--profile` and `--port` are available on regular builds.

   ```powershell
   desktop\target\release\tetituts-desktop.exe --profile gf --port 47100
   ```
3. Verify the native Windows adapter.
   - **a.** Check that the `gf` profile directory contains no `dev-hooks-active.json` and that the launch environment has no `TETITUTS_*` variables. Stop if test hooks are active.
   - **b.** After pairing in GF-WIN.1, verify that W reports `CONTROL_SOURCE`, `CONTROL_TARGET`, `POINTER_ABSOLUTE`, `CLIP_TEXT`, `CLIP_FILES`, `FILE_RECEIVE`, `FILE_SEND`, and `BROADCAST_TARGET` through `Hello.caps` and the support labels shown on P. Empty capabilities indicate a null adapter and fail Step 0. The UI viewer depends on WS-40 (the `cfg` branch in `runtime.rs` calls `platform_windows::adapters()`) and WS-53 (support labels). Use the WS-40 native adapter diagnostic log when the viewer is unavailable. The log path depends on WS-40.
   - **c.** K-9 defines `--self-test` on macOS only. If WS-70/WS-40 adds a Windows mode, update this check and record the actual mode on the results sheet.
   - **d.** When control starts in GF-WIN.2, confirm that W's physical mouse and keyboard no longer send input to local apps. This verifies that the low-level hook is suppressing local input.

## Test steps

W → P means W is the controller and P is the target. In P → W, swap the roles. Record the DPI and scale of each monitor and W's keyboard layout.

- **GF-WIN.1. Pairing and permissions.** Pair W and P in the UI. Verify that the six-digit codes match and confirm on both devices. Configure control, Broadcast, clipboard, and file permissions per direction. Both devices must appear online and the firewall must allow their connection.
- **GF-WIN.2. Capture and control (W → P).** Set the layout, cross the edge, and type 200 random characters into an app on P. Test click, double-click, scroll, drag selection, and extra buttons. W's hook must suppress local input while controlling remotely. P must receive each event exactly once. Verify zero local keystroke leakage on W and zero echo from recapturing injected events. Also run these WS-70 cases, which had yet to be verified on Windows when the plan was written.
  - **a. System cursor recovery.** Confirm the recovery process starts with input capture. During `Suppress`, terminate only the main process. Check whether the cursor reappears without relaunching and record the elapsed time. In a separate run, end both processes. Relaunch Tetituts in the same session and confirm it recovers a marked change. Verify that opening a second profile leaves an active controller alone, an ordinary startup leaves the scheme untouched and loss of the helper alone releases hidden input. Repeat across lock and unlock. Confirm that quitting the controller also closes its helper before an update.
  - **b. Target cursor speed.** `Motion` uses logical pixels. Move the physical mouse the same distance at 100%, 150%, and 200% controller scaling. Record target cursor distances and verify that they match at all three scales.
  - **c. Accelerated input deltas.** The capture path subtracts the anchor from the hook position (the accelerated T-3 variant, without Raw Input). Record any observed or measured difference from raw motion and whether hook `pt` behaves as assumed while the hook consumes the event. This behavior still requires physical evidence.
  - **d. Elevated window and pen or touch input.** While in `Suppress`, bring an elevated terminal to the foreground, then repeat with pen or touch input. Record any `ForceLocal(TapTimeout)` or hook reinstall and verify that local input recovers. The adapter detects hook removal by comparing `GetLastInputInfo` with the latest callback and uses a 1.5-second threshold.
- **GF-WIN.3. SendInput (P → W).** Control W from P. Type 200 random characters in Notepad. Test click, double-click, and scroll, with 1/120-tick increments and correct direction. Verify absolute `MoveTo` at four corners and the center of the virtual desktop, starting with a single monitor. Require each key exactly once, absolute position error ≤ 1 px at every point (use a cursor reading tool or screenshots with pixel markers), and correct Shift, Ctrl, Alt, and Win modifiers, including left and right variants.
- **GF-WIN.4. Emergency shortcut, system hook removal, and input release.**
  - **a.** Press Ctrl+Alt+Shift+Escape during control with Ctrl and a mouse button held. Verify return to local control at W, release of all session keys and buttons on P, and record the time.
  - **b.** Select **Take back control** on P.
  - **c.** Terminate the process on W in Task Manager while Ctrl and a mouse button are held. Verify that P releases both, and record the time.
  - **d.** Disable W's network adapter without closing the app. Verify the same release and time.
  - **e.** Run W under high CPU load during capture. The hook should stay active. If Windows removes it under `LowLevelHooksTimeout`, verify `ForceLocal` and local input recovery. Record what occurs. The adapter detects removal with `GetLastInputInfo` compared to the last callback under T-7 and does not inject a tagged probe. Also run GF-WIN.2d.
  - **f.** Measure the capture watchdog with the default product timing (D-20). `TETITUTS_CAPTURE_MAX_SECS` is only for `dev-hooks` builds.
- **GF-WIN.5. Mixed DPI (X-WIN-DPI).** Test W with two monitors at 100% and 150%, then 100% and 200%, including positions to the left, right, and above. Include a differently scaled display below the other, offset and aligned to its right or bottom edge (for example, a 4K display at 200% below and aligned at the right). Verify crossings across the entire shared edge. Identification must highlight the correct monitor. Logical layout (D-11) must preserve adjacency without overlap, cross-monitor motion must follow a straight line in logical coordinates, and `MoveTo` must reach each monitor corner within 1 physical pixel. Cross the edge from and to P on every monitor. While connected, change scale in Settings → Display, then disconnect and reconnect a monitor. Verify refresh, preserved layout, and routes active only while available, with no crashes. Repeat in both roles. Also verify these WS-70 physical layouts. The reported bounds come from randomized host tests.
  - **a.** Three monitors in a row, for example 1920×1080 at 100%, primary 2560×1440 at 125%, and 1920×1080 at 100%. Cross A → B → C and back without sticking at B's right edge.
  - **b.** A primary laptop at 200% below two external monitors, each covering half its edge. Cross from the laptop to each upper monitor and back.
  - **c.** Confirm that the editor shows no gaps between those Windows monitors.
  - **d.** A primary laptop at 2880×1800 and 200%, a 2560×1440 monitor at 125% directly above it, and a 1920×1080 monitor at 100% to its left and aligned with its bottom. Verify crossing the full shared edge from the laptop to the upper monitor, moving left to the side monitor, and returning. The editor should show the upper monitor flush against the laptop.

  Layout placement now prioritizes displays that physically touch. In randomized host tests, missing adjacency was 0.08% for 3 monitors and 0.9% for 4 (test seed), and 0.27% and 1.46% (review generator). The previous figures of 6.4% for 3 and 16.0% for 4 used an order that ignored physical contact. The remaining limit occurs in three-display contact cycles, with a laptop below and touching two displays (16 of 1,232 cases), or a laptop with an upper and side monitor that also touch each other (11 of 270). Record any lost neighbor in these arrangements as a known limit. That observation alone neither passes nor fails the cell.
- **GF-WIN.6. UIPI (X-WIN-UIPI).** As W is controlled by P, open an elevated Command Prompt or Task Manager using **Run as administrator**. Verify that the OS rejects input to the elevated window and that the app reports dispatch failure through the UI or diagnostics. Check for zero stuck keys and zero crashes, and verify input to non-elevated windows still works. Record whether running Tetituts as administrator changes the outcome and whether the observed behavior is accepted as a documented limit.
- **GF-WIN.7. Clipboard text and files.** Test both directions. For text, copy Unicode with accents, CJK, and emoji, including 1 MiB and rapid successive copies. Verify that text does not bounce back and that password manager content marked sensitive is not announced. For files, copy from Explorer on W, including multiple files, nested folders, empty files, Unicode names, and name conflicts. Verify **Preparing files. You can still use your local clipboard.** followed by **Ready to paste**. Paste into an empty folder with Explorer or P's file manager, and compare hashes. Repeat P → W with Explorer on W. Confirm that file URLs or lists on the Windows clipboard point to W's cache.
- **GF-WIN.8. Sleep, lock, and secure desktop (X-SLEEPLOCK-windows).**
  - **a.** With W as target and Ctrl held during control, press Win+L, then unlock. Input must release, the lock screen must receive no remote input, and the session must recover according to design.
  - **b.** Put W to sleep and wake it while it acts as target. Apply the same checks and verify that permissions are preserved.
  - **c.** With W as controller, lock or sleep W during control. It must return to local control, leave no keys held at P, and reinstall the hook after wake.
  - **d.** Record behavior on the secure desktop (UAC or Ctrl+Alt+Del) and verify zero stuck keys.
  - **e.** With the app running in the tray, log out and back in. Record the outcome.
  - **f.** If `powercfg /a` lists “Standby (S0 Low Power Idle),” record the output and test Modern Standby (S0ix, T-15 in Section 5 of `docs/kontrak/kecocokan-port.md`). While W is the target and Ctrl is held, trigger standby with the power button or laptop lid. `PBT_APMSUSPEND` may be absent. Measure input release under AP and check session recovery after wake. Record whether `PBT_APMSUSPEND` and `PBT_APMRESUME*` occur. The adapter maps sleep only from those messages. Mapping display-off to `WillSleep` was removed under T-14. Verify that a display turning off while idle, with no system sleep, does not lock control or trigger a `Locked` rejection. If Modern Standby is unavailable, mark the step `not-implemented` and attach `powercfg /a` output.
- **GF-WIN.9. File receiver (X-WIN-RECEIVER).** Use the drop zone and direct file transfer to send files and directories to W. Exercise these cases:
  - macOS/Linux source names containing characters invalid on Windows (`<>:"\|?*`), names ending with a dot or space, reserved names `CON`, `NUL`, and `COM1`, paths longer than 260 characters, names distinguished only by case on a case-insensitive volume, and names with different Unicode normalization.
  - Receive folders without write permission or with restrictive ACLs. Test a different drive and verify staging on the destination volume. Use a synchronized folder such as OneDrive if available. Verify success in Desktop or Documents redirected by OneDrive Known Folder Move.
  - Source symlinks and junctions must be skipped with notice. Destination junctions, symlinks, and reparse points must be rejected. Test a full disk on a small volume.
  - When antivirus or another process holds the file during publication, the entry must stay staged and a `Conflict` dialog must appear. Release the file and retry successfully. Windows can report `Conflict` for a name collision, a busy file, or a permission error (`ERROR_ACCESS_DENIED` or `ERROR_SHARING_VIOLATION` that persists after retries). The UI offers rename and skip in these cases. Retries share a 2-second budget per publish call across entries. Verify that retries do not stall a call for more than about 2 seconds.

  Each case must either publish the complete data under a safe, recorded name or fail cleanly with a clear message. Verify intact hashes, zero partial files, no overwrite without consent, and no writes outside the receive folder.
- **GF-WIN.10. 1 GiB transfer and drop zone.** Transfer a 1 GiB file over IP in both directions and verify SHA-256 using `Get-FileHash`. Drop a file into W's drop zone with a receive folder selected. Test cancellation and network disconnection midway through a transfer and verify that no temporary files remain.
- **GF-WIN.11. Broadcast to subsets (controller role, requires C).** Use W as controller with P and C as targets. (a) Broadcast only to P and type 100 random characters with editors open on the targets. P must receive 100 characters exactly once and C must receive zero. (b) Broadcast to both targets and verify that both receive identical 100-character input. (c) Stop Broadcast and check the raw input viewer on both for zero stuck keys. Without C, mark the step `not-implemented`.

## Measurements to record

| Measurement | Units or format | Step |
|---|---|---|
| Commit hash, Windows version (`winver`), WebView2 version, and companion OS version and model | Text | 0 |
| Capabilities reported by W (`Hello.caps`) | List | 0 |
| DPI scales and monitor arrangement | Percent and diagram | 5 |
| Missing or duplicate keystrokes out of 200, in both directions | Count | 2, 3 |
| Absolute position error at four corners and center of each monitor | Pixels | 3, 5 |
| Release and return to local control after emergency shortcut, Take back control, process termination, network disconnection, sleep, lock, and Modern Standby. Record raw and +200 ms timing under AP. | ms | 4, 8 |
| Characters received by target during Broadcast (a) and (b) | Count | 11 |
| Stale inputs applied after the lease ended | Count, target 0 | 4, 8 |
| Input outcome and error messages for elevated windows | Text | 6 |
| SHA-256, 1 GiB transfer time, and clipboard status | Hex and seconds | 7, 10 |
| File receiver cases with input name, publish or rejection result, and message | Text | 9 |

## Pass criteria

- Step 0 uses a build without test hooks, confirms the native adapter, and verifies its capabilities.
- GF-WIN.2 and .3 have zero missing or duplicate key events, zero leakage to the controller's local apps, absolute pointer error ≤ 1 px, and correct modifier behavior.
- In the additional GF-WIN.2 cases, the system cursor becomes visible after the main process is terminated during suppression. If both processes stop, relaunching restores the cursor. Target pointer distances match across 100%, 150%, and 200% controller scaling. Record the outcomes of (c) and (d), with local input recovery required.
- GF-WIN.4 and .8 release all session keys and buttons and return the controller to local input under AP within measured time + 200 ms ≤ 2 seconds in every trial. There must be zero stale inputs after lease invalidation. The emergency shortcut and Take back control must work. System hook removal must trigger `ForceLocal` and recover local input. [Measuring release timing (AP)](README.md#measuring-release-timing-ap)
- GF-WIN.5 (X-WIN-DPI) shows no pointer jumps across different DPI scales, position error ≤ 1 px per monitor, no logical overlaps, and zero crashes on scale or monitor changes. In layouts (a)–(d), the pointer crosses along the full shared edges and the editor shows no gaps. Record a missing adjacency only for a documented three-monitor contact cycle. It alone neither fails nor advances the cell.
- GF-WIN.6 (X-WIN-UIPI) reports all 20 dispatch failures for 20 keystrokes sent to an elevated window. Require zero silent losses, stuck keys, or crashes. Afterward, send 50 characters to a non-elevated window and verify zero missing or duplicate keys. This validates handling of the UIPI limitation. Record “Input into elevated windows: unsupported by UIPI” in Evidence for `windows/target/inject/lan` and `X-WIN-UIPI`.
- GF-WIN.7, .9, and .10 (X-WIN-RECEIVER) produce matching hashes, no partial files, no overwrite without consent, and no writes outside the destination. Reject destination reparse points. Files held by another process must stay in staging as `Conflict` and publish on a successful retry after release. The OneDrive Known Folder Move case must succeed. The Windows receive folder lacks a private DACL, documented in `kecocokan-port.md`, and the gate makes no private DACL claim.
- GF-WIN.11 sends 100/100 characters to P and none to C in (a), identical 100/100 to both in (b), and leaves zero stuck keys in (c).
- Cross-compilation, skipped tests, and `cargo test` provide separate evidence from this gate. Record steps that cannot run as `not-implemented` and leave corresponding cells and items pending.

## Matrix cells covered

To advance a cell, all listed GF-WIN steps must pass on LAN and GF-LAN must pass with a Windows PC participating as Device 1 or 2 in GF-LAN.1–.5. GF-LAN.9 participation alone does not qualify. The functional features need no second run in GF-LAN. Record limits without advancing their affected cells. [Capability matrix rule 3](../matriks-kemampuan.md#rules)

| Grid cell | Required steps |
|---|---|
| `windows/controller/capture/lan` | GF-WIN.2, .4 |
| `windows/target/inject/lan` | GF-WIN.3, .4, .6 |
| `windows/both/clipboard_text/lan` | GF-WIN.7 |
| `windows/both/clipboard_files/lan` | GF-WIN.7 |
| `windows/both/file_transfer/lan` | GF-WIN.9, .10 |
| `windows/both/drop_zone/lan` | GF-WIN.10 |
| `windows/controller/broadcast/lan` | GF-WIN.11, requiring a third device |
| `windows/both/drag_native/lan` | GF-DRAG per direction. Initially `not-implemented`. |

Table B items are `X-WIN-DPI` (GF-WIN.5), `X-WIN-UIPI` (GF-WIN.6), `X-WIN-RECEIVER` (GF-WIN.9), and `X-SLEEPLOCK-windows` (GF-WIN.8). GF-TS and GF-BLE repeat a subset of features with a Windows participant for `windows/*/*/tailscale` and `windows/*/*/ble`. GF-BLE also requires the Windows BLE adapter in `platform/ble`.

## If a test fails

Record the step, Windows version, DPI, build hash, app logs without clipboard content, keystrokes, or private file names, screen recording, and whether input was stuck. Mark the item `failed` and retain `pending-validation` for the affected cells. Record “GF failed <date>” and the results sheet in Evidence. Treat leaked or stuck input, file corruption, and data disclosure as highest-priority P1 defects, and rerun the relevant steps after a fix. Record proven OS limits, including UIPI and Modern Standby restrictions, in Evidence and leave their affected cells pending.

## Results sheet

```
GF-WIN results
Date:                    Tester:
Commit (git rev-parse HEAD):
Windows PC W: model / Windows (winver) / WebView2 / monitor (resolution, scale):
Device P: OS/version / build:
Third device C (required for .11): OS / build:
Route: lan   Network:
Step 0:  build without dev-hooks [ ]  dev-hooks-active.json absent [ ]  W capabilities populated [ ]  hook suppresses local input [ ]
Result per step (passed | failed | blocked-on-manual-step (H-n) | not-implemented), W->P / P->W:
 .1  .2  .3  .4(a-f)  .5  .6  .7  .8(a-f)  .9  .10  .11
Modern Standby: powercfg /a output=            input released? (AP ms)
Measurements (see the Measurements to record table):
File receiver test cases (X-WIN-RECEIVER):
Evidence and logs (file paths, recordings):
Table B items: X-WIN-DPI = ___  X-WIN-UIPI = ___  X-WIN-RECEIVER = ___  X-SLEEPLOCK-windows = ___
Grid: each corresponding cell = validation-passed | pending-validation (a pass also requires GF-LAN to pass with W as device 1 or 2 in GF-LAN.1–.5; include any observed limits in Evidence)
Release time by trial (AP; raw / +200 ms):
Notes or limits:
```

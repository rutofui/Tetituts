# GF-MAC2: Mac-to-Mac control, sharing, sleep, lock, and displays

Gate status: Pending. This gate requires physical devices. Local evidence alone cannot advance a matrix cell.

## Objective

Verify on two separate Macs the behavior partially covered by L-04 through L-15 on one Mac. Test control and screen-edge switching, the full pointer path from capture on the controller through the network to injection on the target, clipboard text and files, file transfer and the drop zone, Broadcast, sleep, lock, multiple monitors, and mixed Retina displays. Test A as controller with B as target, then swap roles. Verify input release after the emergency shortcut, watchdog, and disconnection. Use the `lan` route. Criteria come from Sections 4, 5, 6 (input recovery), and 8 of the original building plan.

## Devices and prerequisites

| Item | Requirement |
|---|---|
| Devices | Use two Macs, A and B, on the same LAN segment. X-MAC-MULTIMON requires a second display on one Mac. For mixed Retina, use a Retina and a non-Retina display or different scaling modes in System Settings. GF-MAC2.10 requires a third device C running a known-good build on any OS. Without C, the step is `not-implemented` and `macos/controller/broadcast/lan` stays pending. GF-LAN.9 (`X-MULTI-3`) covers multiple targets and relaying from B to C through the hub. |
| OS | Record each Mac's macOS version. The plan targets macOS 27 on the development Mac. The second Mac can run macOS 11.0 or later (`LSMinimumSystemVersion`). |
| Account | Use an unlocked, logged-in desktop session to test control. |
| Recovery session | Before testing capture, open SSH or a second terminal session to each Mac, with access to `kill` and `kill -CONT` if input gets stuck (R-2). |
| H-1a | Run `sh desktop/packaging/create-dev-identity.sh` on each Mac. The “Tetituts Local Dev” identity is specific to each machine. A signed distribution build from GF-DIST can use its existing identity. |
| H-1b | Install the bundle on each Mac with `install-dev.sh`. Grant Accessibility, Input Monitoring, and Local Network permissions to `local.tetituts.desktop`, grant pasteboard access if macOS prompts for it, and approve the Keychain prompt. If these steps are pending, mark the affected test `blocked-on-manual-step (H-1b)`. |
| Build | Test the regular build on both Macs, without `dev-hooks`. Use a `dev-hooks` build for the Step 0 self-test precheck only. |
| Git | Record the built commit hash (`git rev-parse HEAD`) on the results sheet. |

## Step 0. Build and launch

On both Macs, run these steps from the repository root.

1. Build without `dev-hooks`.

   ```sh
   cargo build --locked --release --manifest-path desktop/Cargo.toml
   ```
2. Bundle, sign, and install with the WS-03 script. When the input is a binary, `install-dev.sh` calls `build-macos-app.sh` with the same `--identity`. When the input is an `.app`, the script ignores `--identity`.

   ```sh
   sh desktop/packaging/install-dev.sh desktop/target/release/tetituts-desktop --identity "Tetituts Local Dev" --replace
   ```
   If you use the WS-77 distribution build produced through `cargo tauri build`, record that choice and verify its signature.
3. Launch through LaunchServices so macOS attributes permissions to the app bundle.

   ```sh
   sh desktop/packaging/run-profile.sh gf 47100
   ```
   Use profile `gf` and any port from 1 to 65535. Record the actual port on each Mac.
4. Verify that the app selected the native adapter.
   - **a.** The `gf` profile directory must have no `dev-hooks-active.json`, and the launch must use no `TETITUTS_*` variables. If the file is present, stop and rebuild without `dev-hooks`.
   - **b.** Install the `dev-hooks` build temporarily for the macOS adapter precheck. Restore the regular build and repeat steps 2 and 3 afterward.

     ```sh
     cargo build --locked --manifest-path platform/macos/Cargo.toml --features dev-hooks --bin tetituts-selftest
     sh desktop/packaging/install-dev.sh platform/macos/target/debug/tetituts-selftest --identity "Tetituts Local Dev" --replace
     sh desktop/packaging/selftest.sh input TETITUTS_REQUIRE_TCC=1
     sh desktop/packaging/selftest.sh capture TETITUTS_REQUIRE_TCC=1 TETITUTS_CAPTURE_MAX_SECS=20
     sh desktop/packaging/selftest.sh clipboard TETITUTS_REQUIRE_TCC=1
     ```
     All three self-tests must exit 0. Exit 4 indicates a skipped action and is inconclusive. Exit 2 or 3 indicates a failed prerequisite or report. Save the `--report` output.
   - **c.** After pairing in GF-MAC2.1, inspect the capabilities reported on both sides from `Hello.caps` in the regular build. Require `CONTROL_SOURCE`, `CONTROL_TARGET`, `POINTER_ABSOLUTE`, `CLIP_TEXT`, `CLIP_FILES`, `FILE_RECEIVE`, `FILE_SEND`, and `BROADCAST_TARGET`. Empty capabilities indicate a null adapter and fail Step 0. The peer capability viewer depends on WS-40 (`runtime.rs` and `EngineConfig.support`) and WS-53 for UI support labels. Use the WS-40 diagnostic report for adapter selection when the viewer is unavailable. The report file path depends on WS-40.
   - **d.** Verify Accessibility and Input Monitoring show `granted` in the WS-50 onboarding permissions on both Macs.

## Test steps

A → B means A controls B. Repeat bidirectional steps as B → A. Record macOS version, display resolution, and scale on each Mac.

- **GF-MAC2.1. Pairing and permissions.** Pair with a six-digit code from the UI on both Macs, checking that the codes match and confirming on each side. Enable control, Broadcast, clipboard, and file permissions by direction. Both Macs should show one another online and list directional permissions. Verify **Controlled by …** during remote control.
- **GF-MAC2.2. Basic control in both directions.** Arrange A on the left and B on the right and apply the layout. Cross the edge. Type 200 random letters, numbers, and symbols into TextEdit on the target. Try single, double, triple, and right clicks, any additional mouse buttons, vertical and horizontal scrolling with correct directions and reasonable increments, and drag selection of text. Each keystroke must arrive once, and no input should reach local apps on the controller during remote control.
- **GF-MAC2.3. Screen edges and layout.** Test partially aligned edges with different display sizes, touching corners, vertical layouts, and different display scales. Crossing should occur only through active segments shown in the editor, with consistent logical entry positions relative to the edge. Reopen the app on both devices and verify that it restores the layout. Verify that Cancel discards unsaved changes.
- **GF-MAC2.4. Full pointer path.** With a physical mouse, cross to the target Mac, move the cursor there, and return to the source Mac. Swap roles and repeat. Check `MoveTo` at four corners and the center of the target display, pointer and drag smoothness, and speed and acceleration scaling (R-10). The source cursor must remain visible and stationary at the crossing point until local input resumes. Move away from the edge while the app is waiting to start remote control. Input must remain local even if the target responds late.
- **GF-MAC2.5. Focus switching with held input.** Hold a letter key or mouse button and attempt to cross the edge. The switch must wait for release. The local app must receive the complete press and release pair, with no stuck keys on either side. Return focus to the controller using **Return control here** and by crossing the screen edge.
- **GF-MAC2.6. Input release in both directions.**
  - **a.** While controlling remotely and holding Ctrl and a mouse button, press the default emergency shortcut Ctrl+Option+Shift+Escape. Control returns to the controller, and the target releases all keys and buttons held by the session. Measure timing.
  - **b.** Choose **Take back control** on the target. The lease ends, the controller stops sending input, and local input resumes.
  - **c.** Terminate the controller with `kill -9` while Ctrl and a mouse button are held. The target must release both and reject stale input. Time from process termination until release is visible. Test the key again in the test app to check that it is no longer stuck.
  - **d.** Disable the controller's Wi-Fi with the app still running. Verify the same release and recovery.
  - **e.** Test the capture watchdog at the product's default duration (D-20). `TETITUTS_CAPTURE_MAX_SECS` applies only to `dev-hooks` builds. If measurement is possible only in that build, record “not measured on the regular build.”
  - **f.** Revoke Accessibility or Input Monitoring during capture. Verify `Stopped(PermissionLost)`, input release, and a reason in the UI.
  - **g.** Activate Secure Input on the controller by focusing a password field, for example in a Keychain prompt. The app should refuse suppression or report `ForceLocal(SecureInput)` without trapping local input. It should recover when Secure Input ends.
- **GF-MAC2.7. Clipboard text in both directions.** Copy Unicode text with Latin accents, CJK, and emoji, including a 1 MiB sample. Copy multiple times in quick succession and while controlling remotely. Text must match exactly and avoid bouncing from A to B to A. Confidential or transient clipboard content from a password manager must stay private, and logs must exclude clipboard content.
- **GF-MAC2.8. Clipboard files in both directions.** Copy a multi-file selection, nested folder, empty file, Unicode name, and conflicting name in Finder on A. The UI should show **Preparing files. You can still use your local clipboard.** followed by **Ready to paste**. Pasting before the second message must return prior clipboard content. After that message, the file URL on B must point to B's cache. Paste into an empty Finder folder and compare source and destination SHA-256 with `shasum -a 256`. Verify that a new copy cancels preparation and that revoking permission cancels and cleans up.
- **GF-MAC2.9. File transfer and drop zone in both directions.** Select a receive folder and drop files into the target panel. Cover a multi-file selection, nested folders, empty files, Unicode names, rename and skip conflict handling, cancellation, a nearly full disk if you can simulate it with a small volume, and a source that changes during transfer. Send a 1 GiB file over IP, verify its hash, and record time and throughput. The files must appear only in the chosen folder, and the source must stay intact.
- **GF-MAC2.10. Broadcast to subsets in both directions (requires C).** Open editors on the two targets, the other Mac and device C. (a) Broadcast to the other Mac only while typing 100 random characters. The Mac must receive them exactly once each, and C must receive none. (b) Broadcast to both targets and verify that both receive the same 100 characters. (c) Stop Broadcast and verify normal focus behavior and zero stuck keys using a raw input viewer on each target. Without C, mark the step `not-implemented`.
- **GF-MAC2.11. Sleep.** (a) Put target B to sleep while the lease is active and Ctrl is held. Wake it and verify input release, return to local control on A, no stale input, and preserved permissions. Record whether the session reconnects or requires you to select the target again. (b) Sleep and wake controller A during remote control. A must return to local control and leave no keys held on B. (c) Sleep a device during file transfer. The transfer must fail cleanly or resume according to design, without publishing a partial file.
- **GF-MAC2.12. Screen lock.** (a) Lock B with Ctrl+Cmd+Q during remote control. Verify input release and suppression of remote input on the lock screen, and record `Locked` then `Unlocked`. Verify recovery according to design. (b) Lock A during remote control and verify that it returns to local control. GF-LAN.9 (`X-MULTI-3`) covers relaying from B to C through the hub and multiple targets. GF-MAC2.10 covers Broadcast to subsets.
- **GF-MAC2.13. Multiple monitors (X-MAC-MULTIMON).** Use a Mac with two displays first as target, then as controller. Verify that monitor identification highlights the correct screens and their order matches System Settings. Move displays in the editor. Confirm that crossing occurs only at active segments. Disconnect and reconnect the second display. The layout must retain its saved position, enable routes only when available, and avoid crashes. Treat mirrored screens as one display.
- **GF-MAC2.14. Mixed Retina (X-MAC-MULTIMON).** Use a Retina and non-Retina display or different scales, such as **More Space**. The logical pointer trajectory should remain straight across displays. `MoveTo` should reach the corners accurately on both scales. Verify that layout in logical points matches System Settings. Change display scale while connected and verify that the layout refreshes and the cursor does not get trapped.
- **GF-MAC2.15. Finder and permission recovery.** Paste and drop in Finder per the original plan's Section 4 Finder test. Deny the relevant permission and grant it again. The app must resume without restart or tell the user that a restart is required.

## Measurements to record

| Measurement | Units or format | Step |
|---|---|---|
| Build commit hash and `selftest.sh` result in all three modes | Text and exit code | 0 |
| macOS version, hardware model, resolution, and display scale on each Mac | Text | All |
| Missing or duplicated keystrokes out of 200 characters | Count | 2 |
| Absolute pointer position error at four corners and center | Pixels | 4 |
| Release and return to local control under the emergency shortcut, Take back control, `kill -9`, Wi-Fi loss, permission revocation, sleep, and lock. Record raw times and +200 ms using AP video with visible clock and raw input viewer on the target. | ms | 6, 11, 12 |
| Characters received at each Broadcast target in (a) and (b) | Count | 10 |
| Stale inputs applied after lease expiry | Count, target 0 | 6, 11, 12 |
| Source and destination SHA-256, file size, duration, and throughput for 1 GiB | Hex and MiB/s | 8, 9 |
| Clipboard state before and after Ready to paste and pasteboard URL | Text | 8 |
| Peer capabilities in `Hello.caps` | List | 0 |
| Multi-monitor and mixed-Retina behavior, including order, active segments, and scale | Text and screenshots | 13, 14 |
| Observed pointer responsiveness and speed. Use GF-PERF for measured p95. | Text | 4 |

## Pass criteria

- Step 0 uses a build without test hooks, verifies the native adapter, and records self-test exit 0 or `blocked-on-manual-step (H-1b)` with the cause.
- GF-MAC2.1 pairs with matching codes and confirmation on both screens. Directional permissions are visible and enforced. Disable each permission once and verify denial. The **Controlled by …** indicator appears during control and disappears within 2 seconds of its end.
- GF-MAC2.2 has zero missing or duplicate keystrokes and zero input leakage to the controller's local apps.
- GF-MAC2.3 runs 10 traversals per arrangement (partial edges, corners, vertical, and different scales). Require zero crossings beyond an active segment and relative entry positions within ±1% of the edge length. Verify identical layouts after reopening both apps and no residual changes after canceling.
- GF-MAC2.4 has an absolute position error ≤ 1 px at all four corners and the center (L-04 criteria applied to the full path). The cursor must not jump.
- GF-MAC2.5 preserves complete press and release pairs and leaves zero keys stuck.
- GF-MAC2.6, .11, and .12 meet measured time + 200 ms ≤ 2 seconds in every trial for target release of all session keys and buttons and return to local control. Use the trigger as the AP reference. Require zero stale inputs after the lease ID is invalidated. The emergency shortcut and Take back control must work. In .6f and .6g, input stays available locally and the UI reports the reason. [Measuring release timing (AP)](README.md#measuring-release-timing-ap)
- GF-MAC2.7–.9 have matching source and destination hashes, no clipboard feedback, no misplaced files, intact sources, and no private file names or content in logs.
- GF-MAC2.10 delivers 100/100 characters to the Mac and none to C in (a), 100/100 identical characters to each target in (b), and zero stuck keys in (c). Test both Macs as controller.
- GF-MAC2.13–.14 identify the correct display every time and match System Settings ordering. Require `MoveTo` corner error ≤ 1 px on all displays, zero crossings outside active segments, zero crashes or trapped cursors during reconnect or scale changes, and restored display positions after reconnect.
- GF-MAC2.15 pastes and drops matching files into Finder. After denying and granting permission, the feature must recover without restart or the UI must explain that a restart is required and the feature must work after restarting. Silent failures fail the step.
- The gate requires evidence from two physical Macs. A skipped test or a single-device test such as `cargo test` or a self-test cannot pass. Record steps requiring unavailable equipment such as a third device or second display as `not-implemented` and leave the related cell or item pending.

## Matrix cells covered

A cell passes only when all listed GF-MAC2 steps pass over LAN and GF-LAN passes with at least one Mac as Device 1 or 2 in GF-LAN.1–.5. GF-LAN.9 alone does not qualify. GF-LAN does not repeat feature tests. Recording a limitation leaves the relevant cell pending. [Capability matrix rule 3](../matriks-kemampuan.md#rules)

| Grid cell | Required steps |
|---|---|
| `macos/controller/capture/lan` | GF-MAC2.1, .2, .3, .4, .5, .6 |
| `macos/target/inject/lan` | GF-MAC2.1, .2, .3, .4, .6 |
| `macos/both/clipboard_text/lan` | GF-MAC2.7 |
| `macos/both/clipboard_files/lan` | GF-MAC2.8, .15 |
| `macos/both/file_transfer/lan` | GF-MAC2.9, .15 |
| `macos/both/drop_zone/lan` | GF-MAC2.9 |
| `macos/controller/broadcast/lan` | GF-MAC2.10, requiring a third device |
| `macos/both/drag_native/lan` | GF-DRAG for each direction |

Table B items are `X-MAC-MULTIMON` (GF-MAC2.13, .14), and `X-SLEEPLOCK-macos` (GF-MAC2.11, .12). GF-TS and GF-BLE cover `macos/*/*/tailscale` and `macos/*/*/ble` by repeating a subset of feature tests with a Mac participating.

## If a test fails

Record the step, both OS versions, build hash, app logs without clipboard content, keystrokes, or private file names, video, and whether input was stuck. Mark the gate item `failed` and the relevant matrix cell `pending-validation`. In Evidence, record “GF failed <date>” and the results sheet. File P1 incidents for leaked or stuck input, data disclosure, file corruption, or pairing without consent. Assign the highest-priority ticket to the affected file's owner. After fixing it, repeat the relevant steps. Repeat the full gate for input-path changes.

## Results sheet

```
GF-MAC2 results
Date:                    Tester:
Commit (git rev-parse HEAD):
Mac A: model / macOS / displays (resolution, scale):
Mac B: model / macOS / displays (resolution, scale):
Third device C (required for .10): OS / build:
Route: lan   Network (Wi-Fi/wired):
Step 0:  build without dev-hooks [ ]  dev-hooks-active.json absent [ ]  input/capture/clipboard self-tests exited 0 [ ] (report: )  peer capabilities populated [ ]
Result per step (passed | failed | blocked-on-manual-step (H-n) | not-implemented), A->B / B->A:
 .1  .2  .3  .4  .5  .6(a-g)  .7  .8  .9  .10  .11  .12  .13  .14  .15
Measurements (see the Measurements to record table):
Evidence and logs (file paths, recordings):
Table B items: X-MAC-MULTIMON = ___   X-SLEEPLOCK-macos = ___
Grid: each corresponding cell = validation-passed | pending-validation (a pass also requires GF-LAN to pass with a Mac as device 1 or 2 in GF-LAN.1–.5; include any observed limits in Evidence)
Release time by trial (AP; raw / +200 ms):
Notes or limits:
```

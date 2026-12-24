# GF-DRAG: Native cross-screen drag and drop by direction

Gate status: Pending. This gate requires physical devices. Local evidence alone cannot advance a matrix cell.

## Two-step copy

The desktop app supports two local gestures on Windows, macOS, X11 and Wayland. This works over the existing file transfer route and needs no remote control of the receiving computer. It is available independently of the single continuous gesture defined by GF-DRAG below.

1. Pair the computers. In **Workspace → Devices**, allow sending on the source and receiving on the destination. Enable **Settings → General → Device integrations → Drag files between devices** and save on both computers. The setting takes effect immediately. Each computer can also use its half of the workflow independently.
2. Drag a file and a folder from the file manager onto the intended computer in **Workspace** or **Sharing**. Repeat at 80%, 100% and 120% zoom and on displays with different scale factors. Verify that the correct device is highlighted. Move off it and check that the highlight disappears. Release over the device and check the recipient, route and filenames in **Sharing**. Check **Cancel sending** first. There should be no offer on the other computer.
3. Repeat and choose **Send files**. Review the offer on the destination. Test rejection, acceptance and naming conflicts with a renamed item and a skipped item. Check the agreed receive directory, file hashes, Unicode names, nested folders and an empty file. Keep the original source intact.
4. Once a file or folder has been saved, drag its handle in the receiving computer’s **Sharing** panel into another folder in the file manager. Only successfully saved items have handles. The published name, including a rename, must match the item copied. Try cancelling over a non-droppable area, then test Escape. Record whether the desktop forwards Escape during a drag. On Sway 1.9 the reliable cancellation is releasing over a non-droppable area. Start another copy immediately after a cancellation and after a successful copy. Release over the source window with a different outgoing draft and verify that the draft survives. Search results by the renamed item and use **Show in folder** to select that exact item. The existing saved copy must survive each action. If the desktop rejects the gesture, open the receive folder and copy the item there.
5. Repeat with a disconnected device, a revoked file permission and a direct route that changes to a relay during review. An invalid target must never send, and a route change for a targeted drop must require another choice. Cancel in progress and confirm there is no handle for an incomplete transfer. Remove a saved item or replace it with a symbolic link and verify that a drag is refused.
6. Turn off the setting on each side. Check ordinary **Choose files…**, drop-to-review, acceptance and opening the receive folder. Record these results with the OS drop-zone checks. The two-step workflow does not advertise `DRAG_SOURCE` or `DRAG_TARGET` or start a local drag on request from a peer.

## Objective

Verify native drag and drop in each direction. Hold the physical mouse button while dragging files out of the source file manager, cross the edge to the target display, and drop the files into a chosen subfolder in the target file manager. As specified in Section 5 of the original building plan, verify two behaviors separately. Tetituts must receive the drag payload from the source file manager at the edge, then start a native drag on the target while the same physical button is still held. The transfer must stay bound to one target, one gesture, and valid consent. The Tetituts drop zone is covered by each OS's `drop_zone` tests as a temporary workflow.

Under the user's Q-10 answer (b), at least one direction between different operating systems must pass GF-DRAG before release to other users. Mac-to-Mac results alone leave the cross-screen file drag request incomplete.

## Devices and prerequisites

| Item | Requirement |
|---|---|
| Devices | Use two physical devices for each OS pair and a physical mouse on the controller. Use two Macs for Mac-to-Mac. For cross-platform testing, use a Mac and a Windows PC or a Mac and a Linux PC in an X11 session, or test both pairs. Wayland has no native direction in this plan. |
| OS gates | Run the relevant GF-MAC2, GF-WIN, and GF-X11 steps for controller and target on the same build. Verify basic control, pairing, file sharing permissions, and the receive folder. |
| Implementation | Check **Settings → General → Device integrations → Drag files between devices** on both computers. This setting also enables two-step copies. The single-gesture test requires the separate `DRAG_SOURCE` and `DRAG_TARGET` capabilities. If either is missing, keep that direction at `not-implemented`. See the direction table for the original WS-75, WS-76 and WS-79 dependencies. |
| Drag port | The continuous gesture requires a separate source and target contract after WS-75. The current desktop command copies a saved local item and cannot assert either continuous gesture capability. |
| File managers | Use Finder on macOS, Explorer on Windows, and the designated X11 file manager, such as Nautilus, Dolphin, or Thunar. Record the choices for both sides. Prepare test subfolders, for example `uji/a` and `uji/b`. |
| Second session | Keep SSH or another terminal session open to each device so you can `kill` a process if the button or drag gets stuck. |
| Git | Record the build's commit hash. |

## Step 0. Build and launch

On each device, follow Step 0 of GF-MAC2, GF-WIN, or GF-X11. Build the desktop app without `dev-hooks` as for release, launch using the OS-specific method, and verify that the native adapter reports `CONTROL_SOURCE` and `CONTROL_TARGET`. Check that the adapter is active and that `dev-hooks-active.json` is absent.

1. Enable **Settings → General → Device integrations → Drag files between devices** on both devices.
2. Verify `DRAG_SOURCE` on the source and `DRAG_TARGET` on the target using `Hello.caps` and the UI support labels. WS-40/WS-53 cover the viewer. If these capabilities are absent, mark the direction `not-implemented` and stop testing it.
3. Record the OS version and file manager on each device.

## Test steps

Run the complete block for each direction. Repeat each step 10 times and record the outcome of each trial.

- **GF-DRAG.1. Receive the drag payload (step 1).** In the source file manager, select one or more files, a nested folder, and an item with a Unicode name across the trials. Hold the physical left mouse button and drag to the layout edge toward the target. Tetituts must read the source file list while the source drag continues. The recognized file drag should allow the focus switch with the button held. Text and links must not start a file transfer.
- **GF-DRAG.2. Start native drag on the target (step 2).** Keep holding the same physical button. Verify that the target cursor displays the OS file drag icon or image as it moves. On the target, the drag begins with a synthetic event and continues as one gesture until drop. WS-75 Step 3 probed this behavior on one Mac. This run verifies it across devices.
- **GF-DRAG.3. Drop into the chosen subfolder.** Release over `uji/a` in the target file manager and then repeat for `uji/b`. Confirm that files appear in the chosen subfolder. Verify matching source and destination SHA-256, file names, and directory structure. The source must remain in place and intact. Record how the target file manager handles naming conflicts.
- **GF-DRAG.4. Escape.** Press Escape during a drag, both before and after crossing the edge. The drag must cancel cleanly, with no destination files, file promises, or temporary files left behind. The source remains intact, mouse buttons and drag state clear on both sides, and normal control returns.
- **GF-DRAG.5. Release before reaching a drop target.** Release the mouse button at the boundary, on the source display, or over a non-drop area. The drag must cancel cleanly without delivering the transfer to an unintended location.
- **GF-DRAG.6. Disconnect before dropping.** Disable Wi-Fi, disconnect Ethernet, or terminate a process during the drag. Test the controller and the target separately. The drag must cancel without partial files, stuck drags, or stuck buttons. Control must recover and buttons must release within measured time + 200 ms ≤ 2 seconds under AP. Use the instant of disconnection or process termination as the reference. [Measuring release timing (AP)](README.md#measuring-release-timing-ap)
- **GF-DRAG.7. Consent and binding.** (a) Revoke file sharing permission during a drag and confirm clean cancellation. (b) Change the target during a drag or begin a second gesture while the first drag transfer is still running. The original transfer must remain bound to one target and one gesture, and the additional gesture must not duplicate the transfer. (c) Repeat with an untrusted or revoked peer and confirm that no drag starts. (d) For a large file such as 1 GiB, the drop must complete the verified transfer before fulfilling the file promise or file, and input must remain responsive.
- **GF-DRAG.8. Input recovery.** After each cancellation or failure, check for zero stuck keys and buttons. Release must meet measured time + 200 ms ≤ 2 seconds under AP. Turn off **Settings → General → Device integrations → Drag files between devices** and save. Without restarting, confirm that crossing the edge while holding a button waits for release.

## Directions

Each Table B ID follows `X-DRAG-<source>-<target>`, with source and target taken from `macos`, `windows`, and `linux`. The source OS acts as the controller. Each direction starts with Code status `not-implemented` and Gate status `pending-validation` for continuous handoff. [Status column formats](../matriks-kemampuan.md#status-column-formats)

| Direction (ID) | File managers (source → target) | Dependency | Initial code status |
|---|---|---|---|
| `X-DRAG-macos-macos` | Finder → Finder | WS-75 decision to proceed, then WS-76 | `not-implemented` |
| `X-DRAG-macos-windows` | Finder → Explorer | WS-79 and Q-9(a), after WS-75 proceeds | `not-implemented` |
| `X-DRAG-windows-macos` | Explorer → Finder | WS-79 and Q-9(a), after WS-75 proceeds | `not-implemented` |
| `X-DRAG-macos-linux` | Finder → X11 file manager | WS-79 and Q-9(a), after WS-75 proceeds | `not-implemented` |
| `X-DRAG-linux-macos` | X11 file manager → Finder | WS-79 and Q-9(a), after WS-75 proceeds | `not-implemented` |
| `X-DRAG-windows-linux` | Explorer → X11 file manager | WS-79 and Q-9(a) | `not-implemented` |
| `X-DRAG-linux-windows` | X11 file manager → Explorer | WS-79 and Q-9(a) | `not-implemented` |
| `X-DRAG-windows-windows` | Explorer → Explorer | Unscheduled in the building plan | `not-implemented` |
| `X-DRAG-linux-linux` | X11 → X11 | Unscheduled in the building plan | `not-implemented` |

Item 8 of the plan excludes Wayland (GNOME and KDE) as either source or target because it has no supported third-party app path. There is no Wayland direction ID. Verify its drop zone through GF-WL and `linux_wayland/both/drop_zone/lan`. Run unscheduled same-OS directions when an implementation and devices are available. They do not satisfy the cross-OS requirement in Q-10, but each still counts toward that OS's `drag_native` grid cell and the cell stays pending until it passes.

The proposed order is `X-DRAG-macos-macos` first, then at least one cross-OS direction for Q-10(b). If WS-75 stops and Q-9(b) applies, report Q-10(b) as pending until WS-79 implements at least one cross-OS direction. A direction that cannot run receives no gate result.

## Measurements to record

| Measurement | Units or format | Step |
|---|---|---|
| Commit hash, OS and version, source and target file managers, and direction ID | Text | 0 |
| Reported `DRAG_SOURCE` and `DRAG_TARGET` capabilities | List | 0 |
| Successful payload reads out of 10 | Count/10 | 1 |
| Successful native drag starts and drops into the correct subfolder out of 10 | Count/10 | 2, 3 |
| Misplaced files, changed or deleted sources, and partial files | Count, target 0 | 3, 4, 5, 6 |
| Files left behind and stuck drags after Escape | Count, target 0 | 4 |
| Leftover files, stuck buttons, and recovery time after disconnection | Count and seconds | 6 |
| Source and destination SHA-256 | Hex | 3, 7 |
| Naming conflict behavior in the target file manager | Text | 3 |
| Observed OS and file manager limits | Text | All |

## Pass criteria

- Step 0 passes with a build without test hooks, a verified native adapter, and reported `DRAG_SOURCE` and `DRAG_TARGET`.
- GF-DRAG.1 reads the payload in at least 9 of 10 trials. This threshold matches WS-75. Section 8 of the original plan specifies no additional numeric target.
- GF-DRAG.2–.3 starts native drag and drops into the selected subfolder with a matching hash in at least 9 of 10 trials. The source stays intact in all 10.
- GF-DRAG.3–.8 leave zero misplaced or partial files, stuck drags, and stuck buttons. Escape cancels cleanly in all 10 trials. Disconnection cancels cleanly and release meets measured time + 200 ms ≤ 2 seconds under AP.
- GF-DRAG.7 binds the transfer to one target, one gesture, and currently valid consent.
- Mark a direction without code or equipment `not-implemented`. Mark a proven OS limitation `failed` with an “OS limit:” note and supporting evidence. Both conditions leave the grid cell `pending-validation` and require evidence. Skipped tests and the single-Mac WS-75/L-18 probe cannot pass this gate.
- Q-10(b) requires at least one passing direction between different operating systems. Record its direction, route and physical results sheet in the [production QA receipt](../../desktop/packaging/README.md#qualify-and-promote-the-same-bytes). A two-step copy or a probe result cannot satisfy this requirement.

## Matrix cells covered

Under capability matrix rule 3e, each OS requires a pass in every direction that lists it as source or target, including unimplemented and unscheduled directions (five directions each for macOS, Windows, and Linux). Advance `<os>/both/drag_native/lan` only when the GF-DRAG results for all five directions are marked `passed` with `Route: lan` and GF-LAN passes with that OS participating. Record any result other than `passed`, including unimplemented directions and OS limitations, in Evidence and leave the cell pending. Tailscale and BLE require separate GF-DRAG results sheets with the same pass criteria applied on each route. The plan excludes Wayland under item 8. [Capability matrix rules](../matriks-kemampuan.md#rules)

| Grid cell | Required passing directions |
|---|---|
| `macos/both/drag_native/lan` | `X-DRAG-macos-macos`, `X-DRAG-macos-windows`, `X-DRAG-windows-macos`, `X-DRAG-macos-linux`, `X-DRAG-linux-macos` |
| `windows/both/drag_native/lan` | `X-DRAG-windows-windows`, `X-DRAG-windows-macos`, `X-DRAG-macos-windows`, `X-DRAG-windows-linux`, `X-DRAG-linux-windows` |
| `linux/both/drag_native/lan` | `X-DRAG-linux-linux`, `X-DRAG-linux-macos`, `X-DRAG-macos-linux`, `X-DRAG-linux-windows`, `X-DRAG-windows-linux` |
| `linux_wayland/both/drag_native/*` | Outside the scope of item 8 of the plan |

Table B has one `X-DRAG-<source>-<target>` item for each listed direction. Use LAN results for Table B. Tailscale and BLE sheets apply only to cells on their respective routes.

## If a test fails

Record the direction ID, step and trial, build hash, both OS versions and file managers, application logs without private file names, video, and the final state. Include file locations, source integrity, and any stuck buttons. Mark the direction `failed` and leave the affected matrix cell and row `pending-validation`. In Evidence, add “GF failed <date>” and the results sheet. File a P1 for deleted or damaged sources or keys or buttons left stuck. Document any confirmed OS limitation, such as an unavailable official API, with an “OS limit:” note and supporting evidence. The drop zone remains available for that direction. Report the effect on Q-10 to the user. When all cross-OS directions are pending or failed, the requirement for cross-screen file drag remains open.

## Results sheet

```
GF-DRAG results (one block per direction)
Date:                    Tester:
Commit (git rev-parse HEAD):
Direction (ID): X-DRAG-<source>-<target>
Source device: OS/version / file manager / build:
Target device: OS/version / file manager / build:
Route: lan | tailscale | ble (one sheet per route; use only the LAN sheet for X-DRAG-*)   Network:
Step 0:  no dev-hooks [ ]  Drag files between devices enabled on both devices [ ]  DRAG_SOURCE/DRAG_TARGET reported [ ]
Result per step (passed | failed | blocked-on-manual-step (H-n) | not-implemented):
 .1 (__/10)  .2+.3 (__/10)  .4 (__/10)  .5  .6 (source/target)  .7(a-d)  .8
Misplaced files / partial files left behind / source changed / stuck input:
SHA-256 of source and received files:
Evidence and logs (file paths, recordings):
Table B item: X-DRAG-<source>-<target> = ___
Q-10(b): Cross-OS directions that passed = ___ (yes/no)
Related grid cells: validation-passed | pending-validation (requires a pass in every direction for this OS set on this route, plus a pass for the route gate)
Release time for .6/.8 by trial (AP; raw / +200 ms):
Notes or limits:
```

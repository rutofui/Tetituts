# Platform uncertainties that require hardware verification (WS-04 subtask 5)

Each entry states the question, lists every expected outcome, and identifies the capability flags, errors, or states that let K-3 (`src/ports.rs` after S-C2) accommodate it without an interface change. The closing workstream is listed for each entry. Outcomes requiring an interface change are proposals `U-n` in section 4 of [Port compatibility](kecocokan-port.md), which also defines the accepted limitations `T-n`.

This analysis draws on documentation. One Mac was available and hardware verification was still pending when the analysis was written. The evidence references identify where to obtain the result. Verify the full macOS chain with two Macs in GF-MAC2.

| ID | Topic | Covered by the interface? | Closing workstream |
|---|---|---|---|
| KT-1 | Dissociating the cursor from the mouse on macOS | Yes, all outcomes | WS-20 |
| KT-2 | Absolute pointer motion on Wayland (libei) | Yes, all outcomes | WS-72 |
| KT-3 | Wayland clipboard access without focus | Partly. Runtime behavior is covered. Static capability reporting in `Hello` needs **U-1**. | WS-72 (+ WS-01/14 if U-1 is adopted) |
| KT-4 | macOS scroll units and direction | Yes | WS-20 |
| KT-5 | macOS 27 pasteboard privacy | Yes | WS-21 |
| KT-6 | Silent removal of Windows hooks | Yes | WS-70 |
| KT-7 | Key repeat for injected input | Yes, within the adapter | WS-20/70/71/72 |
| KT-8 | InputCapture availability and behavior | Yes (comment U-3(o)) | WS-72 |
| KT-9 | libei relative motion scaling and acceleration | Yes | WS-72 |
| KT-10 | macOS 27 Local Network permission | Yes | WS-03, WS-60 |
| KT-11 | Conditional clipboard writes with X11 timestamps | Yes | WS-71 |
| KT-12 | BLE peripheral role by OS | Yes | WS-74 |

## KT-1. Dissociating the cursor from the mouse on macOS

When `Suppress` is active, the local cursor must stay still while raw deltas continue reaching the router. The planned implementation drops events in the active tap, dissociates the cursor with `CGAssociateMouseAndMouseCursorPosition(false)`, moves it with `CGWarpMouseCursorPosition`, and reads `kCGMouseEventDeltaX/Y`. The open questions are whether dissociation (a) freezes the cursor, (b) allows the tap to see useful deltas, (c) allows mouse events posted by the sink to move the cursor, and (d) allows warping. A fifth question is whether (e) a background process can hide the cursor (R-8). The development plan's technical uncertainty 1 assigns a self-test bundle to WS-20 (requires H-1b). K-3 must cover every outcome.

| ID | Outcome | macOS adapter behavior | K-3 mapping | Other effects |
|---|---|---|---|---|
| H1 | (a) Yes, (b) yes | Drop the event at the tap, dissociate, and read deltas from the tap fields | `set_mode(Suppress)` returns `Ok`, then sends `Captured::Input{Motion}`. `release` or `set_mode(Observe)` restores the association. | None |
| H2 | (a) Yes, (b) deltas are zero or missing | Use raw mouse motion from `IOHIDManager` with the same Input Monitoring permission, or keep the association and warp to the anchor on each event to compute the difference | `Captured::Input{Motion}` | Possibly different acceleration (cosmetic, R-10) |
| H3 | (a) No, dropping events still lets the cursor move | Warp to the anchor on every event (`CGSetLocalEventsSuppressionInterval(0)`) and hide the cursor | Same mapping. Warping remains internal and `SourceCaps.pointer_observe=true`. | Cursor flicker is a cosmetic defect (R-8) and does not block the L criteria. |
| H4 | (e) A background process cannot hide the cursor | Leave the visible cursor parked at the exit edge | Same mapping | Cosmetic (R-8), GF-MAC2 |
| H5 | (c) Posted events affect the cursor while it is dissociated | This matters only if the same host is suppressing local input and acting as a target in loopback. The product has no such path, and the `capture` self-test uses a synthetic input source. | `InputSink` stays as designed. The sink uses warping and an event with a delta while the cursor is associated. | If needed, reject a target lease for a host already in `Suppress` in the engine (WS-13/30). |
| H6 | (d) Warps are ignored while dissociated | In `release(None, at)`, restore the association before `warp(at)` | `warp` returns `Ok` or `Err(Other)`. `release` still returns `Ok`. | WS-13 must keep warp failure nonfatal. The cursor can land at the exit edge. |
| H7 | The OS disables the tap or Secure Input becomes active | Return to `Observe` | `Captured::ForceLocal(TapTimeout)` or `ForceLocal(SecureInput)`. `set_mode(Suppress)` returns `Err(WouldBlock)`. | D-20, R-9 |
| H8 | Accessibility or Input Monitoring permission is revoked | Stop the tap | `Captured::Stopped(PermissionLost)`. `OsPermissions::status()` reports `PermState::Denied` for `accessibility` or `listen_events`. | R-1 |

Existing `set_mode`, `warp`, `release`, `Captured::Input`, `ForceLocal`, and `Stopped` cover the outcomes. H6 adds an engine behavior requirement. U-3(e, f) clarifies the contract comments.

WS-20 subtask 1 runs the bundled probe for posting while dissociated, reading deltas, warping, and hiding the cursor. Record outcomes H1–H6 on the local Mac and mark the test as awaiting manual action (H-1b) if permission is missing. GF-MAC2 verifies the full pointer chain.

## KT-2. Absolute and relative pointer motion on Wayland

For `InputSink.caps().pointer_absolute`, can RemoteDesktop and libei expose an absolute pointer with regions covering all monitors without a ScreenCast stream? The plan assigns this question to WS-72 for each compositor. On the controller, InputCapture provides relative motion and the starting `cursor_position`, represented by `SourceCaps.barriers`.

| ID | Outcome | Wayland adapter behavior | K-3 mapping | Existing engine behavior (D-09) |
|---|---|---|---|---|
| A1 | EIS exposes absolute regions covering all `MonitorInfo` entries | `MoveTo` uses region coordinates from `denormalize` | `SinkCaps{pointer_absolute:true,..}`, and `POINTER_ABSOLUTE` in `Hello.caps` | Send `MoveTo`. |
| A2 | D-Bus `NotifyPointerMotionAbsolute` requires a ScreenCast session and `stream` | Skip ScreenCast in v1 to avoid the additional dialog and screen sharing indicator | `pointer_absolute:false` | Send `Motion`. |
| A3 | Only relative motion is available | Use `Motion` through `ei_device_pointer_motion` | `pointer_absolute:false` | Send `Motion`. |
| A4 | Absolute regions cover only some monitors | Treat coverage as all-or-nothing | `pointer_absolute:false` if any monitor is uncovered | Send `Motion`. |
| A5 | The compositor pauses or removes the absolute device during use | `dispatch` returns `Err(Other)` | Dispatch error ends the lease (F-5) | End the lease and return focus. |
| A6 | A capability is discovered after the session is established | Initialize sessions when incoming connections are enabled (T-1) | Read `caps()` at each `Hello` and reconnect after a change | No `CapsChanged` message |
| A7 | A relative target cannot move the cursor to the entry edge | Start from the last cursor position | `Motion` only | Accepted under **T-4**. |
| A8 | The compositor has no RemoteDesktop or EIS support | `adapters()` returns a sink with all capability flags false | All `SinkCaps` false means no target (U-3(o)) and no `CONTROL_TARGET` | Show that state in the UI. |

`SinkCaps.pointer_absolute`, `Caps::POINTER_ABSOLUTE`, and dispatch errors cover all outcomes. U-3(o) clarifies the contract comment only. WS-72 subtask 2 tests GNOME and KDE through GF-WL and records A1–A4 per compositor. Before that evidence, use `adapter-compiled` and default to `pointer_absolute:false`.

## KT-3. Wayland clipboard access without focus

The core `wl_data_device` protocol gives clipboard selection to keyboard-focused clients and requires the latest input serial for `set_selection`. A background tray app therefore needs another mechanism to observe or write the clipboard. Candidates are `ext_data_control_v1` or `zwlr_data_control_v1`, whose availability depends on the compositor, and the `Clipboard` portal within a RemoteDesktop session. D-12's `peek` and token polling at 250 ms assumes background access.

| ID | Outcome | Wayland adapter behavior | K-3 mapping | Status |
|---|---|---|---|---|
| C1 | `ext/wlr data-control` is available | Use one Wayland event thread. Increment the token on each `selection` event. Peek at MIME types without `receive`, and write with `set_selection`. | `change_token`, `peek`, `read`, `write_*` with a check-then-write race window (T-12). Set `ClipMeta.sensitive/ours` from `x-kde-passwordManagerHint` or `application/x-tetituts-origin`. | Full support, `ClipCaps{text,files}` true |
| C2 | Only the Clipboard portal is available, within RemoteDesktop | Increment the token on `SelectionOwnerChanged`. Read with `SelectionRead`, and write with `SetSelection` and `SelectionWrite(serial)`. | Same operations. `PermKind::Pasteboard` represents portal approval. | Depends on portal version and clipboard availability in InputCapture-only sessions. A controller without RemoteDesktop has no clipboard in that case. |
| C3 | Only `wl_data_device` is available | No background access. The app does not create a window to acquire focus. | `change_token()` always returns 0. `peek/read/write_*/clear_if_token` return `Err(Unsupported)` or `ClipWriteError::Io(Unsupported)`. | Unavailable. The UI shows the compositor-specific state (R-11, WS-72 item 4). |
| C4 | The compositor prompts in each session | `status().pasteboard` moves from `NotDetermined` to `Granted` or `Denied` | `OsPermissions::status` and `request(Pasteboard)` | Advertise clipboard support only when `Granted` (T-1). |
| C5 | Text works, but `text/uri-list` is unavailable | Advertise supported operations only | `ClipCaps{text:true,files:false}` | Partial support |
| C6 | Read and write support are asymmetric | Report the capability conservatively as false | `ClipCaps` | Each content type has a single flag, so asymmetric support is reported as unavailable. |
| C7 | The selection contains an image or another unsupported type | There is no text or file representation | `ClipMeta.kind: None` | Skip announcement. The changed token cancels an apply in progress (D-12). |
| C8 | App exit clears the clipboard selection it wrote | The selection owner must remain alive | — | **T-13** |

The interface covers `Unsupported`, the constant token, `PermState`, and `ClipMeta.kind: None`. Outcomes C3, C5, and C6 also need static `CLIP_TEXT` and `CLIP_FILES` reporting in `Hello.caps`, which K-3 does not provide. U-1 proposes `ClipboardBackend::caps() -> ClipCaps`. The existing `peek()` probe can return `Unsupported` but cannot report static text versus file support.

WS-72 subtask 4 detects C1–C6 on both compositors and records the GF-WL results. The plan assigns the U-1 decision to Opus before WS-01 writes the adapter skeleton.

## KT-4. macOS scroll units and direction

Find a usable conversion from 1/120 of a detent to Quartz pixels. Determine whether natural scrolling already changes the sign of captured events, whether `CGEventPost` causes a second reversal, and how momentum affects the result.

| ID | Outcome | Behavior | K-3 mapping |
|---|---|---|---|
| S1 | Capture reflects natural scrolling and posting does not reverse it again | Forward the captured sign | The normalized `Captured::Input{Scroll}` has a positive value for up (K-1). |
| S2 | The OS reverses posted scroll input again | Negate the sign in the sink | `dispatch(Scroll)` stays as designed. |
| S3 | The trackpad emits smooth deltas and momentum | Accumulate deltas in the adapter. Forward momentum as ordinary deltas. | `Scroll{dx,dy}` uses 1/120-detent units. Clear remainders in `finish_cleanup`. |
| S4 | Pixels per detent vary by application | Use a measured conversion factor (WS-20) | No interface change |

K-1 and D-10 already define the sign and units. WS-20 subtask 3 measures the conversion and checks the direction in the `input` self-test.

## KT-5. macOS 27 pasteboard privacy

Determine whether reading general pasteboard data, types, or `changeCount` without interaction prompts for permission and which APIs are safe to call. This matches the plan's macOS 27 pasteboard uncertainty.

| ID | Outcome | Behavior | K-3 mapping |
|---|---|---|---|
| P1 | `changeCount` and type queries are silent, while reading contents prompts | Use `peek` without reading contents. Read only on `ClipFetch` (D-12). | `pasteboard` is `PermState::NotDetermined` before the first read, then `Granted` or `Denied`. |
| P2 | Even type queries prompt | Check permission before `peek`, while `change_token` continues working | `peek` returns `Err(PermissionDenied)` when denied. The engine does not announce the clipboard. |
| P3 | No prompt | — | `PermState::NotApplicable` or `Granted` |
| P4 | The user denies pasting from other applications | The read fails | `Err(PermissionDenied)` and onboarding (H-1b) |
| P5 | A named-pasteboard test passes when the general pasteboard would fail (R-26) | Test the general pasteboard | No interface change |

`ClipboardBackend` errors, `PermKind::Pasteboard`, and `PermState` cover the outcomes. WS-21 subtask 1 researches the APIs before running the bundled `clipboard` self-test (H-1b).

## KT-6. Silent removal of Windows hooks

Windows may remove `WH_*_LL` hooks without notification when they exceed `LowLevelHooksTimeout`.

| ID | Outcome | K-3 mapping |
|---|---|---|
| W1 | The hook stays installed | Normal operation |
| W2 | A tagged probe detects removal | `Captured::ForceLocal(TapTimeout)`. Return to `Observe` and reinstall the hook. |
| W3 | Removal goes undetected | Local input resumes automatically. Remote input stops and the target lease expires on its deadline (D-05). Optional `set_watchdog` can end control. |
| W4 | Secure desktop or UAC delivers no events to the hook | The lease expires (T-5, T-7). |

`ForceReason::TapTimeout`, `set_watchdog`, and the lease deadline cover the outcomes. WS-70 subtask 2 and GF-WIN verify the behavior.

## KT-7. Key repeat for injected input

Determine whether the target OS repeats a key held through injection. D-10 expects no automatic repeat on macOS or Windows. X11 and Wayland need verification.

| ID | Backend outcome | Rule |
|---|---|---|
| R1 | The OS does not repeat | Implement repeat in the adapter (`repeat.rs`). |
| R2 | The OS repeats (X server or Wayland client) | Disable adapter repeat. Testing should reveal duplicate keystrokes if both mechanisms run. |

Each adapter makes this decision internally. `InputSink` still dispatches one `Down` and one `Up`. WS-20 and GF-WIN confirm R1. WS-71 (Xvfb for Q-1) and WS-72 (GF-WL) confirm R2.

## KT-8. InputCapture portal availability and behavior

Verify the portal and compositor version, `cursor_position` in `Activated`, compositor emergency release, and `Disabled` or `Deactivated` behavior.

| ID | Outcome | K-3 mapping |
|---|---|---|
| I1 | The portal or interface is missing | `SourceCaps{false,false}` disables the source. `start` returns `Err(Unsupported)` and omits `CONTROL_SOURCE` (U-3(o)). |
| I2 | The user denies permission | `start` returns `Err(PermissionDenied)`. Revocation during use gives `Stopped(PermissionLost)`. |
| I3 | `Activated` omits the cursor position | The adapter supplies `x,y` from the barrier, using the segment midpoint if needed. `Activated{x,y}` keeps its `i32` fields. |
| I4 | The compositor sends `Deactivated` or `Disabled` | `ForceLocal(CompositorReleased)`. The adapter issues `Enable` again. |
| I5 | An activation is stale after `ZonesChanged` | The existing contract ignores `release` for stale activations. The router discards the old `rev`. |
| I6 | The client freezes and the compositor has no emergency release | **T-18**. A shortcut and a watchdog on a separate thread mitigate the risk. Verify in GF-WL. |

U-3(o) documents the no-source case. WS-72 and GF-WL verify the outcomes.

## KT-9. libei relative motion scaling and acceleration

Determine whether EIS deltas are logical pixels or device units, and whether the compositor accelerates `ei_device_pointer_motion`.

| ID | Outcome | Mapping |
|---|---|---|
| M1 | Logical pixels with no additional acceleration | Use `Motion` directly. |
| M2 | Other units or acceleration | Apply a measured fixed scale in the adapter for both directions. `Motion` keeps logical pixel units as defined in K-1. |

The adapter handles conversion. WS-72 verifies it in GF-WL. T-3 accepts differences in how pointer movement feels.

## KT-10. macOS 27 Local Network permission

Determine how permission behaves for raw multicast sockets. The OS provides no preflight API.

| ID | Outcome | K-3 mapping |
|---|---|---|
| N1 | Granted on first use | `PermStatus.local_network` moves from `NotDetermined` to `Granted`. |
| N2 | Denied | Infer `Denied` from the error. Manual IP still works (R-15). |
| N3 | The state cannot be determined | `PermState::Unknown` |

`PermState` already covers `Unknown` and `NotDetermined`. WS-03 and WS-60 record the observed L-12 result.

## KT-11. Conditional clipboard writes with X11 timestamps

Verify whether `SetSelectionOwner(time = last timestamp)` provides an atomic conditional write and whether XFixes provides a reliable `selection_timestamp`.

| ID | Outcome | K-3 mapping |
|---|---|---|
| X1 | The atomic check works | If the selection has a newer timestamp, `write_*(expect)` leaves it unchanged and returns `Err(Changed)`. |
| X2 | The timestamp is unreliable or the server ignores it | Check then write, as on macOS (T-12). |

`ClipWriteError::Changed` covers both. D-12 directs backends to use an atomic operation where available. WS-71 verifies this with Xvfb for Q-1 and also in GF-X11.

## KT-12. BLE peripheral role by OS

Determine whether the available adapters on macOS, Windows, and BlueZ support advertising and a GATT server.

| ID | Outcome | K-3 mapping |
|---|---|---|
| B1 | Peripheral mode is supported | `BleTransport::advertise` returns `Ok`. |
| B2 | Peripheral mode is unsupported | `advertise(true, ..)` returns `Err(Unsupported)`. The central role can still work. D-18 is independent of the BLE role. |
| B3 | Bluetooth is off or permission is denied | `Err(NotConnected)` or `PermStatus.bluetooth=Denied` |

The interface covers all three outcomes. WS-74 verifies them in GF-BLE.

## Outcomes requiring an interface change

Only KT-3 requires an interface addition. U-1 adds per-backend clipboard capability reporting for `Hello`. The other two proposals in [Port compatibility](kecocokan-port.md) come from method analysis. U-2 makes `ForceReason::Overflow` optional and U-3 clarifies comments.

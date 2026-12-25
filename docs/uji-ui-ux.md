<a id="panduan-uji-ui-dan-ux"></a>
# UI and UX test guide

Check three questions separately. Does the UI send the correct command? Do users understand the consequences? Does the intended computer actually receive input or files? Use automation, user studies and hardware tests respectively.

[Acceptance matrix](#acceptance-matrix) · [Visual regression](#visual-regression) · [User testing](#user-testing) · [Accessibility](#accessibility-checks) · [Automation](#automated-tests) · [Hardware](#hardware-and-recovery) · [Decision sheet](#decision-sheet) · [Archive](#archive)

<a id="matriks-penerimaan"></a>
## Acceptance matrix

The **62 acceptance scenarios** check both presentation and effects. Verify command type, count, arguments, IDs and resulting state. When an action should be blocked, confirm that no risky command was sent.

<a id="regresi-visual"></a>
### Visual regression

Run V1–V5 in the app WebView with [synthetic data](../fixtures/ipc/app_state.json). Match state, size, theme, zoom, OS and display scaling for each reference and candidate image pair. Save screenshots and state and focus checks. Review changes before replacing references. Keep simulation results separate from physical input evidence.

After connection, the Home map and session status should stand out more than pairing buttons. In lists, check that spacing and dividers distinguish groups without nested cards or stacked shadows.

| ID | Scenario | Pass criteria |
|---|---|---|
| V1 | A controls B while C is selected and keyboard focus is on another action. Reverse control, then return locally. | The local marker stays on A. The Deep Clay outline (Pale Clay in dark mode) and recipient label move to B and back to A. Controller, selection and keyboard focus are distinct from the recipient, including accessible names and states. Session summary, map and list agree. |
| V2 | Test local, remote and uncertain pointer holders, missing data, rejected requests and partial Broadcast acceptance. | Highlight valid `pointer_on` or actual `focus.members` with input type. Show waiting or unavailable when uncertain. Never mark requested, rejected or disconnected destinations. Highlight the monitor group when only a device ID is known. |
| V3 | Resize 1140 × 800 to 520 × 560 and back with active control, selection and an incoming offer. Try both themes, 100% and 200% zoom, long names and widths near navigation breakpoints. At 100%, also try 780 × 661, 781 × 560, 850 × 741 and 900 × 780 with three computers, one older clipboard peer and no pending offer. | Recipient, return action, incoming count and device list remain accessible. No overlaps or horizontal page scrolling. The list provides equivalent states and actions if the map cannot fit. Selection and focus persist. On the three-computer fixture at 100% with details closed, the clipboard hint, permission review, switch and file picker fit without scrolling. |
| V4 | Compare monitor, laptop and unknown-device illustrations, portrait displays, offline states and both themes. Disconnect the network and enable reduced motion. | Local assets render offline. Use neutral shapes for unknown device types. Names and OS never determine chassis. Illustrations preserve edge geometry. Labels and icons remain legible. Muted Blue marks active connections and Soft Clay highlights at most one primary action per view. |
| V5 | Select by click and keyboard, change focus, open the editor, move a group and cancel. Return to the map and activate control. Repeat during progress updates. | Selection and layout edits send no `focus_set`. The control button sends one request to the selected ID. Wait for confirmed state before highlighting. No switch after dragging, draft loss, map flicker or stolen focus. |

<a id="kendali-dan-navigasi"></a>
### Control and navigation

| ID | Scenario | Pass criteria |
|---|---|---|
| K1 | A local, A controlling B, then B controlling A. Repeat with duplicate names. | *Control B*, *Return to this computer* and *Take back control* appear at the right times with correct IDs and commands. Opposite directions have different labels. |
| K2 | Follower, local holder, enabled without holder, then disabled. Repeat without the classic controller role. | Only followers see *Bring pointer here*. Use `pointer_on` without guessing. Following works without the classic role. |
| K3 | Command accepted before state change, failed request, recovery notice, initial data failure, *Return control here* without a snapshot, and retry. | No premature success, repeated requests or stale results. Return stays available. Valid gaps between events do not signal disconnection. |
| K4 | Conflict and change a shortcut. Try a Wayland receiver shortcut in the focused window. Test with and without a tray. Close and reopen when a tray is available. | Recovery instructions match the role. Tray works with the window closed. Rust tests cover status, labels, action eligibility and effects for each mode. |
| N1 | Open all four menus and legacy subpages, then go back with keyboard and mouse. | One parent menu selected, all seven previous functions reachable. Permission, update and transfer indicators open the right sections. |
| N2 | Open manual addressing, manage file and clipboard permissions, review dropped files and open updates. Remove a peer as its link is clicked. | Focus reaches the intended control. If the target disappears, focus the list and explain. Never substitute a neighbor. |
| N3 | Open and close the editor, permissions and discovery ten times. Send progress while editing. | No duplicate listeners or commands. Permission polling stops on hidden subpages. Preserve drafts, caret and selection. |
| N4 | With a saved computer offline, pair another from **Connect a computer**. Return to Home and use the keyboard to check the outcome after a timeout. Repeat after moving to a different control. | Focus returns to a visible heading when the check disappears. An action taken elsewhere keeps its focus. |
| N5 | Focus a main menu button and resize the window until **Current panel** replaces the buttons. Switch back. Repeat with the pending transfer shortcut focused, then let the last offer expire in the compact window. | Focus follows the visible control. When the shortcut expires, focus returns to **Current panel**. The active view stays open. No file decision is sent. |
| N6 | On Windows or Linux, resolve the last permission prompt with the **System permissions** tab focused. Repeat while viewing **General**, **Network**, and **System permissions**. Repeat while editing the device name. | A disappearing tab returns focus to the selected tab. The open permissions view remains selected until you leave it. A text field keeps its draft, selection and focus. |
| N7 | Press Ctrl+1 to Ctrl+4 and Ctrl+comma (Cmd on a Mac) from each view. Repeat while a file name is being composed, with AltGr, with a key held down, while a pairing dialog is open and with one of these keys set as the return shortcut. | Each key opens its view once and focuses the menu button. The input method, the dialog and the return shortcut keep the keys. The tooltips and accessible names show the same keys. |

<a id="peta-perangkat-dan-penyiapan"></a>
### Device map and setup

| ID | Scenario | Pass criteria |
|---|---|---|
| W1 | No devices, all offline, one online, multiple monitors, duplicate names. | Primary action matches state. Clicking a card only selects it. IDs agree across map, list, Sharing and Broadcast. |
| W2 | Partial right edge, indirect route, placed target without an edge route and unplaced monitor. | Directions reflect applied routes. Manual control remains available when eligible. Never invent a cursor position. |
| W3 | Move groups by drag, arrow controls and keyboard. Cancel in motion and attempt overlap. | Valid moves are equivalent. Cancel restores positions. Overlapping layouts cannot be saved. |
| W4 | Reverse preview response order, receive a new layout and unplug a monitor during editing. | Stale responses preserve drafts. Replacement rechecks baseline and monitors. Save confirmation applies only to this computer. |
| W5 | After a conflict, reload at 150% scale. Reconnect the remote display at 100% before or after the reply. Repeat on the same connection and with a change of primary display. Send the original display list while the reload is pending. | A stale reply cannot discard the draft. The next save uses the current display information even if all positions are identical. |
| W6 | Drop an Apply reply. Check again by keyboard, return the stored layout or keep editing, then deliver the old reply. Repeat with an incomplete reply arriving during the check and a missing monitor number response. | Submit one write. Concurrent checks share a single read. Keep the busy indicator until that check finishes. A late result cannot clear newer edits. Retry monitor identification only on request. |
| W7 | During a display conflict, restore the original scale or primary monitor in the same session. Reject or time out the reload. Return an old reply after the next report. | The draft and undo history remain. Apply returns with the correct original display list. Focus leaves Reload when it becomes Cancel. |
| A1 | Open **Connect a computer** on either side with empty discovery, disabled listener, denied network, manual address and an expired 60-second window. | Users know which computer needs action. Discovery and selection produce visible feedback. |
| A2 | Mismatched codes, attempt replaced during a click, double-click, Enter, Escape and simultaneous confirmations. | Send only the valid decision for the correct attempt. Lock submitted controls. Declining or closing while waiting never confirms again. |
| A3 | Pair for one-way control, shared pointer, files only, one-way text, clipboard and files both ways and custom combinations. On the receiver, allow only one direction of a request for both. Repeat on an existing profile. | Check all six permission bits and roles on both sides. Summaries and arrows match commands. A receiver that allows one direction shares nothing in the other. No extra access or reset of saved choices on opening. |
| A4 | Simulate storage failure, late results, duplicate names, offline peer, denied OS access and restart. | Show readiness only with evidence. Users can continue from the right device without repeating valid steps. |
| A5 | After pairing, choose a side, cross and return. Repeat with two displays on either computer, with a saved computer offline, with *Finish later* and with only *Files* selected. | The question about the side appears in each case with control and the other displays keep their places. Return instructions appear before the trial. Distinguish manual status from physical observation. Sharing only files requests no new input permission. |
| A6 | Turn on a permission, undo it before the first save completes and change a setting on a second device. Delay the original reply beyond both status checks. Repeat for the keyboard setting and the file shortcuts. | Unchanged values from an older snapshot cannot dismiss the warning. Confirm the first save, then verify that the second choice is sent only once. Check each device independently. |
| A7 | Delay or reject a removal. Drop the update for a successful removal. Try a second click and a fresh pairing while an old reply is in flight. | Until removal is confirmed, show possible remaining access, prevent repeat submissions and allow disconnecting. A previous reply cannot modify the new pairing. |
| A8 | Revoke control, suppress the update, then change only clipboard access after a late save or a failed removal. Submit the old values directly to the test actor. | An unchanged read keeps the switches locked after a confirmed revocation. The actor rejects the stale group without saving. The next reviewed change leaves control off. |
| A9 | Fail the removal check, activate **Check again** by keyboard and confirm that the device has disappeared. Repeat for the last device and for a delayed storage failure. | Announce removal once and focus the list heading when its control disappears. A late storage failure explains how to recover, with no repeated removal. |
| A10 | Pair again from either side while a saved permission is being revoked. Deliver the update before or after the review. Confirm with an older dialog. | The updated dialog reflects the change and requires a new review. A stale approval cannot restore access. Verify this with the device online and offline. |
| A11 | While retrying incoming connections, change the saved port or disable listening. Repeat for Bluetooth while a previous network port is still active. | A delayed retry cannot enable listening or bind a different port. A Bluetooth retry preserves the active port. Check that the action regains focus or moves to a visible control. |

<a id="berbagi-dan-pengaturan"></a>
### Sharing and settings

| ID | Scenario | Pass criteria |
|---|---|---|
| S1 | No peer, offline peer, read on A only, write on B only, bidirectional, paused and permissions revoked while open. | Global and directional states agree. Guidance identifies A or B. Never infer delivery or a definite recipient from `idle`. |
| S2 | Three test computers, two potential recipients, one older version. Change focus and controller roles. | Distinguish automatic text from explicit sending and version limits from permission denial. Test old and new IPC data for extensions. |
| S3 | Copy before startup or during pause, resume, explicitly send to B, focus C, revoke and restore permission. Drop and delay replies. | Withheld content never spreads to C. No automatic resend. Pending confirmation may become `unconfirmed` without affecting newer results. |
| S4 | Identically named recipients, direct route becomes relayed, destination disappears, files dropped during pairing. | Keep the reviewed ID and recipient or block the send. Dropping alone never sends files. |
| S5 | Two offers, one conflict and a notification during a dialog. Expire one offer. | Counts and order agree. Preserve dialog focus. Notification clicks open the intended ID or explain expiry. |
| S6 | Full queue, progress with an offer and a name conflict waiting, editing a selected name again, cancel after partial publication. | Match engine phase. Progress stays visible above the decisions at 520 × 560. Preserve focus and text, invalidate stale decisions and keep deadlines fixed. Per-entry results agree with disk. |
| S7 | Disable drag and drop. In Sharing use **Choose folder…** for a nested folder and review the summary. Cancel the replacement picker, then replace and send. | Opening or canceling sends nothing. Cancel preserves the draft. Replacement requires new recipient selection. Verify hierarchy, names and contents after confirmation. |
| S8 | Copy locally during a remote text fetch. Repeat with source disconnection and reconnection with different format support. | Stale replies preserve newer copies. Receiving ends on disconnect. Unsupported formats stay local and new supported copies can be shared. |
| S9 | Disconnect during a cross-screen file copy. Reconnect before expiry and repeat after expiry. | The first copy arrives once in the selected folder with identical contents. The expired transfer ends without a new copy. Default Downloads remains untouched. |
| S10 | Delay a cancellation reply during a name conflict. After timeout retry, then deliver the old reply. | Lock conflict choices during cancellation. Retry requires user action. Stale replies cannot reopen conflicts or change the latest result. |
| S11 | Pause or resume from Sharing. Return to Home. Read the old revision, then deliver the delayed reply without a state event. Check the send control with keyboard and pointer. | Both views and assistive text report uncertainty. Manual sending stays unavailable until confirmation. No clipboard transfer or repeated setting change occurs. |
| S12 | Save the device name at revision 13 without delivering its event. Pause or resume at revision 14. Return revision 13 during and after the reply. | Status stays unknown and Send stays unavailable until the clipboard change is confirmed. Verify a later tray change, screen lock and recovery. |
| S13 | Hold the file offer reply, change the route, check transfers and clear the selection. Pick a second file, then deliver the first reply. | Keep the reviewed destination while waiting. Status checks and clearing send no offers or cancellations. An older reply cannot clear a newer selection. |
| S14 | Lock the session during a pause or resume request and delay the reply until after unlock. Repeat with a status read in flight. | The temporary lock cannot confirm the setting. Both views retain the pending status until the saved choice is known. No manual send or second write occurs. |
| B1 | Select two recipients. Reorder monitors, remove a monitor or revoke permission before starting. | Keep stable monitor IDs or request reselection. Never silently substitute monitors. |
| B2 | All decline, only one accepts, member disconnects and user stops from another menu. | Show actual recipient count and clear failure. Never switch destinations or restart without a request. |
| X1 | Edit the name and the port without saving, turn on a switch, receive an old revision, change device permissions, try updating during transfer or shared pointer use. | Preserve local edits and unrelated values. Show delay reasons and relevant actions. |
| X2 | Mac without Bluetooth, Windows, Linux with and without feature support, changed app permissions after update. | Instructions match package and OS. Unavailable features request no permissions. Unknowns remain explicit. |
| X3 | Eight WebKit combinations, long names, full keyboard navigation, VoiceOver and Narrator. | All essentials reachable. Focus and state readable. No clipped actions, lost context or repeated announcements. |
| X4 | Edit a name without saving. Simulate an external change to that same name, then a newer one. Save only a port change. | Show the latest name and never resubmit the old one. Lock edits during restart or update installation and restore them on failure. |
| X5 | Fail the first settings read. Retry, save the name, edit it again and delay the first reply. Turn on two switches while it waits. Check a partial update, then all saved values. | A fresh read never repeats the save. On a versioned connection require a newer revision and every submitted value. After an initial read without a revision, a separate read can report a full match. Later draft values survive. The recovery action stays reachable by keyboard in a narrow window. |
| X6 | Withhold the reply for a switch, then for the name. Select **Check again** with a different value, a partial result and an unavailable read. Deliver the old reply while a later edit is being saved. | Each row reports its own uncertainty and shows the last saved value. **Check again** only reads. The typed name stays, other rows stay usable and a superseded reply is ignored. |
| X7 | Hold Enter while closing device details, dismissing the folder picker and requesting a permission. Then use the arrow keys to move a display. | Focus returns to the selected device. Each button acts once per press. The picker and permission prompt stay closed. Arrow keys can still repeat. |
| X8 | Start copying diagnostics. Tab to **Open log folder** and activate it. Have the folder request fail before the copy finishes. Try each action again using the keyboard. | Each button keeps focus and allows one request at a time. The late copy reply leaves the folder error visible. A new copy shows its own result. Errors omit private paths. |
| X9 | Use an input method to compose a file name during transfer updates, edit the device name and enter a manual address. Confirm a candidate with Enter and cancel another with Escape. Hold a key across a focus change. Repeat while searching for a device and with a pairing request open. | The input method keeps focus and its text selection. No premature rename, save, pairing decision or search reset occurs. A fresh Enter confirms the final name. **Apply choices** submits it once. A fresh Escape dismisses the intended control. |
| X10 | Select **Record shortcut** and press a safe combination, a common command such as Ctrl+C, one key alone, the current shortcut, AltGr with a letter, Tab and Esc. Repeat with the keyboard only and with an input method on. | Nothing is saved before **Save**. A refused combination says why and keeps recording. Tab and Esc leave the recorder. Focus returns to the button and the lists show the recorded keys. |
| X11 | Switch **Theme** between System, Light and Dark, then change the system theme. Restart the app. | The window, its title bar and its menus change together without a reload. System follows the operating system. The choice survives the restart. |
| X12 | With the network off, select **Get help** next to a connection error, a refused access, a failed transfer and a system permission. Go back and close it with the mouse and with Esc. | The matching topic opens inside the app and matches the installed version. Focus moves to its title and returns to the control that opened it. |

<a id="uji-pengguna"></a>
## User testing

**Run U6 first**, before demos, practice, U1–U5 or color explanations. Use a static image with three distinct synthetic names, A local, B receiving control and no additional hints. Vary positions across participants. After loading, display for two seconds, hide and then read U6 aloud. Allow unlimited response time. Score only first exposure. Compare designs with separate groups to avoid recognition effects. For screen reader users, test comprehension of status announcements separately without a visual time limit.

**Initial formative pilot.** Recruit five new users and five experienced input-sharing users per round. Include macOS, Windows, keyboard and screen reader users where available. Report U6 visual groups separately. Below five visual participants in a group, report the actual count and leave that target unassessed. Use different new participants for baseline and candidate first-use tests. Counterbalance version order for experienced participants in U1–U5 to detect learning effects. Match tasks, computers, scale, initial permissions and routes. This small sample identifies obstacles and cannot estimate population success rates.

For U1–U5, read the goal without naming menus or expected labels. Time from the end of instructions to the visible outcome. Record unnecessary page changes, help, wrong destinations and the participant’s explanation. Separate OS or network delays from decision time. Include failures, interruptions and reasons. Use synthetic data and local observation sheets.

| ID | Read aloud | Proposed pilot target |
|---|---|---|
| U6 | “Which computer is yours locally, and which will receive your typing?” | At least 4/5 in each visual group identify **both correctly** on first exposure without hints. Record answers separately to locate confusion. |
| U1 | “Use this mouse to reach the computer on the right, then come back here.” | Begin with the app open on two unpaired computers. At least 4/5 new users complete unaided. Record round-trip time and compare medians with baseline. |
| U2 | “Another computer controls this one. Take it back.” | Test with another panel open and with the window closed. Everyone must find recovery without choosing the reverse direction. Target median discovery time ≤10 seconds. |
| U3 | “Send one file to this laptop. Give it no mouse, keyboard or clipboard access.” | At least 4/5 new users complete unaided. Check both sides. Zero extra permissions and wrong destinations. |
| U4 | “Who could receive text you copy now? Pause sharing and explain what happens when you resume.” | Show three computers with different permissions. At least 4/5 per group explain eligible recipients and handling of copies during pause. |
| U5 | “Send a test document to the second computer with that name. Resolve a conflict without replacing the old file.” | At least 4/5 per group complete unaided. Zero misdelivery or overwrites. Check disk and record time to find the conflict. |

Divide correct unaided completions by everyone starting the task, retaining failures. Report raw counts by group. For U1–U5 add median successful times and sample sizes. Compare equivalent tasks and setups only. Separate U2 action discovery time from technical input release time.

**Decision.** Adjust targets after measuring the baseline. For missed targets or repeated confusion, revise the affected area and retest with participants unfamiliar with the solution. Stop expansion after any misdelivery, unapproved send, excess access, loss of control or corruption. Record untested tasks when participants or devices are unavailable.

### Repeatable setup for the new-user pilot

Keep observer notes and answer keys off the participant’s screen. Use disposable OS accounts, synthetic files and participant codes. Get consent before recording. Keep only the task, version, OS, route, permissions, timings and anonymized observations needed to reproduce the outcome.

- **U2.** Start a fresh incoming session for each attempt. Alternate which condition comes first across participants. Record the time to select the recovery action separately from the time until local input works. Repeat both conditions in the opposite order for the next participant.
- **U3.** Start with no saved pairing on either side. Verify file contents and both permission sets after the task.
- **U4.** Connect A directly to B and C. Allow A → B and A ← C for text, with no B–C link or controller relay. Copy a new marker on A while paused. Resume without copying again. Check that the marker stayed local, then verify that only B gets the next new copy.
- **U5.** Give two receivers the same display name. Identify the intended physical computer and its distinguishing ID prefix before the trial. Place an older file of the same name there. Compare both contents after the transfer and check for unintended offers on the other receiver. If a third computer is missing, leave U4 and U5 unassessed.

For a separate internal hardware trial, test Windows as controller and macOS as receiver, then reverse roles. Include the return shortcut, window and tray recovery, network loss, lock, sleep, permission withdrawal and both shared pointer recovery actions. Follow the [release timing procedure](gerbang/README.md#measuring-release-timing-ap). An obscured release or lost focus without independent evidence leaves timing unassessed. Keep physical observations separate from synthetic tests and from the [capability matrix](matriks-kemampuan.md).

<a id="pemeriksaan-aksesibilitas"></a>
## Accessibility checks

Use these guidelines for WebView design and verify each check in the running app.

- **Dialogs.** Follow the [WAI-ARIA modal pattern](https://www.w3.org/WAI/ARIA/apg/patterns/dialog-modal/). Make title and code readable immediately. Keep Tab and Shift+Tab inside, exclude collapsed controls and restore focus logically. Test replacement dialogs and incoming offers.
- **Focus and status.** Follow [focus not obscured](https://www.w3.org/WAI/WCAG22/Understanding/focus-not-obscured-minimum.html) and [accessible status messages](https://www.w3.org/WAI/WCAG22/Understanding/status-messages.html). Aim to show focused primary actions in full. Announce holder changes and important results once. Avoid reading every progress or countdown update.
- **Movement and targets.** Provide [click alternatives to dragging](https://www.w3.org/WAI/WCAG22/Understanding/dragging-movements.html) and keyboard access. Design for at least 24 × 24 CSS pixels and check [size or spacing exceptions](https://www.w3.org/WAI/WCAG22/Understanding/target-size-minimum.html) for dense controls.
- **Legibility.** Test [text contrast](https://www.w3.org/WAI/WCAG22/Understanding/contrast-minimum.html) at 4.5∶1 for normal and 3∶1 for large text, plus [non-text contrast](https://www.w3.org/WAI/WCAG22/Understanding/non-text-contrast.html) at 3∶1 for essential indicators. Check composited backgrounds with transparency. Include text labels for states. Test light, dark, high contrast, reduced motion and reduced transparency.
- **Assistive technology.** Use VoiceOver on macOS and Narrator with WebView2 on Windows. Check names, roles, values, focus order, edge instructions, duplicate names and restored window status. Report live results separately from DOM checks.

<a id="pelaksanaan-teknik"></a>
## Engineering checks

<a id="pengujian-otomatis"></a>
### Automated tests

Extend the [project harness](../desktop/ui-tests/harness.mjs). Use `devices`, `onboarding` and `connect` for A, `layout` and `geometry` for W, `shell`, `pointer` and `identity` for K and N, `transfer` for S, `broadcast` for B, `settings`, `help` and `selftest` for X. On Windows the self-test also switches the native theme for X11. `style` checks sizes, colors and contrast, and `wording` checks the vocabulary. Add small tests for state selectors. Compare command effects across JS navigation and the Rust tray.

For V1–V5 extend [layout](../desktop/ui-tests/layout.test.mjs), [session](../desktop/ui-tests/shell.test.mjs) and [WebKit matrix](../desktop/ui-tests/webkit.swift) tests. Check recipient, focus and selection independently when the recipient ID changes without a role change. Simulate page changes and count IPC calls.

Run from the repository root. The Swift and self-test steps use macOS. On Windows and Linux follow [CI WebView steps](../.github/workflows/ci.yml). Use standard builds on hardware. The [build script](../desktop/build.rs) separates permissions and capabilities by build in `OUT_DIR`.

```sh
node --test --test-concurrency=1 "desktop/ui-tests/*.test.mjs"
swift desktop/ui-tests/webkit.swift "$(mktemp -d)"

<a id="uji-mandiri-macos-dengan-ipc-tiruan-di-paket-dev-hooks"></a>
# macOS self-test with mocked IPC and dev-hooks
report_dir="$(mktemp -d)"
cargo run --locked --manifest-path desktop/Cargo.toml --features dev-hooks -- --self-test ui --report "$report_dir/report.json"
python3 desktop/ui-tests/check-webview.py "$report_dir/report.json"

<a id="bangun-kembali-versi-standar-sebelum-memeriksa-izin-dan-tes-rust"></a>
# Restore the standard build before permission checks and Rust tests
cargo build --locked --manifest-path desktop/Cargo.toml
cargo test --locked --manifest-path desktop/Cargo.toml -- --test-threads=1
cargo test --locked --all-targets -- --test-threads=1
cargo fmt --all -- --check
cargo fmt --manifest-path desktop/Cargo.toml -- --check
```

Cover [pairing](../tests/engine_pairing.rs), [control](../tests/engine_control.rs), [shared pointer](../tests/engine_shared.rs), [Broadcast](../tests/engine_broadcast.rs), [sharing](../tests/engine_sharing.rs), [clipboard](../src/clip_sync.rs) and [IPC snapshots](../tests/ipc_snapshot.rs) as applicable. Follow [contributor guidance](../CONTRIBUTING.md) for OS adapters. UI changes require a report with no console errors or missing or skipped required actions. Use only synthetic data in CI artifacts.

**UI performance.** Compare open and hidden windows and active transfers on the same hardware and power conditions. Record DOM updates, main process and WebView CPU and memory, time to usability and click-to-feedback latency. Repeat with snapshots up to 10 Hz and progress up to 4 Hz per offer under the [event contract](../src/engine/api.rs). Progress must never recreate the map, move focus or start network requests. Investigate consistent increases over baseline. Measure cross-computer input latency separately.

<a id="uji-perangkat-dan-pemulihan"></a>
### Hardware and recovery

1. Use a test account with synthetic clipboard contents and blank documents. Use [isolated test profiles](../desktop/src/profile.rs) and separate ports where needed. Profiles alone cannot isolate the OS clipboard or input devices. Verify executable, profile, version, revision and package hash. Check permissions for the actual app. Establish a local return path first. Keep daily clipboard data, pairing codes, addresses, real names and sensitive paths out of reports.
2. Test **Mac mini ↔ MacBook**, then **Mac ↔ Windows x64** both ways. Start with LAN, then Tailscale if available. Record actual route, multiple monitors and mixed scaling. Perform ten round trips per tested direction. Check exactly-once synthetic typing, visible cursor restoration and zero held keys. Follow [GF-MAC2](gerbang/GF-MAC2.md), [GF-WIN](gerbang/GF-WIN.md), [GF-KEY](gerbang/GF-KEY.md), [GF-LAN](gerbang/GF-LAN.md) and [GF-TS](gerbang/GF-TS.md).
3. Disconnect, lock, sleep, wake and reconnect. Apply the [release timing procedure](gerbang/README.md#measuring-release-timing-ap) for the corrected ≤2 second limit where applicable. See [GF-PERF](gerbang/GF-PERF.md) for latency and clock uncertainty. Test shared pointer on two machines, then full and partial three-computer networks under [GF-POINTER](gerbang/GF-POINTER.md).
4. Use three computers for multiple clipboard destinations, copies before startup or during pause, focus changes and partial Broadcast. Verify hashes, sizes, conflicts and partial results at the destination. Follow the four-computer procedure for GF-LAN.9 claims.
5. For [GF-DIST](gerbang/GF-DIST.md), compare a fresh installation, upgrade from a populated profile and compatible recovery package. Verify pairings, grants and revocations, layout, incoming folder, shortcut, autostart and reopening from the tray. Connection changes must preserve trust decisions. Keep `dev-hooks` out of distribution builds.

<a id="lembar-keputusan"></a>
### Decision sheet

Record one row per scenario, revision, direction, route and participant group. Separate simulated WebView and physical results. Report **62 scenarios including V1–V5** and **six tasks including U6**. Mark untested cases. Use the [repository status and evidence format](gerbang/README.md) for formal gates. UI results alone cannot change the [support matrix](matriks-kemampuan.md).

| Case and revision | Platform, direction and conditions | Expected | Actual and measurements | Status and redacted evidence | Follow-up owner |
|---|---|---|---|---|---|
| V1–V5, one row per case | OS, size, theme, scale and mode | [Visual matrix](#visual-regression) | Recipient, selection, focus and command count | Untested · attach reference and candidate | |
| U6, one row per visual group | Version, group and two-second exposure | ≥4/5 correct on both | Local …/5 · recipient …/5 · both …/5 | Untested | |
| U1–U5 and other technical cases | | | | Untested | |

**Proceed** when required scenarios pass, comprehension targets are met, no critical failures remain and the recovery package is tested. **Hold** areas with insufficient hardware or user evidence. **Revert to the earlier layout** if a critical regression cannot be fixed promptly. Document changes, permissions that must persist, new regressions and retest results before revising the decision.

<a id="arsip"></a>
## Archive

Tag `v0.1.33-alpha` preserves earlier documents and test evidence. Record new results and tested revisions in the [decision sheet](#decision-sheet).

- [UI and UX audit with screenshots](https://github.com/rutofui/Tetituts/tree/v0.1.33-alpha/docs/audit-ui-ux)
- [December 12, 2026 audit, remediation plan and verification evidence](https://github.com/rutofui/Tetituts/tree/v0.1.33-alpha/docs/audit-2026-12-12)
- [UX plan and both prototypes](https://github.com/rutofui/Tetituts/tree/v0.1.33-alpha/docs/rencana-ux), [initial results](https://github.com/rutofui/Tetituts/blob/v0.1.33-alpha/docs/rencana-ux/VALIDASI.md) and [comparison screenshots](https://github.com/rutofui/Tetituts/tree/v0.1.33-alpha/docs/rencana-ux/bukti)

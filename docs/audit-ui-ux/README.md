# Tetituts Desktop UI and UX audit

Senders now review file names and the destination before sending. In a 520 × 560 window, the recipient can choose **Accept** or **Decline** directly from the top card. The screenshot records the interface when the fix was verified, before the switch to English. [View after the fix](kiriman-masuk-setelah-perbaikan.png)

## Verification after the fixes

Antigravity Orchestrator (Neon) issued a **CLEAN** verdict on its third review. All 15 findings from the initial audit were resolved. The first two review rounds uncovered six follow-up findings, a clipboard status ordering bug, and a gap in notification test coverage. Neon reviewed the fixes and confirmed that no issues remained within the audit scope.

- In Chromium, canceling a draft produces zero transfer offers. Users can cancel the file picker, retry a failed transfer, and pick the next file using the keyboard. Pairing confirmation errors appear in the still-open dialog.
- If clipboard text is copied locally and forwarded to another computer, the transfer status waits for the destination computer's response. Tests cover late replies, dropped connections, and revoked permissions during a transfer. Notification tests verify the sender's name, the offer ID, and the window state, and check for duplicate notifications.
- A total of 332 UI tests, 114 Rust desktop tests, and 964 engine tests passed. An additional test transferred a 1 GiB file and compared the source and received hashes. All 26 macOS WebView checks passed without console errors. The WebView checks used simulated data. End-to-end testing on two physical computers and testing of Windows system notifications and screen readers are still pending.

## Second audit (revision `601bd21`)

The second audit found 16 issues. Codex Astra (GPT-6.2 Astra, Ultra effort) reviewed the fixes in 18 rounds and issued a **CLEAN** verdict in the final round.

- **Files.** Incoming offers now show their size and the time remaining to respond, based on the engine's monotonic clock (`answer_in_ms`). Users can hide the transfer history and resolve naming conflicts for all files at once. On macOS and Windows, **Show file** selects the file in the folder where the offer was saved. Linux omits this action because `xdg-open` takes a path and can execute the file.
- **Devices.** Permission labels now identify who can perform each action and on which computer. When control would fail, the app disables **Take control** and explains why. The **Connecting** state comes from the engine (`connecting`). A discovered device that has several addresses can be paired through an alternative address. Pairing security details are under **Security details**.
- **Settings.** The engine rejects shortcuts that use Shift as their only modifier and replaces existing shortcuts of that kind with the default. The form uses the engine's settings revision (`settings_rev`) to track edits, so a stale snapshot cannot make an edit appear saved. App updates wait for the user to save their changes before installing.
- **Layout and Broadcast.** **Apply** and **Cancel** are disabled when there are no changes. When **Start broadcast** is disabled, the UI explains what is still needed.
- **Physical verification.** The app keeps the **Unverified on physical devices** label required by the plan (L‑17/WS‑53).

Local verification passed 398 UI tests, 967 engine tests, 118 desktop tests, and 26 macOS WebView checks. Clippy reported no warnings. Testing with two physical computers, Windows, Linux, and screen readers is still pending.

## Conditions before the fixes

File transfers posed the highest risk. Dropping a file on the Devices page could immediately send an offer to another computer. A recipient who stayed on the Devices page could miss the offer entirely before its 60-second response deadline expired.

The audit covered all seven panels at revision `364dbf7`. The interface was rendered in Chromium at 1140 × 800 pixels in the light theme and 520 × 560 pixels in the dark theme. The interaction tests used simulated devices. The audit traced tray behavior, timeouts, storage, and control handoff through the Rust code. All 312 available UI tests passed. Testing on two physical computers and verification of system permission dialogs and screen readers were outside the scope of this audit. The screenshots below show the Indonesian interface at the time of the audit.

## High-priority findings

| Workflow | User experience | Fix and verification |
|---|---|---|
| **1. Send files** | With one eligible destination computer, drop a file while **Devices** is open. The app sends an offer immediately. The recipient's name appears only afterward, in a notification. [File handling](../../desktop/ui/panels/transfer.js#L182) | Show the destination and file names before sending. Route drops outside the Files panel to confirmation. Add **Choose files** so users can also complete the flow from the keyboard. Verify that canceling the confirmation produces zero offers. |
| **2. Receive files** | With automatic acceptance off, an offer arriving while **Devices** is open produces no notification on that page. **Accept** and **Decline** appear only after the user opens **Files**. The deadline is 60 seconds. [Recipient actions](../../desktop/ui/panels/transfer.js#L345) · [Deadline](../../src/transfer_mgr.rs#L41) | Show the sender's name and **View transfer** from every panel. Use a system notification while the window is hidden. Opening the transfer should reveal the pending offer immediately, even at the minimum window size. |
| **3. Choose broadcast targets** | With either direction of one-way permission, the target list gets the outcome backward. A PC that allows control and broadcasting is locked out when local broadcast permission is off. A PC can be selected when permission exists only on the local side. [UI permission check](../../desktop/ui/panels/broadcast.js#L7) · [Engine permission check](../../src/engine/mod.rs#L1647) | Use the control and broadcast permissions granted by the **destination computer**. Name the computer where the user needs to change permissions. Test each direction independently so broadcasting requires permission in only the direction of the broadcast. |
| **4. Arrange monitors** | Save two computers and take one offline. **Auto arrange → Apply** sends a layout containing only the local computer. The offline computer's position is removed from the saved and synchronized layout. [Test data](../../fixtures/layout/monitor-offline.json) · [Automatic arrangement](../../desktop/ui/panels/layout.js#L413) · [Saving the layout](../../src/engine/mod.rs#L1938) | Preserve offline monitor positions when arranging detected screens. Bring the second computer back online and verify that its previous position is still available. |
| **5. Pause sharing from the tray** | **Pause sharing** pauses only the clipboard. The pause icon replaces the control indicator even while the mouse and keyboard continue to be forwarded. A user may believe the control session has ended. The audit found this in the tray implementation. [Label](../../desktop/src/tray.rs#L213) · [Command](../../desktop/src/tray.rs#L546) · [Icon priority](../../desktop/src/tray.rs#L52) | Label the action **Pause clipboard sharing** and keep the control indicator visible during a session. Verify both indicators while controlling another computer. |
| **6. Broadcast the mouse to a specific monitor** | Select the second monitor, then change the order of the two monitors in the device data. **Start broadcast** still sends the second index, which now points to a different screen. The monitor count is unchanged, so no warning appears. [Target selection](../../desktop/ui/panels/broadcast.js#L69) · [Monitor list changes](../../desktop/ui/panels/broadcast.js#L219) | Save the selection using a stable monitor ID. If the selected monitor disappears, ask the user to select a monitor again before forwarding mouse movement. |

![The Devices page remains open as a notification confirms that an offer was sent to the Office PC.](kirim-dari-perangkat.png)

## Pairing, control, and accessibility issues

| Workflow | Finding | Fix |
|---|---|---|
| **Discover the first computer** | If LAN discovery fails, Devices says “No devices found.” The reason and **Try again** are in Connections. Manual connection asks for the destination IP address, but the destination computer provides no way to copy its own LAN address. [Device list](../../desktop/ui/panels/devices.js#L448) · [Discovery failure](../../desktop/ui/panels/connect.js#L483) · [Available local address](../../src/engine/mod.rs#L3516) | Show the failure and **Try again** in the list the user is already viewing. On the computer accepting the connection, add **Copy this computer's address** and include the current port. |
| **Enable macOS permissions from the keyboard** | Focus **Open Accessibility** and wait for the next automatic check, about 2.5 seconds. Focus returns to the page body even when the permission state stays the same. [Periodic check](../../desktop/ui/panels/onboarding.js#L151) · [Onboarding re-render](../../desktop/ui/panels/onboarding.js#L201) | Keep the button in place while the state stays the same. When it changes, send focus to the next relevant step. |
| **Return after taking control** | **Take control** switches input to the other computer immediately. **Return to this computer** appears on the source display. The shortcut that works while the mouse is on the destination is described in Settings. [Control button](../../desktop/ui/panels/devices.js#L137) · [Shortcut](../../desktop/ui/panels/settings.js#L100) · [Input switching](../../src/router.rs#L1529) | Show the current shortcut beside **Take control** before the user starts a session. |
| **Snap monitors together from the keyboard** | With a 3-pixel gap, one arrow key moves the monitor by 10 pixels and is rejected because the screens would overlap. The layout can still be applied with the gap even though the cursor cannot cross between screens. [Arrow key movement](../../desktop/ui/panels/layout.js#L374) · [Connected edge requirement](../../src/layout.rs#L204) | Provide a keyboard-accessible **Snap edges** action or a one-pixel movement step. Show feedback when two online computers lack a cursor path between them. |
| **Send clipboard contents while paused** | The send button stays enabled and the panel says the contents were sent. The engine can reject a send while paused and report the failure in a separate notification. [Panel message](../../desktop/ui/panels/transfer.js#L445) · [Command result](../../src/engine/sharing/clip.rs#L453) · [Pause check](../../src/clip_sync.rs#L1001) | Explain beside the button that clipboard sharing is paused. Confirm success once the transfer result is known. |
| **Edit settings while a save is in flight** | Enter name A, select **Save**, then enter B in the same field before the save finishes. The form reverts to A, shows “Settings saved,” and discards B. [Save completion](../../desktop/ui/panels/settings.js#L216) | Keep B as an unsaved change. Clear the changed state only when the field still contains the submitted value. |

## Visual hierarchy

The pairing dialog emphasizes the six-digit code and explains that the codes must match on both screens. The device list shows the words **Connected** and **Disconnected** beside the color indicators. Both patterns give users a clear state when they have to make a decision.

- **Put time-sensitive actions first.** At the minimum window height, the Send files and Clipboard cards appeared before the incoming offer. In the screenshot below, the **Accept** button is clipped by the bottom of the window and becomes fully visible only after scrolling. Move pending offers to the top while they need a response. [Card order](../../desktop/ui/panels/transfer.js#L113)
- **Give permission indicators space beside their labels.** At 520 pixels wide, the red dot overlaps the last letter of **System permissions**. Reserve room beside the label and include “needs attention” in the accessible name. [Indicator position](../../desktop/ui/style/base.css#L158)
- **Show physical screen numbers on the layout map.** **Identify monitors** displays sequential numbers on the physical screens, but the map cards show IDs such as `mac-utama` and `win-1`. Native macOS IDs can be UUIDs. Display the same screen number on the map card, followed by the computer name. [Map labels](../../desktop/ui/panels/layout.js#L142) · [Screen numbering](../../src/engine/mod.rs#L1073) · [macOS monitor identity](../../platform/macos/src/monitors.rs#L7)

![A 520 × 560 Files window in the dark theme. The incoming offer and its approval buttons appear below the Send files and Clipboard cards.](berkas-jendela-minimum.png)

![The three-monitor map shows the IDs mac-utama, win-1, and win-2 above the Identify monitors button.](1140-layout.png)

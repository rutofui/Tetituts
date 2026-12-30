# Changelog

All notable changes to Tetituts are documented in this file.

The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/). Pre-release builds use test package numbers (`0.1.x`). See each release for signing and device verification details.

## [Unreleased]

## [0.1.35-alpha] — 2026-12-30

### Added
- **Automatic route selection.** Paired computers can keep LAN, Tailscale and Bluetooth connected at the same time. Tetituts compares response time, variation and missed replies, and switches to a better connection when it is safe. **Devices** shows the active route and any connections on standby.

### Changed
- **Sleep while connected.** On Windows and Linux, a connection alone no longer keeps the computer awake. It stays awake while files are moving and for ten minutes after remote mouse or keyboard input, then follows its own sleep settings. Macs already did this.

### Fixed
- **Bluetooth reconnection.** With **Connect automatically** on, Tetituts looks for a previously connected Bluetooth computer when it comes back within range. The saved pairing also works after a change of Bluetooth address. A manual disconnect stays in effect until you reconnect or restart Tetituts.
- **Control on a busy computer.** The parts of Tetituts that carry input now run at a higher priority on Windows and macOS, so an app that fills the processor is less likely to end control or drop the connection. If a control request still goes unanswered, the last error says so. It used to read “protocol violation”.
- **Repeated Bluetooth attempts.** When only one computer has **Connect automatically** on, it waits longer after each refused backup connection. It used to try again every few seconds.

### Security
- **D-Bus library on Linux.** Updated `zbus` and `zvariant` to versions that fix RUSTSEC-2026-0724, RUSTSEC-2026-0740 and RUSTSEC-2026-0741.
- **System call library.** Updated `rustix` to 1.1.7, which fixes three low-severity advisories. Smaller updates to `if-addrs`, `async-io`, `plist` and `dbus-secret-service` are included too.

## [0.1.34-alpha] — 2026-12-29

### Added
- **Bluetooth-only control.** Launch Tetituts with `--bluetooth-control` to keep control on Bluetooth for that session. Your saved network addresses remain available for the next ordinary launch.
- **Help inside the app.** **Get help** next to a problem or in a message opens the matching part of the troubleshooting guide. It works offline and matches the installed version. Browse all topics from the same panel.
- **Record shortcut.** Press the new return shortcut in **Settings → Mouse & keyboard** instead of building it from lists. Tetituts refuses combinations that type text or that apps and the system often use.
- **Theme.** Choose System, Light or Dark in **Settings → General**. Title bars and menus follow the choice.
- **Menu shortcuts.** Press Ctrl+1 to Ctrl+4 to open Workspace, Sharing, Broadcast and Settings, or Ctrl+comma for Settings. On a Mac, use Cmd.
- **Keep both.** When a received file has a taken name, save it with a number after its name, for one item or for all of them.
- **Recent messages.** Reopen a message after it has left the screen.

### Changed
- **Connect a computer** is now one page. Open it on both computers, select **Connect** on one of them and compare the code. Opening it also accepts requests for 60 seconds. Connecting by address, over Tailscale and over Bluetooth moved there from Settings. **Settings → Network** still lists this computer’s addresses.
- **Pairing** has two steps. First compare the code, then choose what to share. **Pair without access** saves the computer without sharing anything. Select **Both ways** to allow clipboard text or files in both directions at once.
- **After pairing,** Tetituts asks which side the other computer is on before you try the pointer. This also works with several displays and while another saved computer is offline.
- **Devices** opens one computer at a time. Its page shows access in both directions, including what the other computer still has to allow. Keyboard, connection and file options stay closed and summarize what is on.
- **Settings** save each switch and list at once. The computer name, connection port and return shortcut have their own **Save** and **Cancel**.
- **Consistent wording.** The app says computer, access and shared pointer throughout. Error messages name the page and the control to use.
- **Readability.** Text, spacing and buttons follow one scale, small targets are larger and the layout adapts to narrow windows and 200% zoom.
- **Clipboard directions** on Home and Sharing show which connected computers can send or receive text, including one-way permissions, paused sharing and idle connections.
- **First control session** highlights the part of the screen edge to cross. Follow the return arrow, change the placement or finish the trial later. Choose Shared pointer separately when you want control in both directions.
- **Keyboard shortcuts.** The swap setting names the local Cmd, Win or Super key and shows which keys the paired computer receives.
- **Devices** distinguishes local connections, confirmed relays and slower routes. Round-trip estimates use existing keepalives. Copy diagnostics from Settings or the tray.
- **Local diagnostics** record event codes in two rotating files of up to 1 MiB each. Turn logging off in Settings at any time.
- **Engine diagnostics** retain the latest 64 screen-edge attempts in memory, without device identifiers, pointer coordinates or input content.
- **Screen switching** explains blocked edges and failed handoffs. When the window is hidden, system notifications also report switching and control failures.
- **Experimental features** in **Settings → Advanced** groups Bluetooth, Wayland and drag and drop. The app distinguishes access, live availability and [pending physical verification](docs/matriks-kemampuan.md). Existing profiles retain their choices.
- **Discovery and pairing** add searchable computer lists, manual refresh and countdowns for each person’s review. A paired computer keeps its own access choices.
- **Tailscale** shows when to sign in or wait for approval. Connections made with a short name use the authenticated address to identify the paired device and check file limits. A path change adjusts the limit for new transfers.
- **Large clipboard copies** keep arriving on slower connections while text is still moving. A stalled download has a separate message from an unconfirmed send.
- **Connecting by address** works on a direct LAN without a gateway. Addresses refresh when interfaces change. **Check connection** distinguishes a paired computer from a reachable computer whose identity still needs checking.
- **Sharing** shows a searchable selection, name conflicts, the reviewed receiving folder and preparation progress before files are offered. Cancel remains available during file checks.
- **Receiving files** supports search across large offers, name conflicts and saved results. Rename drafts survive page changes. Use **Find unresolved** to finish a batch or **Not saved** to check skipped and failed items.
- **Screen edges** respond to a short, steady push. The desktop can request control after 16 ms of continued movement and uses the latest position along the edge when the other computer responds. Touching the boundary or making a single flick keeps control local.
- **Display placement** offers **Change position** after pairing. Select a computer to place it beside your own displays. Several displays of one computer move together. Occupied sides are marked. Choose a free side and select **Apply**. Undo and redo work before saving. If the screens change, the draft stays available for review.
- **Windows edge transfers** now wait for release by default. You can enable immediate sending on contact for a particular recipient. Existing immediate-send choices are preserved.
- **Manual updates** include **Open GitHub Releases** in Settings. If the browser cannot open, you can copy the address. Test packages keep their own update instructions.
- **Opening Tetituts again** restores the existing window for that profile. If sign-in is still in progress, the first window opens when ready without a second profile warning. You can cycle through pending notifications without losing file requests.
- **Show files** can select received items in a compatible Linux file manager. For batches with multiple saved items, **Show in folder** locates an individual result under its final name. Search, focus and paging survive the trip to the file manager.

### Fixed
- **Bluetooth input on Windows.** When Windows initiates a Bluetooth connection, Tetituts requests shorter radio intervals for more responsive pointing and typing. It releases the request on disconnect and uses the system defaults if the request is unavailable.
- **Bluetooth transfers.** When both computers support the new flow control, Tetituts limits how much data can wait on the radio and batches typing while it drains. A file offer can now reach the other computer while a large clipboard text is still arriving. Simultaneous connections keep the Bluetooth link selected for control and file transfers.
- **Bluetooth on macOS.** After pairing, Tetituts gives macOS time to close the previous connection before opening control on the same device. A repeated notification from macOS can no longer replace an active data stream.
- **Screen edges.** Clicks, switching between a local and remote mouse, and reconnecting to the destination reset an unfinished push. Returning from sleep or unlocking discards queued mouse and keyboard input from before the desktop resumed.
- **Dragging between Explorer and Finder.** Starting a new drag clears the previous preview and any unused folder selection. The file pointer enters within the shared part of the screen edge, including at its last pixel.
- **Broadcast.** A computer leaves the selection if its access changes or a different display takes the selected monitor’s place, even while the session is starting. Other selected computers can continue.
- **Bluetooth on Windows.** Queued writes stay with their original connection when a computer reconnects. A failed write closes that connection so a later session can start cleanly.
- **Wayland.** Repeated activation signals preserve held keys. A new activation returns control from the old session first. An expired input stream start can no longer confirm a later crossing.
- **Shared pointer** no longer jumps back to the other computer right after it arrives while the local mouse or trackpad is moving.
- **Wayland control.** If the desktop pauses or closes an active input session, Tetituts checks for the interruption even when no one is typing or moving the mouse. If a button was still held when access ended, the receiving computer explains how to finish releasing it locally.
- **Control recovery.** The main window can request control back before the workspace receives device status. It shows when a retry is in progress, explains a failed retry and keeps the return shortcut visible while a request is pending.
- **Text input.** Finishing a word with an input method keeps the file name, device name or address editable. Enter confirms a new file name on a separate press. Holding Escape no longer clears a new search or dismisses a new pairing request.
- **Window resizing.** Keyboard focus stays in navigation when the menu switches to a compact list. When the last file offer expires, focus returns to the list if you were on its shortcut. The **System permissions** tab stays open while you review newly granted access.
- **Keyboard navigation.** Holding Enter launches each button action once, even if focus moves to another button. Closing device details keeps them closed. The folder picker and permission prompts stay closed until you ask again.
- **Diagnostics.** Copying diagnostics and opening the log folder keep keyboard focus in place. Each action waits for its own reply. A late reply can no longer overwrite the result of a newer request.
- **Simultaneous pairing.** If both computers select Pair, updated versions show the same request first. Switching codes no longer declines the other request. Check all six digits and the device name on both screens before confirming.
- **Broadcast.** Cancel is available as soon as you start. Tetituts waits for the previous broadcast to end before allowing a new one. After five seconds without confirmation, it checks the status once and lets you try stopping again.
- **Pairing feedback.** After a reload, you can review requests from both computers one at a time. Use **Reload pairing code** if the code is missing, or **Reload request** in the dialog if the access details haven’t appeared. Neither action extends the timer. If a connection stalls before the code appears, Tetituts checks its status once. Use **Check pairing status** to check again. An earlier timeout stays separate from the current comparison. Pairing again with the same permissions no longer leaves the next step waiting for a change. Holding Enter on Pair sends just one request.
- **Pairing again.** If saved permissions change while the comparison is open, the dialog updates the choices and asks you to review them again. If they change before the computer receives your approval, the request stops so an old selection cannot restore access.
- **Device settings.** When you undo a change while the first save is pending, Tetituts keeps your latest choice and checks the result. An update from a different computer can no longer hide an unresolved change. **Check again** reads the saved settings without submitting a change. A stale permission list can no longer restore revoked control when you change clipboard access.
- **Computer access.** **Forget computer** waits for the computer to disappear from the paired list before confirming removal. If removal fails, you can see which computer might still have access and disconnect it. Reconnecting and disconnecting also wait for an updated connection status. Storage failures explain where to check. After a successful recheck, keyboard focus follows the device list.
- **Keyboard navigation.** After you check pairing status on Home, focus returns to a visible heading unless you have already moved to another control.
- **Settings recovery.** Choose **Reload settings** if the panel fails to load. If a change can’t be confirmed in time, its row says so. **Check again** reads the saved value without sending the change again, and other settings stay available.
- **Incoming connections.** **Retry listening** checks that the port is still the one you reviewed. A Bluetooth retry leaves the current network port alone. Neither action turns incoming connections back on after you disable them.
- **Check connection.** A paired computer is identified only after all four checks succeed in order. You can retry a failed check where you entered the address. A late result cannot replace the latest one. Unknown errors keep internal details private.
- **Arrange displays.** Use **Check again** if a preview is interrupted or returns an invalid route. Crossing marks follow the detected screen edge. After a brief reconnection, a late reply can no longer restore routes to an offline computer or re-enable Apply. If the save reply is missing or incomplete, Tetituts checks the saved layout. You can check again or keep editing. It keeps your draft and undo history if the save cannot be confirmed or if the layout, screen size, display scale or primary monitor changes during the save. Holding Enter no longer discards the draft when another computer changes the layout. Replacing the saved layout takes two distinct actions. If the scale or primary display changes during **Reload latest layout**, the draft stays open. When the original displays return after a failed check, you can apply your draft without reloading.
- **Linux displays.** Separate displays with long or repeated names stay distinct. A change in the order reported by the system preserves their identities when their positions stay the same. Mirrored screens share a single position.
- **File offer expiry.** A confirmation can arrive late even when someone selected Accept. The sender now sees what to check before sending again.
- **Sending files.** If the initial offer takes longer than five seconds, use **Check transfers** to look for progress. **Clear selection** releases the file picker. It cannot cancel a transfer that has already started.
- **Keyboard hints.** Moving focus to a control in a small window now lets the hint appear after the view scrolls. Hints stay in the main reading area and close when their controls become hidden or unavailable.
- **Folders with many small files.** Updated computers confirm progress in batches while the receiving disk catches up. Linux can save several small files together, checking each file before confirming the batch. The sender still waits for the final result. Older versions use the original protocol.
- **Accepting large transfers.** Updated computers show when the receiving computer is preparing the destination folder. Accepting near the end of the countdown gives the folder time to get ready. Cancel works during setup, including batches of empty files. A reconnect can recover a previous result only if that transfer reached the data phase.
- **Taking back control.** The shortcut at the top of the window uses the key names for the active desktop, even if the embedded browser reports a different platform.
- **File offers.** Both computers now distinguish declining a file offer, letting it expire and canceling an active transfer. A late click cannot start a transfer after the offer expires. A repeated request for the same offer gets the original decision.
- **Saving received files.** After verification, the receiving computer shows the number of items processed. Large batches get more time while the disk is making progress. Both computers distinguish a timeout from a manual cancellation and remind you to check the receiving folder before trying again.
- **Reconnecting.** If the other computer connects while Tetituts is trying a saved address, Tetituts stops trying the remaining addresses. A late fallback could previously interrupt control just after you crossed the screen edge.
- **Screen readers and voice control.** Panel headings follow a consistent order even in narrow windows. The return shortcut and display cards announce the keys, monitor number and status in the order shown. Display movement instructions are separate from each card’s name. Voice commands can use the visible buttons for pending transfers, locating saved files, cycling notifications and removing missing displays.
- **Returning control.** On Wayland receivers, use the shortcut with the Tetituts window active. If another app has the shortcut, use **Take back control** at the top of the window. If device status fails to load, **Return control here** can still request recovery.
- **Keyboard and mouse.** X11 recognizes F13 through F24 and international keys. X11 and Wayland forward both side buttons separately from scrolling. Windows distinguishes Pause and Ctrl+Pause from Num Lock. The Mac key map includes five JIS keys. Holding a lock or input-mode key no longer generates repeated presses on Windows or macOS.
- **File dragging.** Drop files onto a recipient in Sharing to select that computer for review. Sending still needs confirmation. Device selection follows the pointer at different zoom levels. Releasing a received copy over Tetituts preserves the outgoing draft. On Linux you can drag again immediately after a copy or cancellation. Cross-screen transfers release the selected folder if file preparation fails or is cancelled.
- **Profile recovery.** Tetituts keeps earlier backups when it encounters another damaged file. Recovery notices open the affected settings, devices or screen layout. Unreadable settings leave clipboard sharing paused, incoming connections off and diagnostics off until you review them.
- **Linux sign-in.** Tetituts retries a timed-out read from the login keyring once, including when checking whether a new identity was saved. A missing entry or a denied request stops the retry. Tetituts never repeats a timed-out write.
- **Profiles and updates.** Reopening works with long configuration paths. Windows and Linux AppImage use the active profile’s automatic update preference. Debian installations ignore the path of an AppImage that launched them.
- **Launch at sign-in.** Moved apps can refresh their launcher. Custom entries are preserved. Open **Review sign-in** to see a conflict and retry the saved preference without losing other edits.
- **Accessible feedback.** Screen readers can read startup errors and field validation messages in WebKitGTK. Pairing, transfers and connection checks use the same text announcements.
- **Release assets.** Production packages exclude the JavaScript test transport and fixture data as well as the native test commands.
- **Test package identities.** Current `Tetituts-QA` packages use a separate installation name, executable, login item and credential service. Regular installations keep their existing identities. If an earlier test profile has pairings but lacks its own credential, [use a new test profile](docs/troubleshooting.md#change-builds-or-recover-from-an-upgrade).
- **Clipboard privacy.** Connecting, granting access or resuming sharing keeps previous copies local. Copy again or use **Send clipboard**. Locking the screen or sleeping pauses sharing. Linux also pauses when another session becomes active or the login service disconnects.
- **Clipboard status.** Home and Sharing hide the previous status and block manual sends while a pause or resume request is unconfirmed. Tooltips and screen readers now report the same status. If a check finishes before the command, Tetituts checks again when the reply arrives. A saved device name or other unrelated change no longer counts as confirmation. A temporary pause while the screen is locked keeps any outstanding change pending. After unlock, Tetituts checks the status again.
- **Linux file selection.** The send and receive dialogs can use the desktop’s GTK picker on systems without a file portal or Zenity. Canceling leaves the current selection intact.
- **Opening and restarting.** Startup failures show recovery steps for the affected profile or credential store. Restart prompts wait for settings, screen arrangements and file selections.
- **Simultaneous input and transfer.** The connection services pending input and timers during sustained incoming traffic.
- **File transfers** retry a briefly refused data connection once before sending the offer. A successful retry keeps the original approval and control session.
- **Interrupted transfers.** Both computers can report a full destination or a changed source file when each connection supports the extra detail. If space runs out while saving the last files, the receiver can locate the saved items and search for the ones still missing.
- **Input and clipboard access** updates on a live connection when both computers support it. A computer that loses input access leaves Broadcast without stopping other members. File transfers continue during input or clipboard permission changes.
- **Control recovery** allows another capture attempt after a failure. Wayland access can be requested again after a portal session closes. Canceling a request releases its background tasks.
- **Broadcast, file sends and manual clipboard sharing** check the selected connection again before starting. A new connection or a changed display can require a fresh review.
- **File names** use full Unicode NFC normalization for transfer. The original files stay unchanged.
- **Cursor recovery on Windows** can restore the system pointer after the controlling process stops unexpectedly. If the recovery process cannot start, the pointer remains visible. Opening a second profile leaves an active controller alone.
- **Closing on X11.** Tetituts uses the platform adapter for input. An extra listener in the windowing library could crash on exit while keys were still arriving.
- **X11** releases the keyboard and mouse when the screen saver starts. Returning control leaves the screen asleep. After you wake the display, cross the edge again to resume.
- **Local network connections** get up to 1.5 seconds for discovery on startup when only a Tailscale address is available. After the network returns, Tetituts checks for nearby computers sooner. Reconnecting gives discovery up to 2.5 seconds before trying Bluetooth or Tailscale. It can use a known LAN address immediately. Network settings distinguish a connection timeout from an expired pairing code.
- **Clipboard text** shared directly between two computers no longer gets sent a second time when the pointer crosses screens. The two computers also resolve simultaneous copies consistently.
- **Canceling a cross-screen drag** discards the pending folder selection for that gesture, including a late answer from the file manager. A later gesture stays active.
- **Wayland** shows one permission prompt at a time, reports each direction separately and lets you retry a stopped session. Edge crossing works with newer GNOME capability flags and Plasma signals that omit an edge ID. A stalled input stream releases the pointer. Scrolling preserves fractional steps on both axes. If the permission service stops, held keys are released and the session can be authorized again.
- **Bluetooth** handles different packet sizes in each direction and limits queued file and clipboard data so typing can continue during transfers. Linux detects when an adapter powers down, disappears or loses the BlueZ service. Network settings offer separate retries for search and incoming connections.
- **Diagnostics** displays its information icon in both themes.
- **Connection status.** Broadcast, Sharing and the pairing guide show when a connection is in progress. The previous connection’s monitors and receiving folder stay hidden until the other computer is ready. File selections survive reconnection and require a fresh destination review.
- **Compact windows** keep clipboard directions, permission review and **Choose files** visible during a remote session with an older computer.
- **Shared pointer** can cross straight back from the entry pixel with a deliberate outward push.
- **Screen edges** recover from a missed key or mouse button release once the system confirms that nothing is held.
- **Screen edges on macOS** no longer stay blocked by a key that macOS still lists as pressed after its release was lost. A key counts as held only while it shows recent key activity, and a modifier only while its flag is set.
- **Switching controllers** refreshes the connection immediately so the next permissions check no longer interrupts newly acquired focus.
- **Device switching** now reports that the destination is offline when its connection drops before control is granted. Previously the pointer returned to this computer without a message.
- **Pairing again** respects newer permission changes, forgotten devices and controller settings, even when the final reply arrives late. Removing file access clears the device’s quick transfer options for that direction.
- **Pairing guidance** keeps the current code active after admission closes, follows the screen holding the shared pointer and shows Mac input permissions for the selected role.
- **Pairing confirmation** restores the code and your choices if you close the waiting dialog and the app then fails to submit your confirmation.
- **Pairing** gives the receiver up to two minutes to review a request on current builds. Repeat pairing shows requested features alongside saved permissions. Shared pointer setup now leads to the relevant setting on compatible computers.
- **Device control** now clears pending requests on screen lock and after the last shared controller leaves. Stop Broadcast stays available when the toolbar offers Take back control.
- **Devices** keeps controls in place during transfer progress and saves rapid permission and connection option changes in order. A failed change restores the last saved selection.
- **Pairing and startup** now handle delayed responses more reliably. Devices and Network share pending pairing window actions. A stalled startup or connection check offers a retry, and incomplete checks no longer report success.

## [0.1.33-alpha] — 2026-12-15

### Changed
- Updated the desktop file dialog plugin to 2.9.0 and `futures-lite` to 2.7.0. Refreshed the desktop and native adapter lockfiles in [#25](https://github.com/rutofui/Tetituts/pull/25).
- Added the download source to bug reports so maintainers can identify the exact build.

### Distribution
- Published a [public GitHub Packages mirror](https://github.com/users/rutofui/packages/container/package/tetituts) for desktop pre-releases, starting with `v0.1.32-alpha`. Each version contains the four installers and their SHA-256 checksums. [Download with ORAS](desktop/packaging/README.md#desktop-pre-release-mirror).
- Added digest checks before publishing to GHCR and a byte comparison after pulling the artifact back. Automatic updates remain disabled for test packages.

## [0.1.32-alpha] — 2026-12-14

First public GitHub Pre-release containing unsigned test installers for macOS (universal DMG), Windows x64 (NSIS setup EXE), and experimental Linux x64 (AppImage and Debian package).

### Added
- **Adaptive display layout profiles:** Automatically remember and restore separate screen arrangements when monitor combinations change (e.g., laptop-only vs. external or extended displays), stored locally with bounded history.
- **Clipboard mesh:** Share clipboard text directly across paired devices without requiring a classic controller/hub role, with per-device read/write permissions and private recipient scoping.
- **Opt-in shared pointer mode:** Single visible cursor shared across paired macOS and Windows computers, allowing any paired mouse/trackpad to move it and keyboards to type where the pointer rests.
- **Experimental adapters (opt-in in Settings):**
  - Bluetooth LE transport across macOS, Windows, and Linux (BlueZ).
  - Drag-and-drop file transfer onto devices and local copy gestures from Sharing.
  - Linux Wayland backend with portal integration and headless Sway CI checks.
- **Desktop workspace & accessibility rework:** Unified Workspace, Devices, Arrange displays, Sharing, Broadcast, Connections, System permissions, and Settings panels with keyboard navigation, zoom support, and light/dark themes.
- **Hardened release & updater pipeline:** Protected `desktop-production` workflow with separated compile/sign/verify stages, guarded Windows NSIS runtime handoff with offline repair, and Linux `.deb`/AppImage boot checks in CI.
- **Brand Guide 3.2 & English localization:** Complete English UI and repository documentation, refreshed icons and brand assets, and Windows x64 NSIS installer.
- **Repository & community infrastructure:** Added `CODE_OF_CONDUCT.md`, `CHANGELOG.md`, pull request template, labeled GitHub issue forms, Discussions links, and a 1280×640 brand social preview.

### Fixed
- Enforce transfer manifest structural and depth limits before opening source files on Unix and Windows (`src/transfer_manifest.rs`).
- Wait for initial desktop state hydration in the macOS WebKit UI check (`desktop/ui-tests/webkit.swift`) to avoid startup race failures.
- Allow deprecated `rustls::crypto::ring::default_provider` in `src/transport/verify.rs` (contract D-07 pins `ring`) for compatibility with `rustls` 0.23.48.
- Updated `platform/linux` (logind absence and Xvfb `Observe`-mode capture tests) and `platform/macos` (`system_session` initial-state check) tests to match hardened session and input-filtering behavior.

### Security & Maintenance
- Pinned file offers to reviewed transfer routes and validated incoming manifests across direct and relayed paths.
- Added exclusive profile and package locks to protect configuration and update transactions across restarts.
- Added Windows reparse-point rejection and file identity pinning for transfer sources.
- Updated pinned GitHub Actions (`actions/checkout` v7.0.1, `actions/setup-node` v7.2.0, `dtolnay/rust-toolchain`) and grouped Dependabot updates in `.github/dependabot.yml`.
- Applied patch dependency updates (`rustls` 0.23.48, `serde` 1.0.230, `mdns-sd` 0.22.1, `rcgen` 0.14.12).

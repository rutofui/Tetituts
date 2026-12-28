# Tetituts capability matrix

WS-80 reconciled this matrix with the final evidence for each combination of operating system, role, feature, and route. All rows have the gate status `pending-validation` because the physical release gates are pending. Code status records the evidence available for the implementation. A support claim requires the relevant gates to pass. [Physical release gates](gerbang/README.md)

The UI reads `desktop/support-matrix.json` to label unverified features (L-17). Table A is generated from that file. Update both in the same commit. [Regenerating Table A](#regenerating-table-a)

## Status values

| Status | Meaning |
|---|---|
| `verified-locally` | An L-series test passed on one Mac. Cross-platform testing on physical devices requires separate evidence. |
| `app-compiled` | The desktop app was built for that target in CI, a VM, Docker, or through cross-compilation with additional tools. |
| `adapter-compiled` | The evidence includes compilation of the platform adapter. |
| `not-compiled` | Code exists and has yet to be built for the target. |
| `not-implemented` | No implementation exists. |
| `pending-validation` | The relevant GF gate has yet to pass. This is recorded in the separate Gate status column. |

Gate items on the results sheet accept `passed`, `failed`, `blocked-on-manual-step (H-n)`, `deferred (Q-n)`, or `not-implemented`. A test that skips itself cannot pass.

## Status column formats

The conductor's decision in Fix 1 defines two status columns for each row in Table A and Table B.

| Column | Allowed values | Who records it |
|---|---|---|
| **Code status** | `verified-locally`, `app-compiled`, `adapter-compiled`, `not-compiled`, `not-implemented`, or `—` for a row pending reconciliation | WS-80, with commands and output in Evidence |
| **Gate status** | `pending-validation` or `validation-passed <ID> <YYYY-MM-DD>` | The gate tester, after the relevant gates pass |

- In `validation-passed`, use the IDs listed in the Required gates column and the date of the last passing gate. Examples are `validation-passed GF-MAC2+GF-LAN 2027-01-15` and `validation-passed GF-LAN 2027-01-20`.
- For a pass, update Gate status and add each required gate's results sheet path to Evidence. Retain the last Code status established by WS-80. An empty or `not-implemented` Code status prevents a pass.
- For a failure, retain `pending-validation` and record “GF-xx failed <date>” and the results sheet in Evidence. The two columns accept only the values in the table.
- Claim support only for rows with a `validation-passed` Gate status.
- Under decision M-6, implemented in WS-80, entries in `desktop/support-matrix.json` use separate `code_status` and `gate_status` fields. [The desktop support module](../desktop/src/support.rs) derives the existing IPC field `AppState.support[].status` from both. A Code status of `not-implemented` maps to `not-implemented`. A validated pass naming both required gates and their evidence maps to `passed`. The `adapter-compiled` and `not-compiled` statuses display “No verified build for this operating system.” Otherwise, `pending-validation` displays “Hardware checks pending” with an explanation that physical verification is outstanding. A desktop build without the Cargo feature `ble` reports `not-in-build` for BLE route cells only, displays “Unavailable in this build,” and disables the Bluetooth switch. A reduced Linux build without `wayland` also marks Wayland input, broadcast and clipboard cells `not-in-build` on each route. File transfer and the drop zone remain available on included routes. These build-specific statuses are absent from the matrix JSON.

## Rules

1. Cite evidence for every Code status other than `—` and `not-implemented`, and for each `validation-passed`.
2. WS-80 establishes Code status during reconciliation. The gate tester sets Gate status after the required gates pass.
3. A grid cell requires a passing functional gate and route gate. Apply the following criteria.
   - **a. Functional gate.** Use GF-MAC2 for `macos`, GF-WIN for `windows`, GF-X11 for `linux` (X11 session), and GF-WL for `linux_wayland`. For `drag_native`, use GF-DRAG and rule 3e. Every step listed for the cell under “Matrix cells covered” must pass the corresponding measurable pass criterion in the runbook.
   - **b. Route gate.**
     - `lan` requires a GF-LAN pass. At least one device running the cell's operating system must pass GF-LAN.1–.5 as device 1 or 2. The matrix values are `macos`, `windows`, `linux` for an X11 session, and `linux_wayland` for the tested Wayland session. Devices used only for GF-LAN.9 do not count. The OS functional gate verifies the feature on LAN and records `Route: lan` in its results sheet.
     - `tailscale` requires a GF-TS pass with the cell's operating system participating and a passing retest of the feature in GF-TS.8.
     - `ble` requires a GF-BLE pass with the cell's operating system participating, a passing retest of the feature in GF-BLE.10, and evidence from GF-BLE Step 0 that the OS BLE adapter under `platform/ble` was selected.
   - **c. Broadcast.** A `<os>/controller/broadcast/<route>` cell requires a test in which that OS controls at least two targets, and only the selected targets receive input. Mark the step `not-implemented` and leave the cell pending if the third device is unavailable.
   - **d. Wayland.** A `linux_wayland/…` cell requires passing results on both GNOME and KDE (X-WL-GNOME and X-WL-KDE) for every relevant step.
   - **e. Native drag and drop.** GF-DRAG defines the same rule under “Matrix cells covered.” For each OS, count every row in the GF-DRAG direction table that lists that OS as source or target, including unimplemented or unscheduled directions. There are five directions each for `macos`, `windows`, and `linux`. The cell `<os>/both/drag_native/lan` requires a pass in each direction on a GF-DRAG results sheet marked `Route: lan` and a GF-LAN pass with the OS participating. List each direction that did not pass, including any `not-implemented` result or failure due to an OS limitation, in Evidence and leave the cell pending. `X-DRAG-*` and the standard GF-DRAG results sheets cover LAN. Tailscale and BLE require their own GF-DRAG results sheets and the same pass criteria on their routes. The building plan excludes item 8 for Wayland, so `linux_wayland/both/drag_native/*` cannot advance.
4. A limitation cannot advance a cell. Record compositor, OS, file manager, IME, UIPI, and similar limitations as `failed` steps with a “limit:” note in the results sheet. Include the limitation in Evidence and keep the row at `pending-validation`. Classify a limitation as P1 only if it leaves the application in a bad state. Items that specifically test handling of a limitation can pass the measured criterion. For example, `X-WIN-UIPI` verifies that a UIPI rejection is reported and leaves no stuck keys. `X-WL-CLIPCAPS` verifies that reported capabilities match what was proven. Record the limitation in Evidence and claim support only for the verified behavior.
5. Physical gates must pass independently of evidence from one Mac. Use `failed` on gate item results sheets. In Tables A and B, retain `pending-validation` and write “GF-xx failed <date>” and the results sheet in Evidence. A partially passing gate does not establish support.
6. Table B uses fixed IDs from the WS-78 convention. Adding an ID requires approval. The conductor approved `X-MULTI-3` in Fix 1 on 2026-11-30 and `X-PERF-WIFI-TS` in Fix 2 on 2026-11-30.

## Windows x64 build evidence

On December 1, 2026, the desktop release build for `x86_64-pc-windows-msvc` produced `tetituts-desktop.exe` and the NSIS installer `Tetituts_0.1.1_x64-setup.exe`. The Tauri command from `desktop` was `tauri build --bundles nsis -- --locked`. This build included LAN and Tailscale routes. On Windows, `cargo test --locked --manifest-path platform/windows/Cargo.toml` passed 95 adapter tests. Computer-to-computer verification for each route follows the gates in Table A.

On Windows 11 Pro x64 (build 26300), after uninstalling version 0.1.0, the 0.1.1 installer registered the app and Start menu shortcut. The installed app displayed the computer name from the backend in Devices. Launching the app from the Start menu also worked with the default user profile.

## Shared pointer mode

The shared pointer (`Settings.shared_pointer`, “Shared pointer” in Settings) is opt-in and off by default. The dedicated physical gate tracks claims here by direction and actual route. [Shared pointer worksheet](gerbang/GF-POINTER.md) [Contract additions](kontrak/perubahan-g0b.md#shared-pointer-additive)

| OS | Code status | Evidence and what is unverified |
|---|---|---|
| macOS | Implemented | Unit tests, and integration tests with two and three engines on loopback (`tests/engine_shared.rs`), passed on one Mac. Hiding the cursor from a background process was probed on one Mac only. No run with two physical computers has taken place. |
| Windows | Implemented | At `7a8c52e`, the native Windows x64 CI job passed the adapter, desktop and core test commands. Physical cursor restoration, hand-off and emergency return await GF-POINTER. [Windows CI results](https://github.com/rutofui/Tetituts/actions/runs/47926782552) |
| Linux (X11 and Wayland) | Not supported | The device never advertises `Caps::SHARED_POINTER` and the setting changes nothing. Settings disables the toggle and recommends **Mouse & keyboard** on Linux. |

Unverified on physical devices for every OS: cursor hiding and restoring, edge hand-off between real displays (mixed DPI and Retina), sleep, lock, and wake, cable or Wi-Fi loss, and behavior over Tailscale and BLE routes.

| Follower → holder | LAN | Tailscale direct / relay | BLE |
|---|---|---|---|
| macOS → Windows x64 | pending-validation | pending-validation / pending-validation | pending-validation |
| Windows x64 → macOS | pending-validation | pending-validation / pending-validation | pending-validation |

For each passing direction and route, link the GF-POINTER sheet and the applicable route sheet. A two-device pass alone leaves three-device behavior pending.

### Known limits

- **Pair every device with every other.** A device follows the pointer only to a device it is paired with, with **Shared pointer** on at both ends and control allowed in both directions. In a hub layout (A–B and B–C paired, A–C not), a device that cannot reach the current holder keeps its own cursor and local input.
- **Local and remote mouse on the holder at the same time.** The holder's own mouse and a follower's mouse both move the one pointer. Simultaneous movement adds up, and a drag started on one mouse can be disturbed by the other.
- **Keys and gestures that do not cross.** The list below comes from reading the code. None of it has been confirmed on physical devices.
  - **Secure Input on a Mac** (a focused password field, some terminals). That Mac cannot capture its keyboard, so typing stays on it. The pointer cannot leave it across an edge, and as a follower it stops following, shows its cursor, and retries quietly until Secure Input ends.
  - **Ctrl+Alt+Del** always acts on the PC whose keyboard is pressed. Windows neither lets a follower capture it nor lets a holder receive it.
  - **Win+L** cannot be injected on a holder. On a Windows follower it probably still locks that PC, which then returns to local input.
  - **Media, volume, and brightness keys.** On a Mac they always act on that Mac. On a Windows follower the browser, volume, media, and launch keys act on that PC.
  - **Mission Control, Launchpad, and other Mac keys without a HID usage** act on the Mac whose keyboard is pressed.
  - **Caps Lock on a Mac follower** only toggles Caps Lock on that Mac. The holder uses its own lock state.
  - **Fn/Globe** is not forwarded. Fn+arrow (Home, End, Page Up, Page Down) and Fn+F-keys do cross, because the keyboard translates them first. A bare Globe press (emoji picker, input source) acts on that Mac.
  - **Trackpad gestures** (swipe between spaces, pinch, Mission Control) act locally. Only motion, buttons, and scroll cross.
  - **Cmd+Tab and Cmd+Space from a Mac follower** are forwarded only when the HID-level event tap is granted. With the session-tap fallback the local Dock or Spotlight may take them first.
  - **App-switch shortcuts differ per OS.** A physical Cmd+Tab arrives on Windows as Win+Tab, and Alt+Tab arrives on a Mac as Option+Tab. On macOS, **Swap Ctrl and Cmd** exchanges those two modifiers. On Windows, the same option is **Swap Ctrl and Win**. Alt and Option keep their physical mapping.
  - **Unmapped input on a Windows follower.** Windows Unicode packets and unmapped IME events have no physical position to forward. The adapter distinguishes Pause and Ctrl+Pause from Num Lock and recognizes physical keys on supported international layouts. The receiving computer’s keyboard layout and input method determine the resulting text.
  - **An elevated window in the foreground on Windows.** The keyboard hook sees nothing there, so a Windows follower stays local and retries until another window is in front.
- **A stale modifier can reach a pass-through key.** A key that acts locally on a Mac follower (for example Mission Control or Caps Lock) can carry a modifier that is held and forwarded at that moment.
- **A Mac without the Input Monitoring permission is not a shared device.** It cannot follow, and a pointer handed to it could not be pushed back out, so it stops advertising the mode until the permission is granted. The other devices then treat it as a classic device. If capture stops for another reason, the pointer can still be pulled back with the return shortcut or **Bring pointer here**.
- **A holder that cannot inject input** (for example a Mac without the Accessibility permission) ends each follow at the first input. Followers show their cursor again and retry with a growing delay, and the holder shows a notice.
- **The first unlock event must arrive.** A device rejoins after both its lock and its sleep have ended. If the OS never reports the unlock, the device keeps its own cursor and local input until Tetituts restarts.
- **Two followers holding the same key.** The holder tracks each input session independently. If two followers hold the same key or button, it releases after the last one lets go or its lease ends. Confirm this with physical keyboards in GF-POINTER.
- **Restoring the Windows cursor.** The desktop launches a recovery process when capture starts. It keeps the local cursor visible if the helper cannot start. An interrupted change carries a session marker. The helper requests a reload after an unexpected exit, or the next desktop launch can recover the change if both processes stopped. A Windows subprocess test used a separate marker and a simulated reload. Real cursor visibility still requires GF-WIN.2.
- **The cursor may stay visible on a Mac.** If macOS refuses to hide the cursor for a background app, a following Mac shows a frozen cursor instead of none. Input still goes to the holder.

## Desktop builds and simulated devices

The default desktop build includes the Bluetooth adapter for each OS and both Linux backends. Bluetooth, drag and drop, and Wayland are off until someone turns them on in **Settings → Advanced**. When a reduced build omits Wayland, the file transfer and drop zone stay available. A Linux session with no input permission can still exchange files.

| Target | Build and test evidence | Remaining checks |
|---|---|---|
| Windows x64 | The default app built with Rust 1.99.1. WebView2 exercised device selection, cancellation and feature settings with simulated IPC. Windows Shell tests verified the exact Unicode file or directory in the native copy data object. An engine transfer of 1 GiB passed SHA-256 verification. | Physical radio roles, interactive Explorer drops and separate physical devices. |
| Linux x64 | Ubuntu 24.04 and 26.04 under WSL. WebKitGTK exercised device selection, cancellation and navigation at 200% on X11 and Wayland. Xvfb, Thunar and headless Sway exercised drag, copy, cancellation and display changes. Private D-Bus services covered BlueZ discovery, GATT reads and writes, portal sessions and permission revocation. A 1 GiB transfer passed SHA-256 verification. See the Wayland results below. | Physical radios, monitors, keyboards, pointing devices, file managers and independent desktop sessions. |
| macOS | Earlier native app builds included Bluetooth. The current Rust desktop code and adapters were checked for `aarch64-apple-darwin` and `x86_64-apple-darwin` without compiling the native Finder and notification helpers. | Build and launch the current app on a Mac with CoreBluetooth and Finder. |

Two separately compiled engines on Windows and Linux paired, exchanged keyboard events and Unicode clipboard text, and transferred a nested directory in both directions. Each OS took the controller role over TCP and over a simulated BLE pipe with a 185-byte MTU. Both paths used loopback and isolated input and clipboard adapters. The file checks covered exact bytes, an empty file, Unicode paths and source preservation.

A further Windows and Linux test used separate native engines with loopback sockets connected through private process pipes. Each OS acted as controller. While control was active, an edit on the sender after the offer reached the recipient produced `source_changed` on both computers. In each direction a new folder transfer then succeeded. Both originals and the received contents were checked, including NFC names, empty files and binary data. Another 100 keystrokes and five button presses reached the target in order, including their releases.

### Control and transfer regression checks on December 28, 2026

The Windows x64 [mixed traffic test](../tests/engine_shared/traffic.rs) ran two engines over loopback. They completed 240 shared pointer handoffs while exchanging 240 files of 1 MiB each and 240 clipboard copies. The test checked file contents, clipboard contents, keyboard input order and session continuity. For the 160 returns by shortcut or command with Shift and a mouse button held, the longest wait for both releases and local cursor visibility was 128.14 ms. This run used simulated input and immediate edge crossing. A [separate test](../tests/engine_shared.rs) exercised the default sustained push. The timing applies only to this run.

The [folder drag tests](../tests/engine_sharing.rs) exercised both Windows and macOS roles with simulated file managers. A new drag cancelled the previous preview, and a late reply from the first folder could not complete the replacement. Physical checks for the reverse direction and display scaling remain open in the [Explorer and Finder test record](rencana-transfer-lintas-layar.md#implementation-and-test-coverage).

On Ubuntu under WSL, the Wayland capture tests exercised duplicate and expired activation signals, private portal sessions and recovery. A separate headless Sway session exercised monitor changes and clipboard sharing. The Bluetooth tests used a private BlueZ service on Linux and simulated subscription changes on Windows. The physical gates below remain pending.

### Screen saver on X11

On private Xvfb displays, the packaged applications released control when the X11 screen saver started. The saver stayed on until the test explicitly woke the display. Activating it with Ctrl and the primary button held released both on the target. Waking the display kept control local. Crossing again delivered a new key press and release exactly once. A separate adapter test checked that another client could grab both input devices during the saver. A second run waited for Xvfb’s default 600-second idle timeout. The saver activated without an explicit request, stayed on after control returned and required fresh local input to wake. Desktop lock and unlock still require physical checks under [GF-X11](gerbang/GF-X11.md).

A private StatusNotifier host exercised the Linux tray menu on both package formats. Closing and reopening, pausing and resuming clipboard sharing, opening pairing, copying diagnostics and quitting worked. With the tray host disabled, closing exited cleanly. An X11 receiver with the return shortcut held by another application recovered through **Take back control**. After the conflict ended, the next session accepted the receiver shortcut.

### Wayland in isolated desktop sessions

A Wayland instance paired with an X11 instance over private loopback. The tests used the native desktop portals, libei and WebKitGTK, plus synthetic input, a simulated login service and virtual displays. The standalone Mutter sessions used a Shell version fixture matching the installed compositor. These runs measure the software path. Physical testing remains open under [GF-WL](gerbang/GF-WL.md).

The receiving keyboard was tested separately from the controller shortcut. With the Tetituts window focused, Mutter 46.2, Mutter 50.1 and KWin 6.6.7 accepted Ctrl+Alt+Shift+Esc and ignored a partial chord. Both Mutter versions sent only the release of Escape for that combination. After changing the shortcut to Ctrl+Shift+F8, the default combination no longer took back control and the new one worked. These tests used an independent virtual keyboard on the private compositor. A global shortcut on the Wayland receiver is outside this result.

| Desktop | Local result |
|---|---|
| GNOME, Mutter 46.2 and 50.1 | Both control directions worked. Confirming the two prompts in sequence, declining and later requesting remote input, crossing back through an edge, emergency release and resuming after a simulated lock worked. On 46.2, unused crossings were released locally during suspension. |
| KDE Plasma, KWin 6.6.7 | Both control directions worked, including edge activation without a reported barrier ID, repeated crossings, permission recovery and release on lock. |
| KDE Plasma, KWin 5.27 | The installed remote desktop backend lacked `ConnectToEIS`. The app reported that receiving input was unavailable and kept file sharing available. |

Both modern desktop families released F8 when the portal broker stopped. They accepted a fresh F7 after the user granted access again. A current Wayland build also recovered with an older X11 peer. In a three-computer test on Mutter 46.2, the user placed one X11 computer on each side, undid and reapplied the change, and crossed six times. Taking one destination offline kept its edge local and left the other edge usable.

On Mutter 46.2, Mutter 50.1 and KWin 6.6.7 the same input test ran in both directions. Each run delivered 200 letters in order, 25 additional keys and both side buttons. It checked both scroll axes, eight quarter steps, emergency return and release on lock.

Both modern desktop families exchanged Unicode clipboard text in both directions. Copies made during a simulated lock stayed private after unlock. A fresh copy resumed sharing.

### Isolated network and Bluetooth sessions

The following tests used separate Linux desktop processes, Xvfb displays, synthetic input, private credential stores and isolated network namespaces. All file comparisons used the received contents. There was no public network or live tailnet. Times describe this setup only.

- **LAN.** With multicast allowed, peers with the same name stayed distinct. A fourth device hidden by a multicast filter appeared after the filter was removed. Manual connections worked with multicast blocked. Repeated link cuts released held keys and buttons. After a manual disconnect the devices stayed apart.
- **Silent packet loss.** In two packaged X11 sessions, the controller held Ctrl and the primary button while the virtual bridge dropped all packets toward the target, toward the controller, or in both directions. Each case ran ten times on each of two local builds, for 60 interruptions. From the request to drop packets, the longest wait for the target to release both inputs was 756 ms. A fresh F7 reached the local controller within 964 ms in every trial. No old events arrived after the link recovered. Fresh input worked after crossing again, without pairing again.
- **Several targets.** One controller traversed B → C → D → C → B and returned home five times. The intended desktops received all 1,250 letters in order. During Broadcast, the remaining recipients kept receiving input when D lost its link or stopped responding. A Unicode clipboard and a 10 MiB folder tree went from B to C via the controller without staging a file on it.
- **Overlay.** A private IP network, a local name mapping, a Tailscale status fixture and traffic shaping exercised route changes. A 6 MiB file passed on the direct path. The relay path refused 5 MiB plus one byte before the offer and accepted exactly 5 MiB. Changing back restored the fast limit. A 30-minute session with 160 ms of added round-trip delay delivered 1 MiB of text and a 5 MiB file. The repeated-copy run below returned keyboard control locally in 1.20 s when the target stopped responding.
- **Bluetooth.** A private BlueZ service connected the applications’ GATT characteristics over D-Bus. At ATT MTUs of 23 and 247, typing continued during text and file transfers. With no IP route, the devices reconnected after either or both apps restarted. Adapter power cycles and transitions between GATT and LAN released held input. The larger MTU test verified 1 MiB of text and a 5 MiB file. The next byte above the file limit was refused before an offer. The repeated-copy run below delivered all 802 key transitions during the initial GATT transfers. After 30 minutes, freezing the target returned local keyboard input in 1.29 s.

The two 30-minute runs with repeated copies used local build `0.1.33-local.25`. Each test compared another 26 Unicode clipboard values byte for byte (six at 1 MiB and twenty at 16 KiB). Input stayed active throughout. The delayed IP test checked 809 press and release pairs. GATT checked 782 more pairs after the initial 401. Each trial ended by freezing the target for five seconds. The recovery times above measure the first fresh local F7 event. The visible local control indicator followed within 1.69 s and 1.59 s of the freeze respectively. Neither session replayed input after recovery.

### Package and reconnection checks

Version `0.1.33-local.26` produced an unsigned Windows x64 installer, an amd64 Debian package and an amd64 AppImage. The Windows installer payload matched the compiled application apart from the bundle format marker. The Debian payload and the AppImage executable sections were checked against the compiled code. The regular and QA applications rejected `--self-test`. A separate local signing test verified a temporary installer copy without installing an update. None of these checks establishes publisher identity or signing for distribution.

An isolated Ubuntu installation upgraded from `0.1.33-local.25` to `0.1.33-local.26`. The peers reconnected with their original pairing records, timestamps, preferences, receiving folder and asymmetric file permissions. A 38-item transfer preserved all 34 existing files. Two incoming files were renamed, 32 skipped and six saved with matching contents. Removing the package left both test profiles intact. This covers a local Linux upgrade only.

When both directions of the virtual link were blocked during a reconnect, Devices, Broadcast and Sharing all showed the attempt in progress. Broadcast hid the previous monitors and Sharing hid the previous receiving folder. A manual clipboard request made while the link was unavailable stayed local after recovery. Selecting the monitor again enabled Broadcast without starting it. A new, explicit clipboard send delivered the exact Unicode text. The next copy arrived automatically.

### Interrupted file transfers

The following checks used disposable profiles, synthetic documents and private connections. They exercise recovery paths without advancing the physical gates.

- **Simultaneous connections.** In 18 cycles, two controllers dialed each other, including a case where the preferred connection completed last. One control socket remained. Both directions transferred files at the same time over the selected route, with matching contents and no extra reconnect.
- **Disconnection.** A 24 MiB transfer continued from a nonzero offset after a network cut. The receiver retained the same staged file and published one matching copy. Separate tests canceled while offline and changed the source before reconnecting. Neither left an incomplete copy. The next transfer succeeded.
- **Disk space.** A size-limited filesystem rejected an oversized offer and filled up during a second transfer. Both current peers identified the receiving computer as the one out of space. A peer without `TRANSFER_ERRORS` handled the interruption as a generic error and stayed connected. Injected storage and quota errors during an exclusive move preserved previously saved files.
- **Partial results.** The packaged Debian app received a batch of 38 items from the extracted AppImage. The receiver canceled with 34 names in conflict and an unfinished rename. All originals stayed intact. The four new files matched their sources. The unsaved names remained searchable across pages, and Thunar selected the requested saved copy.

### Keyboard input on isolated X11 desktops

Two Linux desktop processes used separate Xvfb displays. The test compared text typed directly into a GTK entry on the receiving display with the same physical key positions sent across the connection. Each of the following runs also matched 200 seeded letters and a sequence of shifted and unshifted symbol keys including the ISO key.

- US → German, German → US, US → French, French → German, French → US, German → US International and US → US.
- German AltGr produced `@`, `€` and `|`. The following unmodified key was plain `e`. German and US International dead keys composed accented letters.
- Switching **Swap Ctrl and Super** in WebKitGTK remapped both left and right modifiers on the existing connection. A held Ctrl kept its mapping through the release of the chord. The next press used the new setting.
- A separate German → US test with IBus Hangul on the receiving desktop matched three samples including `안녕하세요`. This covers composition and commit in a GTK field. Other input methods, platforms and physical keyboards remain open under [GF-KEY](gerbang/GF-KEY.md).

See [the test commands](../CONTRIBUTING.md) and [the physical gates](gerbang/README.md). Build evidence never sets a gate to passed.

## Table A. Grid cells (96)

The Cell column gives `os/role/feature/route`. The order matches `desktop/support-matrix.json`, and Code status and Gate status correspond to `code_status` and `gate_status`. The generator derives Evidence and Required gates from each cell. [Regenerating Table A](#regenerating-table-a)

The historical L-10 run on macOS qualifies for `verified-locally`. Ordinary desktop builds now include Bluetooth and the Linux build includes Wayland. The `drop_zone` rows cover device selection, review, transfer and a separate local copy gesture. The `drag_native` rows reserve the stronger GF-DRAG requirement of one continuous drag from a source file manager into a remote folder.

| Cell | Code status | Gate status | Evidence | Required gates |
|---|---|---|---|---|
| `macos/controller/capture/lan` | `app-compiled` | `pending-validation` | The WS-80 V2 ad hoc bundle was built (executable SHA-256 `e404f3b5…`, `docs/laporan-akhir.md`). The 26/0/0 UI self-test used the older WS-60 build. The actual feature path on this Mac still awaits physical verification. L-05 and L-06 await manual steps H-1a, H-1b, and H-3. | GF-MAC2 + GF-LAN |
| `macos/controller/capture/tailscale` | `app-compiled` | `pending-validation` | The WS-80 V2 ad hoc bundle was built (executable SHA-256 `e404f3b5…`, `docs/laporan-akhir.md`). The 26/0/0 UI self-test used the older WS-60 build. The actual feature path on this Mac still awaits physical verification. L-05 and L-06 await manual steps H-1a, H-1b, and H-3. L-13 verified parsing and binding without tailnet traffic. | GF-MAC2 + GF-TS |
| `macos/controller/capture/ble` | `app-compiled` | `pending-validation` | The `platform/ble` macOS adapter and the app with `--features ble` compiled. The H-2 smoke test is pending. Core tests using a simulated link provide supplementary evidence. | GF-MAC2 + GF-BLE |
| `macos/target/inject/lan` | `app-compiled` | `pending-validation` | The WS-80 V2 ad hoc bundle was built (executable SHA-256 `e404f3b5…`, `docs/laporan-akhir.md`). The 26/0/0 UI self-test used the older WS-60 build. The actual feature path on this Mac still awaits physical verification. L-04 awaits manual steps H-1a and H-1b. | GF-MAC2 + GF-LAN |
| `macos/target/inject/tailscale` | `app-compiled` | `pending-validation` | The WS-80 V2 ad hoc bundle was built (executable SHA-256 `e404f3b5…`, `docs/laporan-akhir.md`). The 26/0/0 UI self-test used the older WS-60 build. The actual feature path on this Mac still awaits physical verification. L-04 awaits manual steps H-1a and H-1b. L-13 verified parsing and binding without tailnet traffic. | GF-MAC2 + GF-TS |
| `macos/target/inject/ble` | `app-compiled` | `pending-validation` | The `platform/ble` macOS adapter and the app with `--features ble` compiled. The H-2 smoke test is pending. Core tests using a simulated link provide supplementary evidence. | GF-MAC2 + GF-BLE |
| `macos/both/clipboard_text/lan` | `app-compiled` | `pending-validation` | The WS-80 V2 ad hoc bundle was built (executable SHA-256 `e404f3b5…`, `docs/laporan-akhir.md`). The 26/0/0 UI self-test used the older WS-60 build. The actual feature path on this Mac still awaits physical verification. L-09 awaits H-1b. The integration tests use an in-memory clipboard. | GF-MAC2 + GF-LAN |
| `macos/both/clipboard_text/tailscale` | `app-compiled` | `pending-validation` | The WS-80 V2 ad hoc bundle was built (executable SHA-256 `e404f3b5…`, `docs/laporan-akhir.md`). The 26/0/0 UI self-test used the older WS-60 build. The actual feature path on this Mac still awaits physical verification. L-09 awaits H-1b. The integration tests use an in-memory clipboard. L-13 verified parsing and binding without tailnet traffic. | GF-MAC2 + GF-TS |
| `macos/both/clipboard_text/ble` | `app-compiled` | `pending-validation` | The `platform/ble` macOS adapter and the app with `--features ble` compiled. The H-2 smoke test is pending. Core tests using a simulated link provide supplementary evidence. | GF-MAC2 + GF-BLE |
| `macos/both/clipboard_files/lan` | `app-compiled` | `pending-validation` | The WS-80 V2 ad hoc bundle was built (executable SHA-256 `e404f3b5…`, `docs/laporan-akhir.md`). The 26/0/0 UI self-test used the older WS-60 build. The actual feature path on this Mac still awaits physical verification. L-11 awaits manual steps H-3 and H-1b. | GF-MAC2 + GF-LAN |
| `macos/both/clipboard_files/tailscale` | `app-compiled` | `pending-validation` | The WS-80 V2 ad hoc bundle was built (executable SHA-256 `e404f3b5…`, `docs/laporan-akhir.md`). The 26/0/0 UI self-test used the older WS-60 build. The actual feature path on this Mac still awaits physical verification. L-11 awaits manual steps H-3 and H-1b. L-13 verified parsing and binding without tailnet traffic. | GF-MAC2 + GF-TS |
| `macos/both/clipboard_files/ble` | `app-compiled` | `pending-validation` | The `platform/ble` macOS adapter and the app with `--features ble` compiled. The H-2 smoke test is pending. Core tests using a simulated link provide supplementary evidence. | GF-MAC2 + GF-BLE |
| `macos/both/file_transfer/lan` | `verified-locally` | `pending-validation` | L-10 passed: `engine_sharing` and `one_gib` matched source and destination SHA-256 on loopback on this Mac (L-10 in `docs/uji-lokal.md`). WS-80 V2 repeated the test on 2026-12-01, and `big-transfer.sh` passed. | GF-MAC2 + GF-LAN |
| `macos/both/file_transfer/tailscale` | `app-compiled` | `pending-validation` | The WS-80 V2 ad hoc bundle was built (executable SHA-256 `e404f3b5…`, `docs/laporan-akhir.md`). The 26/0/0 UI self-test used the older WS-60 build. The actual feature path on this Mac still awaits physical verification. L-10 passed on the LAN route. L-13 verified parsing and binding without tailnet traffic. | GF-MAC2 + GF-TS |
| `macos/both/file_transfer/ble` | `app-compiled` | `pending-validation` | The `platform/ble` macOS adapter and the app with `--features ble` compiled. The H-2 smoke test is pending. Core tests using a simulated link provide supplementary evidence. | GF-MAC2 + GF-BLE |
| `macos/controller/broadcast/lan` | `app-compiled` | `pending-validation` | The WS-80 V2 ad hoc bundle was built (executable SHA-256 `e404f3b5…`, `docs/laporan-akhir.md`). The 26/0/0 UI self-test used the older WS-60 build. The actual feature path on this Mac still awaits physical verification. L-02 passed using fake adapters. | GF-MAC2 + GF-LAN |
| `macos/controller/broadcast/tailscale` | `app-compiled` | `pending-validation` | The WS-80 V2 ad hoc bundle was built (executable SHA-256 `e404f3b5…`, `docs/laporan-akhir.md`). The 26/0/0 UI self-test used the older WS-60 build. The actual feature path on this Mac still awaits physical verification. L-02 passed using fake adapters. L-13 verified parsing and binding without tailnet traffic. | GF-MAC2 + GF-TS |
| `macos/controller/broadcast/ble` | `app-compiled` | `pending-validation` | The `platform/ble` macOS adapter and the app with `--features ble` compiled. The H-2 smoke test is pending. Core tests using a simulated link provide supplementary evidence. | GF-MAC2 + GF-BLE |
| `windows/controller/capture/lan` | `app-compiled` | `pending-validation` | [Windows x64 release build](#windows-x64-build-evidence) | GF-WIN + GF-LAN |
| `windows/controller/capture/tailscale` | `app-compiled` | `pending-validation` | [Windows x64 release build](#windows-x64-build-evidence) | GF-WIN + GF-TS |
| `windows/controller/capture/ble` | `app-compiled` | `pending-validation` | [Windows desktop with Bluetooth](#desktop-builds-and-simulated-devices) | GF-WIN + GF-BLE |
| `windows/target/inject/lan` | `app-compiled` | `pending-validation` | [Windows x64 release build](#windows-x64-build-evidence) | GF-WIN + GF-LAN |
| `windows/target/inject/tailscale` | `app-compiled` | `pending-validation` | [Windows x64 release build](#windows-x64-build-evidence) | GF-WIN + GF-TS |
| `windows/target/inject/ble` | `app-compiled` | `pending-validation` | [Windows desktop with Bluetooth](#desktop-builds-and-simulated-devices) | GF-WIN + GF-BLE |
| `windows/both/clipboard_text/lan` | `app-compiled` | `pending-validation` | [Windows x64 release build](#windows-x64-build-evidence) | GF-WIN + GF-LAN |
| `windows/both/clipboard_text/tailscale` | `app-compiled` | `pending-validation` | [Windows x64 release build](#windows-x64-build-evidence) | GF-WIN + GF-TS |
| `windows/both/clipboard_text/ble` | `app-compiled` | `pending-validation` | [Windows desktop with Bluetooth](#desktop-builds-and-simulated-devices) | GF-WIN + GF-BLE |
| `windows/both/clipboard_files/lan` | `app-compiled` | `pending-validation` | [Windows x64 release build](#windows-x64-build-evidence) | GF-WIN + GF-LAN |
| `windows/both/clipboard_files/tailscale` | `app-compiled` | `pending-validation` | [Windows x64 release build](#windows-x64-build-evidence) | GF-WIN + GF-TS |
| `windows/both/clipboard_files/ble` | `app-compiled` | `pending-validation` | [Windows desktop with Bluetooth](#desktop-builds-and-simulated-devices) | GF-WIN + GF-BLE |
| `windows/both/file_transfer/lan` | `app-compiled` | `pending-validation` | [Windows x64 release build](#windows-x64-build-evidence) | GF-WIN + GF-LAN |
| `windows/both/file_transfer/tailscale` | `app-compiled` | `pending-validation` | [Windows x64 release build](#windows-x64-build-evidence) | GF-WIN + GF-TS |
| `windows/both/file_transfer/ble` | `app-compiled` | `pending-validation` | [Windows desktop with Bluetooth](#desktop-builds-and-simulated-devices) | GF-WIN + GF-BLE |
| `windows/controller/broadcast/lan` | `app-compiled` | `pending-validation` | [Windows x64 release build](#windows-x64-build-evidence) | GF-WIN + GF-LAN |
| `windows/controller/broadcast/tailscale` | `app-compiled` | `pending-validation` | [Windows x64 release build](#windows-x64-build-evidence) | GF-WIN + GF-TS |
| `windows/controller/broadcast/ble` | `app-compiled` | `pending-validation` | [Windows desktop with Bluetooth](#desktop-builds-and-simulated-devices) | GF-WIN + GF-BLE |
| `linux/controller/capture/lan` | `app-compiled` | `pending-validation` | [Linux desktop and Xvfb](#desktop-builds-and-simulated-devices) | GF-X11 + GF-LAN |
| `linux/controller/capture/tailscale` | `app-compiled` | `pending-validation` | [Linux desktop and Xvfb](#desktop-builds-and-simulated-devices) | GF-X11 + GF-TS |
| `linux/controller/capture/ble` | `app-compiled` | `pending-validation` | [Linux desktop and Xvfb](#desktop-builds-and-simulated-devices) | GF-X11 + GF-BLE |
| `linux/target/inject/lan` | `app-compiled` | `pending-validation` | [Linux desktop and Xvfb](#desktop-builds-and-simulated-devices) | GF-X11 + GF-LAN |
| `linux/target/inject/tailscale` | `app-compiled` | `pending-validation` | [Linux desktop and Xvfb](#desktop-builds-and-simulated-devices) | GF-X11 + GF-TS |
| `linux/target/inject/ble` | `app-compiled` | `pending-validation` | [Linux desktop and Xvfb](#desktop-builds-and-simulated-devices) | GF-X11 + GF-BLE |
| `linux/both/clipboard_text/lan` | `app-compiled` | `pending-validation` | [Linux desktop and Xvfb](#desktop-builds-and-simulated-devices) | GF-X11 + GF-LAN |
| `linux/both/clipboard_text/tailscale` | `app-compiled` | `pending-validation` | [Linux desktop and Xvfb](#desktop-builds-and-simulated-devices) | GF-X11 + GF-TS |
| `linux/both/clipboard_text/ble` | `app-compiled` | `pending-validation` | [Linux desktop and Xvfb](#desktop-builds-and-simulated-devices) | GF-X11 + GF-BLE |
| `linux/both/clipboard_files/lan` | `app-compiled` | `pending-validation` | [Linux desktop and Xvfb](#desktop-builds-and-simulated-devices) | GF-X11 + GF-LAN |
| `linux/both/clipboard_files/tailscale` | `app-compiled` | `pending-validation` | [Linux desktop and Xvfb](#desktop-builds-and-simulated-devices) | GF-X11 + GF-TS |
| `linux/both/clipboard_files/ble` | `app-compiled` | `pending-validation` | [Linux desktop and Xvfb](#desktop-builds-and-simulated-devices) | GF-X11 + GF-BLE |
| `linux/both/file_transfer/lan` | `app-compiled` | `pending-validation` | [Linux desktop and Xvfb](#desktop-builds-and-simulated-devices) | GF-X11 + GF-LAN |
| `linux/both/file_transfer/tailscale` | `app-compiled` | `pending-validation` | [Linux desktop and Xvfb](#desktop-builds-and-simulated-devices) | GF-X11 + GF-TS |
| `linux/both/file_transfer/ble` | `app-compiled` | `pending-validation` | [Linux desktop and Xvfb](#desktop-builds-and-simulated-devices) | GF-X11 + GF-BLE |
| `linux/controller/broadcast/lan` | `app-compiled` | `pending-validation` | [Linux desktop and Xvfb](#desktop-builds-and-simulated-devices) | GF-X11 + GF-LAN |
| `linux/controller/broadcast/tailscale` | `app-compiled` | `pending-validation` | [Linux desktop and Xvfb](#desktop-builds-and-simulated-devices) | GF-X11 + GF-TS |
| `linux/controller/broadcast/ble` | `app-compiled` | `pending-validation` | [Linux desktop and Xvfb](#desktop-builds-and-simulated-devices) | GF-X11 + GF-BLE |
| `linux_wayland/controller/capture/lan` | `app-compiled` | `pending-validation` | [Linux desktop and portal tests](#desktop-builds-and-simulated-devices) | GF-WL + GF-LAN |
| `linux_wayland/controller/capture/tailscale` | `app-compiled` | `pending-validation` | [Linux desktop and portal tests](#desktop-builds-and-simulated-devices) | GF-WL + GF-TS |
| `linux_wayland/controller/capture/ble` | `app-compiled` | `pending-validation` | [Linux desktop and portal tests](#desktop-builds-and-simulated-devices) | GF-WL + GF-BLE |
| `linux_wayland/target/inject/lan` | `app-compiled` | `pending-validation` | [Linux desktop and portal tests](#desktop-builds-and-simulated-devices) | GF-WL + GF-LAN |
| `linux_wayland/target/inject/tailscale` | `app-compiled` | `pending-validation` | [Linux desktop and portal tests](#desktop-builds-and-simulated-devices) | GF-WL + GF-TS |
| `linux_wayland/target/inject/ble` | `app-compiled` | `pending-validation` | [Linux desktop and portal tests](#desktop-builds-and-simulated-devices) | GF-WL + GF-BLE |
| `linux_wayland/both/clipboard_text/lan` | `app-compiled` | `pending-validation` | [Linux desktop and portal tests](#desktop-builds-and-simulated-devices) | GF-WL + GF-LAN |
| `linux_wayland/both/clipboard_text/tailscale` | `app-compiled` | `pending-validation` | [Linux desktop and portal tests](#desktop-builds-and-simulated-devices) | GF-WL + GF-TS |
| `linux_wayland/both/clipboard_text/ble` | `app-compiled` | `pending-validation` | [Linux desktop and portal tests](#desktop-builds-and-simulated-devices) | GF-WL + GF-BLE |
| `linux_wayland/both/clipboard_files/lan` | `app-compiled` | `pending-validation` | [Linux desktop and portal tests](#desktop-builds-and-simulated-devices) | GF-WL + GF-LAN |
| `linux_wayland/both/clipboard_files/tailscale` | `app-compiled` | `pending-validation` | [Linux desktop and portal tests](#desktop-builds-and-simulated-devices) | GF-WL + GF-TS |
| `linux_wayland/both/clipboard_files/ble` | `app-compiled` | `pending-validation` | [Linux desktop and portal tests](#desktop-builds-and-simulated-devices) | GF-WL + GF-BLE |
| `linux_wayland/both/file_transfer/lan` | `app-compiled` | `pending-validation` | [Linux desktop and portal tests](#desktop-builds-and-simulated-devices) | GF-WL + GF-LAN |
| `linux_wayland/both/file_transfer/tailscale` | `app-compiled` | `pending-validation` | [Linux desktop and portal tests](#desktop-builds-and-simulated-devices) | GF-WL + GF-TS |
| `linux_wayland/both/file_transfer/ble` | `app-compiled` | `pending-validation` | [Linux desktop and portal tests](#desktop-builds-and-simulated-devices) | GF-WL + GF-BLE |
| `linux_wayland/controller/broadcast/lan` | `app-compiled` | `pending-validation` | [Linux desktop and portal tests](#desktop-builds-and-simulated-devices) | GF-WL + GF-LAN |
| `linux_wayland/controller/broadcast/tailscale` | `app-compiled` | `pending-validation` | [Linux desktop and portal tests](#desktop-builds-and-simulated-devices) | GF-WL + GF-TS |
| `linux_wayland/controller/broadcast/ble` | `app-compiled` | `pending-validation` | [Linux desktop and portal tests](#desktop-builds-and-simulated-devices) | GF-WL + GF-BLE |
| `macos/both/drag_native/lan` | `not-implemented` | `pending-validation` | The [two-step copy](gerbang/GF-DRAG.md#two-step-copy) works independently of a continuous gesture. Single-gesture handoff remains unavailable. | GF-DRAG + GF-LAN |
| `macos/both/drag_native/tailscale` | `not-implemented` | `pending-validation` | The [two-step copy](gerbang/GF-DRAG.md#two-step-copy) works independently of a continuous gesture. Single-gesture handoff remains unavailable. | GF-DRAG + GF-TS |
| `macos/both/drag_native/ble` | `not-implemented` | `pending-validation` | The [two-step copy](gerbang/GF-DRAG.md#two-step-copy) works independently of a continuous gesture. Single-gesture handoff remains unavailable. | GF-DRAG + GF-BLE |
| `windows/both/drag_native/lan` | `not-implemented` | `pending-validation` | The [two-step copy](gerbang/GF-DRAG.md#two-step-copy) works independently of a continuous gesture. Single-gesture handoff remains unavailable. | GF-DRAG + GF-LAN |
| `windows/both/drag_native/tailscale` | `not-implemented` | `pending-validation` | The [two-step copy](gerbang/GF-DRAG.md#two-step-copy) works independently of a continuous gesture. Single-gesture handoff remains unavailable. | GF-DRAG + GF-TS |
| `windows/both/drag_native/ble` | `not-implemented` | `pending-validation` | The [two-step copy](gerbang/GF-DRAG.md#two-step-copy) works independently of a continuous gesture. Single-gesture handoff remains unavailable. | GF-DRAG + GF-BLE |
| `linux/both/drag_native/lan` | `not-implemented` | `pending-validation` | The [two-step copy](gerbang/GF-DRAG.md#two-step-copy) works independently of a continuous gesture. Single-gesture handoff remains unavailable. | GF-DRAG + GF-LAN |
| `linux/both/drag_native/tailscale` | `not-implemented` | `pending-validation` | The [two-step copy](gerbang/GF-DRAG.md#two-step-copy) works independently of a continuous gesture. Single-gesture handoff remains unavailable. | GF-DRAG + GF-TS |
| `linux/both/drag_native/ble` | `not-implemented` | `pending-validation` | The [two-step copy](gerbang/GF-DRAG.md#two-step-copy) works independently of a continuous gesture. Single-gesture handoff remains unavailable. | GF-DRAG + GF-BLE |
| `linux_wayland/both/drag_native/lan` | `not-implemented` | `pending-validation` | Use the [two-step copy](gerbang/GF-DRAG.md#two-step-copy). The compositor controls drags between applications. | — (item 8 is outside the building plan) |
| `linux_wayland/both/drag_native/tailscale` | `not-implemented` | `pending-validation` | Use the [two-step copy](gerbang/GF-DRAG.md#two-step-copy). The compositor controls drags between applications. | — (item 8 is outside the building plan) |
| `linux_wayland/both/drag_native/ble` | `not-implemented` | `pending-validation` | Use the [two-step copy](gerbang/GF-DRAG.md#two-step-copy). The compositor controls drags between applications. | — (item 8 is outside the building plan) |
| `macos/both/drop_zone/lan` | `app-compiled` | `pending-validation` | The WS-80 V2 ad hoc bundle was built (executable SHA-256 `e404f3b5…`, `docs/laporan-akhir.md`). The 26/0/0 UI self-test used the older WS-60 build. The actual feature path on this Mac still awaits physical verification. The L-10 engine test covered the drop zone. The L-15 UI path awaits H-3. | GF-MAC2 + GF-LAN |
| `macos/both/drop_zone/tailscale` | `app-compiled` | `pending-validation` | The WS-80 V2 ad hoc bundle was built (executable SHA-256 `e404f3b5…`, `docs/laporan-akhir.md`). The 26/0/0 UI self-test used the older WS-60 build. The actual feature path on this Mac still awaits physical verification. The L-10 engine test covered the drop zone. The L-15 UI path awaits H-3. L-13 verified parsing and binding without tailnet traffic. | GF-MAC2 + GF-TS |
| `macos/both/drop_zone/ble` | `app-compiled` | `pending-validation` | The `platform/ble` macOS adapter and the app with `--features ble` compiled. The H-2 smoke test is pending. Core tests using a simulated link provide supplementary evidence. | GF-MAC2 + GF-BLE |
| `windows/both/drop_zone/lan` | `app-compiled` | `pending-validation` | [Windows x64 release build](#windows-x64-build-evidence) | GF-WIN + GF-LAN |
| `windows/both/drop_zone/tailscale` | `app-compiled` | `pending-validation` | [Windows x64 release build](#windows-x64-build-evidence) | GF-WIN + GF-TS |
| `windows/both/drop_zone/ble` | `app-compiled` | `pending-validation` | [Windows desktop with Bluetooth](#desktop-builds-and-simulated-devices) | GF-WIN + GF-BLE |
| `linux/both/drop_zone/lan` | `app-compiled` | `pending-validation` | [Linux desktop and Xvfb](#desktop-builds-and-simulated-devices) | GF-X11 + GF-LAN |
| `linux/both/drop_zone/tailscale` | `app-compiled` | `pending-validation` | [Linux desktop and Xvfb](#desktop-builds-and-simulated-devices) | GF-X11 + GF-TS |
| `linux/both/drop_zone/ble` | `app-compiled` | `pending-validation` | [Linux desktop and Xvfb](#desktop-builds-and-simulated-devices) | GF-X11 + GF-BLE |
| `linux_wayland/both/drop_zone/lan` | `app-compiled` | `pending-validation` | [Linux desktop and portal tests](#desktop-builds-and-simulated-devices) | GF-WL + GF-LAN |
| `linux_wayland/both/drop_zone/tailscale` | `app-compiled` | `pending-validation` | [Linux desktop and portal tests](#desktop-builds-and-simulated-devices) | GF-WL + GF-TS |
| `linux_wayland/both/drop_zone/ble` | `app-compiled` | `pending-validation` | [Linux desktop and portal tests](#desktop-builds-and-simulated-devices) | GF-WL + GF-BLE |

## Table B. Items outside the grid

Every gate status is `pending-validation` because no gates have passed. WS-80 used the same evidence rules as for Table A. Platform-neutral items (LAN, Tailscale, PERF, and MULTI) use the proven macOS path. Cross-platform items (KEY and BLE) use the lowest code status among the supported platforms. If evidence is ambiguous, assign the lower status. No Table B row is `verified-locally`. L-14 and L-07 passed on loopback or with SIGSTOP on one Mac. Wired LAN, cable disconnection, and packet loss require separate tests. `X-PERF-P95-LAN`, `X-PERF-P95-1GIB`, and `X-PERF-RELEASE-CABLE` are `app-compiled` with the L-series results recorded for reference (WS-80 Fix 1, C-1). All `X-DRAG-*` rows are `not-implemented`. WS-75 stopped after Q-9 decision (b). The desktop supports [two-step copy](gerbang/GF-DRAG.md#two-step-copy) on all four desktop sessions. Continuous cross-screen gestures still need the WS-75 decision and a separate capability. Under Q-10(b), one cross-OS direction must pass GF-DRAG before releasing to other users. The building plan excludes Wayland from item 8, and Wayland uses the drop zone.

| ID | Item | Code status | Gate status | Evidence | Required gates |
|---|---|---|---|---|---|
| `X-MAC-MULTIMON` | Multiple monitors and mixed Retina configurations on macOS | `app-compiled` | `pending-validation` | The WS-80 V2 macOS ad hoc bundle was built (executable `e404f3b5…`). The 26/0/0 UI self-test used the older WS-60 build. The L-08 physical monitor test awaits H-3 and H-1b. | GF-MAC2 |
| `X-SLEEPLOCK-macos` | Input release and recovery after macOS sleep, lock, or screen lock | `app-compiled` | `pending-validation` | The WS-80 V2 macOS ad hoc bundle was built (executable `e404f3b5…`). The 26/0/0 UI self-test used the older WS-60 build. Physical sleep and lock testing is pending. | GF-MAC2 |
| `X-SLEEPLOCK-windows` | Input release and recovery after Windows sleep, lock, or screen lock, including Modern Standby | `app-compiled` | `pending-validation` | The [Windows x64 release build](#windows-x64-build-evidence) is available. Physical testing awaits GF-WIN. | GF-WIN |
| `X-SLEEPLOCK-linux` | Input release and recovery after Linux X11 sleep, lock, or screen lock | `adapter-compiled` | `pending-validation` | `cargo check` for x86_64-unknown-linux-gnu passed. Xvfb ran without logind. The logind path was compiled. | GF-X11 |
| `X-SLEEPLOCK-linux_wayland` | Input release and recovery after Linux Wayland sleep, lock, or screen lock | `adapter-compiled` | `pending-validation` | `cargo check --features wayland` passed. Compositor testing is pending. | GF-WL |
| `X-WIN-DPI` | Mixed DPI on Windows | `app-compiled` | `pending-validation` | The [Windows x64 release build](#windows-x64-build-evidence) is available. Physical testing awaits GF-WIN. | GF-WIN |
| `X-WIN-UIPI` | Report UIPI rejection for administrator windows and release all keys. Input into administrator windows remains outside the support claim. | `app-compiled` | `pending-validation` | The [Windows x64 release build](#windows-x64-build-evidence) is available. Physical testing awaits GF-WIN. | GF-WIN |
| `X-WIN-RECEIVER` | Windows file receiver (names, paths, and ACLs) | `app-compiled` | `pending-validation` | The [Windows x64 release build](#windows-x64-build-evidence) is available. Physical testing awaits GF-WIN. | GF-WIN |
| `X-WL-GNOME` | Both roles on GNOME Wayland | `app-compiled` | `pending-validation` | [Linux desktop and portal tests](#desktop-builds-and-simulated-devices). Both directions exercised with Mutter 46.2 and 50.1 on virtual displays. Physical validation is pending. | GF-WL |
| `X-WL-KDE` | Both roles on KDE Wayland | `app-compiled` | `pending-validation` | [Linux desktop and portal tests](#desktop-builds-and-simulated-devices). Both directions exercised with KWin 6.6.7 on virtual displays. Physical validation is pending. | GF-WL |
| `X-WL-CLIPCAPS` | The compositor reports only verified clipboard capabilities | `app-compiled` | `pending-validation` | Data-control (C1), the Clipboard portal (C2) with explicit access, or no clipboard (C3). [Test evidence](#desktop-builds-and-simulated-devices). | GF-WL |
| `X-LAN-MDNS` | mDNS on a physical LAN | `app-compiled` | `pending-validation` | [Isolated mDNS](#isolated-network-and-bluetooth-sessions) discovered peers, distinguished duplicate names and excluded the local device. | GF-LAN |
| `X-LAN-MCAST-BLOCKED` | Manual IP or hostname with multicast blocked | `app-compiled` | `pending-validation` | [Manual LAN](#isolated-network-and-bluetooth-sessions) worked with multicast blocked. Diagnostics distinguished a refused connection, a timeout and a name that could not be resolved. | GF-LAN |
| `X-LAN-CABLE` | Input release and recovery after cable or network disconnection | `app-compiled` | `pending-validation` | [Virtual link cuts](#isolated-network-and-bluetooth-sessions) released held input and restored saved connections. A physical cable pull is pending. | GF-LAN |
| `X-MULTI-3` | One controller and at least three physical targets. Switch across edges A → B → C → D, relay clipboard content and files from B to C through the hub, broadcast to a subset, and handle a slow or disconnected target. | `app-compiled` | `pending-validation` | [Four virtual desktops](#isolated-network-and-bluetooth-sessions) exercised edge switching, relay, subset Broadcast and a disconnected or suspended target. | GF-LAN |
| `X-TS-MAGICDNS` | MagicDNS | `app-compiled` | `pending-validation` | A short name resolved to the correct peer in an [isolated overlay](#isolated-network-and-bluetooth-sessions). Live MagicDNS is pending. | GF-TS |
| `X-TS-IP` | Tailnet IP addresses | `app-compiled` | `pending-validation` | [Private overlay addresses](#isolated-network-and-bluetooth-sessions) worked with the LAN disconnected. Real tailnet traffic is pending. | GF-TS |
| `X-TS-DIRECT` | Tailscale direct route | `app-compiled` | `pending-validation` | A [simulated direct route](#isolated-network-and-bluetooth-sessions) used the fast limit on the authenticated peer’s address. | GF-TS |
| `X-TS-RELAY` | Tailscale relay route (DERP or peer relay) | `app-compiled` | `pending-validation` | [Simulated relay changes](#isolated-network-and-bluetooth-sessions) updated route labels and file limits on the same connection. Real DERP and peer relay checks are pending. | GF-TS |
| `X-TS-PORT-DENIED` | Correct diagnostics when grants or a firewall block the port | `app-compiled` | `pending-validation` | [Isolated network tests](#isolated-network-and-bluetooth-sessions) covered refusal and timeout. Testing with tailnet grants is pending. | GF-TS |
| `X-LEASE-SLOW-TS` | Slow route lease measurements over Tailscale relay | `app-compiled` | `pending-validation` | [Traffic shaping](#isolated-network-and-bluetooth-sessions) covered 30 minutes of control and a separate 680 ms round-trip delay test. Physical measurements are pending. | GF-TS |
| `X-BLE-NOIP` | Bluetooth without IP for pairing, input, text, and files up to the limit | `app-compiled` | `pending-validation` | [Isolated BlueZ](#isolated-network-and-bluetooth-sessions) exercised pairing, input, text, file limits and saved profiles without an IP route. The [two-Mac test](gerbang/hasil/adb28455cfeaaad072cf52e367bf7996c5a12df8/GF-BLE.md) isolated BLE in the engine. Desktop testing with IP disabled remains open. | GF-BLE |
| `X-BLE-PLUS-IP` | Route selection when BLE and IP are both available | `app-compiled` | `pending-validation` | [BlueZ and a virtual LAN](#isolated-network-and-bluetooth-sessions) exercised fallback and switching back without pairing again. The [installed Mac apps](gerbang/hasil/adb28455cfeaaad072cf52e367bf7996c5a12df8/GF-BLE.md) used LAN with Bluetooth enabled. | GF-BLE |
| `X-LEASE-SLOW-BLE` | Slow route lease measurements over BLE | `app-compiled` | `pending-validation` | [Isolated GATT](#isolated-network-and-bluetooth-sessions) exercised recovery after adapter loss. The [two-Mac baseline](gerbang/hasil/adb28455cfeaaad072cf52e367bf7996c5a12df8/GF-BLE.md) lost control under load. The [retest](gerbang/hasil/adb28455cfeaaad072cf52e367bf7996c5a12df8/GF-BLE-pacing.md) sustained control through 1 MiB of text and a 5 MiB file. Suspending the test controller released the simulated key within 1.431 s. Desktop timing and native release checks remain open. | GF-BLE |
| `X-PERF-P95-LAN` | p95 ≤ 20 ms on wired LAN | `app-compiled` | `pending-validation` | L-14 passed on loopback on one Mac, with 0.7 ms p95 (WS-80 V2, debug build, L-14 threshold 5 ms). Wired LAN test evidence is pending. | GF-PERF |
| `X-PERF-P95-1GIB` | p95 ≤ 40 ms during a 1 GiB transfer | `app-compiled` | `pending-validation` | L-14 `--under-load` passed on loopback with 60,000 events, 0.2 ms p95, and 13.8 ms maximum during a 1 GiB transfer (WS-80 V2, L-14 threshold 10 ms). Wired LAN test evidence is pending. | GF-PERF |
| `X-PERF-RELEASE-CABLE` | Release in ≤ 2 s after cable disconnection or packet loss in one or both directions | `app-compiled` | `pending-validation` | L-07 passed with SIGSTOP in one `freeze.sh` run (WS-80 V2). Input was released in 468.3 ms, and local control returned in 894.2 ms (limit 2,000 ms). [Sixty virtual LAN trials](#isolated-network-and-bluetooth-sessions) covered silent loss in both directions and each direction separately. Physical testing is pending. | GF-PERF |
| `X-PERF-SLOW-ROUTE` | Input latency on slow routes carrying large messages | `app-compiled` | `pending-validation` | The WS-80 V2 macOS ad hoc bundle was built (executable `e404f3b5…`). The 26/0/0 UI self-test used the older WS-60 build. L-02 and WS-74 simulated slow routes with a fake BLE link. [Isolated desktop sessions](#isolated-network-and-bluetooth-sessions) also exercised a delayed IP route and Bluetooth GATT with large messages. Physical route testing is pending. | GF-PERF |
| `X-PERF-WIFI-TS` | Input latency on Wi-Fi (one access point) and Tailscale direct. The product owner records a p95 threshold before the run. Require p95 + ε ≤ threshold on both routes, zero missing or duplicate `seq` values, and zero `expired` events. | `app-compiled` | `pending-validation` | The WS-80 V2 macOS ad hoc bundle was built (executable `e404f3b5…`). The 26/0/0 UI self-test used the older WS-60 build. L-14 used loopback. Wi-Fi and Tailscale direct tests are pending. | GF-PERF (GF-PERF.6) |
| `X-KEY-LAYOUT` | Characters follow the target layout when layouts differ | `adapter-compiled` | `pending-validation` | [Isolated X11](#keyboard-input-on-isolated-x11-desktops) matched seven layout pairs. Cross-platform testing is pending. | GF-KEY |
| `X-KEY-IME` | IME | `adapter-compiled` | `pending-validation` | [IBus Hangul](#keyboard-input-on-isolated-x11-desktops) matched local composition in a GTK entry. Cross-platform testing is pending. | GF-KEY |
| `X-KEY-DEADKEY` | Dead keys | `adapter-compiled` | `pending-validation` | [Isolated X11](#keyboard-input-on-isolated-x11-desktops) matched German and US International composition. Cross-platform testing is pending. | GF-KEY |
| `X-KEY-ALTGR` | AltGr | `adapter-compiled` | `pending-validation` | [Isolated X11](#keyboard-input-on-isolated-x11-desktops) matched German AltGr combinations. Cross-platform testing is pending. | GF-KEY |
| `X-KEY-CTRLCMD` | Swap Ctrl and Cmd by target device | `adapter-compiled` | `pending-validation` | [X11 desktops](#keyboard-input-on-isolated-x11-desktops) verified both Ctrl and Super keys with the swap off and on. A change during a held shortcut preserved both releases. Mac shortcuts still need cross-platform testing. | GF-KEY |
| `X-DRAG-macos-macos` | Native drag and drop from macOS to macOS | `not-implemented` | `pending-validation` | WS-75 stopped (Q-9 b). [Two-step copy](gerbang/GF-DRAG.md#two-step-copy) is available independently. | GF-DRAG |
| `X-DRAG-macos-windows` | Native drag and drop from macOS to Windows | `not-implemented` | `pending-validation` | WS-75 stopped (Q-9 b). [Two-step copy](gerbang/GF-DRAG.md#two-step-copy) is available independently. | GF-DRAG |
| `X-DRAG-macos-linux` | Native drag and drop from macOS to Linux | `not-implemented` | `pending-validation` | WS-75 stopped (Q-9 b). [Two-step copy](gerbang/GF-DRAG.md#two-step-copy) is available independently. | GF-DRAG |
| `X-DRAG-windows-macos` | Native drag and drop from Windows to macOS | `not-implemented` | `pending-validation` | WS-75 stopped (Q-9 b). [Two-step copy](gerbang/GF-DRAG.md#two-step-copy) is available independently. | GF-DRAG |
| `X-DRAG-windows-windows` | Native drag and drop from Windows to Windows | `not-implemented` | `pending-validation` | WS-75 stopped (Q-9 b). [Two-step copy](gerbang/GF-DRAG.md#two-step-copy) is available independently. | GF-DRAG |
| `X-DRAG-windows-linux` | Native drag and drop from Windows to Linux | `not-implemented` | `pending-validation` | WS-75 stopped (Q-9 b). [Two-step copy](gerbang/GF-DRAG.md#two-step-copy) is available independently. | GF-DRAG |
| `X-DRAG-linux-macos` | Native drag and drop from Linux to macOS | `not-implemented` | `pending-validation` | WS-75 stopped (Q-9 b). [Two-step copy](gerbang/GF-DRAG.md#two-step-copy) is available independently. | GF-DRAG |
| `X-DRAG-linux-windows` | Native drag and drop from Linux to Windows | `not-implemented` | `pending-validation` | WS-75 stopped (Q-9 b). [Two-step copy](gerbang/GF-DRAG.md#two-step-copy) is available independently. | GF-DRAG |
| `X-DRAG-linux-linux` | Native drag and drop from Linux to Linux | `not-implemented` | `pending-validation` | WS-75 stopped (Q-9 b). [Two-step copy](gerbang/GF-DRAG.md#two-step-copy) is available independently. | GF-DRAG |
| `X-DIST-WIN` | Signed Windows installer | `app-compiled` | `pending-validation` | The [local x64 NSIS installer](#package-and-reconnection-checks) passed payload checks. The [earlier installation test](#windows-x64-build-evidence) covered per-user installation. Authenticode signing awaits H-DIST. | GF-DIST |
| `X-DIST-MAC` | macOS Developer ID signing and notarization | `app-compiled` | `pending-validation` | `desktop/packaging/build-macos-app.sh` built an ad hoc bundle. `sign-notarize.sh` and `tests/test-sign-notarize.sh` passed without Developer ID. Notarization awaits H-DIST. | GF-DIST |
| `X-DIST-LINUX` | Linux packages | `app-compiled` | `pending-validation` | The [local packages](#package-and-reconnection-checks) ran in an isolated Ubuntu environment. GF-DIST.3 still requires a clean physical installation. Version 0.1.13 at `7a8c52e` also produced Linux x64 test packages. [Desktop packaging run](https://github.com/rutofui/Tetituts/actions/runs/47926782612) | GF-DIST |
| `X-DIST-UPGRADE` | Preserve pairing across an upgrade | `not-compiled` | `pending-validation` | The [local Linux upgrade](#package-and-reconnection-checks) preserved pairing. Signed artifacts for two versions and physical upgrades on each claimed target are still pending. | GF-DIST |
| `X-DIST-NOHOOKS` | Distribution build with test hooks disabled (`dev-hooks`) | `app-compiled` | `pending-validation` | `desktop/packaging/tests/test-dist.sh` passed locally on a build without `dev-hooks`. Hook names were absent from the executable. The [Windows and Linux packages](#package-and-reconnection-checks) rejected `--self-test`. GF-DIST.4 and .5 on the distributed artifact are pending. | GF-DIST |

## Regenerating Table A

Run these commands from the repository root. Save the filter below as `gen.jq`. It reads `code_status` and `gate_status` from the matrix JSON and generates Table A's 96 rows, including Evidence and Required gates.

```sh
jq -r -f gen.jq desktop/support-matrix.json
```

```jq
def drag: if .os=="linux_wayland" then "Use the [two-step copy](gerbang/GF-DRAG.md#two-step-copy). The compositor controls drags between applications."
  else "The [two-step copy](gerbang/GF-DRAG.md#two-step-copy) works independently of a continuous gesture. Single-gesture handoff remains unavailable." end;

def macfeat: if .feature=="capture" then "L-05 and L-06 await manual steps H-1a, H-1b, and H-3"
  elif .feature=="inject" then "L-04 awaits manual steps H-1a and H-1b"
  elif .feature=="clipboard_text" then "L-09 awaits H-1b. The integration tests use an in-memory clipboard"
  elif .feature=="clipboard_files" then "L-11 awaits manual steps H-3 and H-1b"
  elif .feature=="broadcast" then "L-02 passed using fake adapters"
  elif .feature=="file_transfer" then "L-10 passed on the LAN route"
  else "The L-10 engine test covered the drop zone. The L-15 UI path awaits H-3" end;
def evidence:
  if .feature=="drag_native" then drag
  elif .code_status=="verified-locally" then "L-10 passed: `engine_sharing` and `one_gib` matched source and destination SHA-256 on loopback on this Mac (L-10 in `docs/uji-lokal.md`). WS-80 V2 repeated the test on 2026-12-01, and `big-transfer.sh` passed."
  elif .os=="macos" and .route=="ble" then "The `platform/ble` macOS adapter and the app with `--features ble` compiled. The H-2 smoke test is pending. Core tests using a simulated link provide supplementary evidence."
  elif .os=="macos" then "The WS-80 V2 ad hoc bundle was built (executable SHA-256 `e404f3b5…`, `docs/laporan-akhir.md`). The 26/0/0 UI self-test used the older WS-60 build. The actual feature path on this Mac still awaits physical verification. " + macfeat + "." + (if .route=="tailscale" then " L-13 verified parsing and binding without tailnet traffic." else "" end)
  elif .os=="windows" and .route=="ble" then "[Windows desktop with Bluetooth](#desktop-builds-and-simulated-devices)"
  elif .os=="windows" then "[Windows x64 release build](#windows-x64-build-evidence)"
  elif .os=="linux" then "[Linux desktop and Xvfb](#desktop-builds-and-simulated-devices)"
  else "[Linux desktop and portal tests](#desktop-builds-and-simulated-devices)" end;
def gate: (if .os=="macos" then "GF-MAC2" elif .os=="windows" then "GF-WIN" elif .os=="linux" then "GF-X11" else "GF-WL" end) as $f
  | (if .feature=="drag_native" then "GF-DRAG" else $f end) + " + " + (if .route=="lan" then "GF-LAN" elif .route=="tailscale" then "GF-TS" else "GF-BLE" end);
.[] | "| `\(.os)/\(.role)/\(.feature)/\(.route)` | `\(.code_status)` | `\(.gate_status)` | \(evidence)\([.evidence[]? | " [Results](\(.))"] | join("")) | \(if .os=="linux_wayland" and .feature=="drag_native" then "— (item 8 is outside the building plan)" else gate end) |"
```

Check the status counts and confirm that the generated rows match the document. The row count should be 96 and the diff should be empty.

```sh
jq -r '.[] | "\(.code_status) \(.gate_status)"' desktop/support-matrix.json | sort | uniq -c
grep -c '^| `[a-z_]*/[a-z]*/[a-z_]*/[a-z]*` |' docs/matriks-kemampuan.md
diff <(jq -r -f gen.jq desktop/support-matrix.json) <(grep '^| `[a-z_]*/[a-z]*/[a-z_]*/[a-z]*` |' docs/matriks-kemampuan.md)
```

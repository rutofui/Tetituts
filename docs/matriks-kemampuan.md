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
- Under decision M-6, implemented in WS-80, entries in `desktop/support-matrix.json` use separate `code_status` and `gate_status` fields. [The desktop support module](../desktop/src/support.rs) derives the existing IPC field `AppState.support[].status` from both. A Code status of `not-implemented` maps to `not-implemented`. A validated pass naming both required gates and their evidence maps to `passed`. The `adapter-compiled` and `not-compiled` statuses display “No verified build for this operating system.” Otherwise, `pending-validation` displays “Unverified on physical devices.” A desktop build without the Cargo feature `ble` reports `not-in-build` for BLE route cells only, displays “Unavailable in this build,” and disables the `experimental.ble` toggle. A reduced Linux build without `wayland` also marks Wayland input, broadcast and clipboard cells `not-in-build` on each route. File transfer and the drop zone remain available on included routes. These build-specific statuses are absent from the matrix JSON.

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

The shared pointer (`Settings.shared_pointer`, “Share one pointer across devices”) is opt-in and off by default. The dedicated physical gate tracks claims here by direction and actual route. [Shared pointer worksheet](gerbang/GF-POINTER.md) [Contract additions](kontrak/perubahan-g0b.md#shared-pointer-additive)

| OS | Code status | Evidence and what is unverified |
|---|---|---|
| macOS | Implemented | Unit tests, and integration tests with two and three engines on loopback (`tests/engine_shared.rs`), passed on one Mac. Hiding the cursor from a background process was probed on one Mac only. No run with two physical computers has taken place. |
| Windows | Implemented | At `7a8c52e`, the native Windows x64 CI job passed the adapter, desktop and core test commands. Physical cursor restoration, hand-off and emergency return await GF-POINTER. [Windows CI results](https://github.com/rutofui/Tetituts/actions/runs/47926782552) |
| Linux (X11 and Wayland) | Not supported | The device never advertises `Caps::SHARED_POINTER` and the setting changes nothing. The Settings toggle is disabled with “Not supported on Linux yet.” |

Unverified on physical devices for every OS: cursor hiding and restoring, edge hand-off between real displays (mixed DPI and Retina), sleep, lock, and wake, cable or Wi-Fi loss, and behavior over Tailscale and BLE routes.

| Follower → holder | LAN | Tailscale direct / relay | BLE |
|---|---|---|---|
| macOS → Windows x64 | pending-validation | pending-validation / pending-validation | pending-validation |
| Windows x64 → macOS | pending-validation | pending-validation / pending-validation | pending-validation |

For each passing direction and route, link the GF-POINTER sheet and the applicable route sheet. A two-device pass alone leaves three-device behavior pending.

### Known limits

- **Pair every device with every other.** A device follows the pointer only to a device it is paired with, with **Share one pointer across devices** on at both ends and control allowed in both directions. In a hub layout (A–B and B–C paired, A–C not), a device that cannot reach the current holder keeps its own cursor and local input.
- **Local and remote mouse on the holder at the same time.** The holder's own mouse and a follower's mouse both move the one pointer. Simultaneous movement adds up, and a drag started on one mouse can be disturbed by the other.
- **Keys and gestures that do not cross.** The list below comes from reading the code. None of it has been confirmed on physical devices.
  - **Secure Input on a Mac** (a focused password field, some terminals). That Mac cannot capture its keyboard, so typing stays on it. The pointer cannot leave it across an edge, and as a follower it stops following, shows its cursor, and retries quietly until Secure Input ends.
  - **Ctrl+Alt+Del** always acts on the PC whose keyboard is pressed. Windows neither lets a follower capture it nor lets a holder receive it.
  - **Win+L** cannot be injected on a holder. On a Windows follower it probably still locks that PC, which then returns to local input.
  - **Media, volume, and brightness keys.** On a Mac they always act on that Mac. On a Windows follower the browser, volume, media, and launch keys act on that PC.
  - **Mission Control, Launchpad, and other Mac keys without a HID usage** act on the Mac whose keyboard is pressed.
  - **Caps Lock** is not forwarded. On a Mac follower it toggles that Mac's Caps Lock only, so the holder still receives lowercase letters.
  - **Fn/Globe** is not forwarded. Fn+arrow (Home, End, Page Up, Page Down) and Fn+F-keys do cross, because the keyboard translates them first. A bare Globe press (emoji picker, input source) acts on that Mac.
  - **Trackpad gestures** (swipe between spaces, pinch, Mission Control) act locally. Only motion, buttons, and scroll cross.
  - **Cmd+Tab and Cmd+Space from a Mac follower** are forwarded only when the HID-level event tap is granted. With the session-tap fallback the local Dock or Spotlight may take them first.
  - **App-switch shortcuts differ per OS.** A physical Cmd+Tab arrives on Windows as Win+Tab, and Alt+Tab arrives on a Mac as Option+Tab. The per-device **Swap Ctrl and Cmd** option swaps Ctrl and Cmd only, not Alt.
  - **Other unmapped keys on a Windows follower** (Pause, IME and Kana keys) are swallowed and reach neither computer.
  - **An elevated window in the foreground on Windows.** The keyboard hook sees nothing there, so a Windows follower stays local and retries until another window is in front.
- **A stale modifier can reach a pass-through key.** A key that acts locally on a Mac follower (for example Mission Control or Caps Lock) can carry a modifier that is held and forwarded at that moment.
- **A Mac without the Input Monitoring permission is not a shared device.** It cannot follow, and a pointer handed to it could not be pushed back out, so it stops advertising the mode until the permission is granted. The other devices then treat it as a classic device. If capture stops for another reason, the pointer can still be pulled back with the return shortcut or **Bring pointer here**.
- **A holder that cannot inject input** (for example a Mac without the Accessibility permission) ends each follow at the first input. Followers show their cursor again and retry with a growing delay, and the holder shows a notice.
- **The first unlock event must arrive.** A device rejoins after both its lock and its sleep have ended. If the OS never reports the unlock, the device keeps its own cursor and local input until Tetituts restarts.
- **Two followers holding the same key.** All followers share one set of held keys on the holder. When two keyboards hold the same key, the first release releases it for both.
- **A force-killed Windows follower keeps its cursor hidden.** Windows hides the cursor system-wide while a PC follows, and a process that is killed cannot restore it. Starting Tetituts again restores the cursor; the keyboard and mouse work as soon as the process is gone. A panic inside Tetituts restores it; a hard crash does not.
- **The cursor may stay visible on a Mac.** If macOS refuses to hide the cursor for a background app, a following Mac shows a frozen cursor instead of none. Input still goes to the holder.

## Desktop builds and simulated devices

The default desktop build includes the Bluetooth adapter for each OS and both Linux backends. The three experimental settings are off on a new profile. When a reduced build omits Wayland, the file transfer and drop zone stay available. A Linux session with no input permission can still exchange files.

| Target | Build and test evidence | Remaining checks |
|---|---|---|
| Windows x64 | The default app built with Rust 1.99.1. WebView2 exercised device selection, cancellation and feature settings with simulated IPC. Windows Shell tests verified the exact Unicode file or directory in the native copy data object. An engine transfer of 1 GiB passed SHA-256 verification. | Physical radio roles, interactive Explorer drops and separate physical devices. |
| Linux x64 | Ubuntu 24.04 under WSL. The default desktop app built and the WebKitGTK self-test checked device targeting, cancellation and navigation at 200% on X11 and Wayland. GTK copied a file URI between windows under Xvfb and headless Sway. Xvfb checked Escape and Sway checked cancellation outside a drop target, clipboard transfers and display changes. Private D-Bus services exercised BlueZ discovery, GATT reads and writes, and the Clipboard portal with granted, denied and revoked sessions. A 1 GiB transfer passed SHA-256 verification. | Physical BlueZ hardware, GNOME and Plasma prompts, compositor input and file managers. |
| macOS | Earlier native app builds included Bluetooth. The current Rust desktop code and adapters were checked for `aarch64-apple-darwin` and `x86_64-apple-darwin` with Objective-C notification compilation skipped. | Build and launch the current app on a Mac with CoreBluetooth and Finder. |

Two separately compiled engines on Windows and Linux paired, exchanged keyboard events and Unicode clipboard text, and transferred a nested directory in both directions. Each OS took the controller role over TCP and over a simulated BLE pipe with a 185-byte MTU. Both paths used loopback and isolated input and clipboard adapters. The file checks covered exact bytes, an empty file, Unicode paths and source preservation.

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
| `X-WL-GNOME` | Both roles on GNOME Wayland | `app-compiled` | `pending-validation` | [Linux desktop and portal tests](#desktop-builds-and-simulated-devices). GNOME testing is pending. | GF-WL |
| `X-WL-KDE` | Both roles on KDE Wayland | `app-compiled` | `pending-validation` | [Linux desktop and portal tests](#desktop-builds-and-simulated-devices). Plasma testing is pending. | GF-WL |
| `X-WL-CLIPCAPS` | The compositor reports only verified clipboard capabilities | `app-compiled` | `pending-validation` | Data-control (C1), the Clipboard portal (C2) with explicit access, or no clipboard (C3). [Test evidence](#desktop-builds-and-simulated-devices). | GF-WL |
| `X-LAN-MDNS` | mDNS on a physical LAN | `app-compiled` | `pending-validation` | The WS-80 V2 macOS ad hoc bundle was built (executable `e404f3b5…`). The 26/0/0 UI self-test used the older WS-60 build. L-12 awaits H-1b. mDNS with two physical devices is pending. | GF-LAN |
| `X-LAN-MCAST-BLOCKED` | Manual IP or hostname with multicast blocked | `app-compiled` | `pending-validation` | The WS-80 V2 macOS ad hoc bundle was built (executable `e404f3b5…`). The 26/0/0 UI self-test used the older WS-60 build. Automated tests verified manual IP and hostname entry (partial L-12 coverage). | GF-LAN |
| `X-LAN-CABLE` | Input release and recovery after cable or network disconnection | `app-compiled` | `pending-validation` | The WS-80 V2 macOS ad hoc bundle was built (executable `e404f3b5…`). The 26/0/0 UI self-test used the older WS-60 build. L-07 passed with SIGSTOP. Cable disconnect testing is pending. | GF-LAN |
| `X-MULTI-3` | One controller and at least three physical targets. Switch across edges A → B → C → D, relay clipboard content and files from B to C through the hub, broadcast to a subset, and handle a slow or disconnected target. | `app-compiled` | `pending-validation` | The WS-80 V2 macOS ad hoc bundle was built (executable `e404f3b5…`). The 26/0/0 UI self-test used the older WS-60 build. L-02 passed with one controller and three targets in a single process using fake adapters (L-02 in `docs/uji-lokal.md`). A run with three physical targets is pending. | GF-LAN |
| `X-TS-MAGICDNS` | MagicDNS | `app-compiled` | `pending-validation` | The WS-80 V2 macOS ad hoc bundle was built (executable `e404f3b5…`). The 26/0/0 UI self-test used the older WS-60 build. L-13 parsed `tailscale status --json`. It did not exercise tailnet traffic. | GF-TS |
| `X-TS-IP` | Tailnet IP addresses | `app-compiled` | `pending-validation` | The WS-80 V2 macOS ad hoc bundle was built (executable `e404f3b5…`). The 26/0/0 UI self-test used the older WS-60 build. L-13 parsed and bound to the tailnet IP of this Mac. It did not exercise tailnet traffic. | GF-TS |
| `X-TS-DIRECT` | Tailscale direct route | `app-compiled` | `pending-validation` | The WS-80 V2 macOS ad hoc bundle was built (executable `e404f3b5…`). The 26/0/0 UI self-test used the older WS-60 build. A test with two devices on the tailnet is pending. | GF-TS |
| `X-TS-RELAY` | Tailscale relay route (DERP or peer relay) | `app-compiled` | `pending-validation` | The WS-80 V2 macOS ad hoc bundle was built (executable `e404f3b5…`). The 26/0/0 UI self-test used the older WS-60 build. A test with two devices on the tailnet is pending. | GF-TS |
| `X-TS-PORT-DENIED` | Correct diagnostics when grants or a firewall block the port | `app-compiled` | `pending-validation` | The WS-80 V2 macOS ad hoc bundle was built (executable `e404f3b5…`). The 26/0/0 UI self-test used the older WS-60 build. Route diagnostics were tested without an active tailnet. | GF-TS |
| `X-LEASE-SLOW-TS` | Slow route lease measurements over Tailscale relay | `app-compiled` | `pending-validation` | The WS-80 V2 macOS ad hoc bundle was built (executable `e404f3b5…`). The 26/0/0 UI self-test used the older WS-60 build. L-02 simulated a slow route. Measurements on a Tailscale relay are pending. | GF-TS |
| `X-BLE-NOIP` | Bluetooth without IP for pairing, input, text, and files up to the limit | `app-compiled` | `pending-validation` | [Windows and Linux engines](#desktop-builds-and-simulated-devices) passed with a simulated pipe. The macOS H-2 radio smoke test is pending. | GF-BLE |
| `X-BLE-PLUS-IP` | Route selection when BLE and IP are both available | `app-compiled` | `pending-validation` | `platform/ble` passed cross-checks. Route selection was tested with a simulated link. The H-2 smoke test is pending. | GF-BLE |
| `X-LEASE-SLOW-BLE` | Slow route lease measurements over BLE | `app-compiled` | `pending-validation` | `platform/ble` passed cross-checks. The parameters were tested using a simulated link. Radio measurements are pending. | GF-BLE |
| `X-PERF-P95-LAN` | p95 ≤ 20 ms on wired LAN | `app-compiled` | `pending-validation` | L-14 passed on loopback on one Mac, with 0.7 ms p95 (WS-80 V2, debug build, L-14 threshold 5 ms). Wired LAN test evidence is pending. | GF-PERF |
| `X-PERF-P95-1GIB` | p95 ≤ 40 ms during a 1 GiB transfer | `app-compiled` | `pending-validation` | L-14 `--under-load` passed on loopback with 60,000 events, 0.2 ms p95, and 13.8 ms maximum during a 1 GiB transfer (WS-80 V2, L-14 threshold 10 ms). Wired LAN test evidence is pending. | GF-PERF |
| `X-PERF-RELEASE-CABLE` | Release in ≤ 2 s after cable disconnection or packet loss in one or both directions | `app-compiled` | `pending-validation` | L-07 passed with SIGSTOP in one `freeze.sh` run (WS-80 V2). Input was released in 468.3 ms, and local control returned in 894.2 ms (limit 2,000 ms). Cable disconnection and packet loss tests are pending. | GF-PERF |
| `X-PERF-SLOW-ROUTE` | Input latency on slow routes carrying large messages | `app-compiled` | `pending-validation` | The WS-80 V2 macOS ad hoc bundle was built (executable `e404f3b5…`). The 26/0/0 UI self-test used the older WS-60 build. L-02 and WS-74 simulated slow routes with a fake BLE link. Physical route testing is pending. | GF-PERF |
| `X-PERF-WIFI-TS` | Input latency on Wi-Fi (one access point) and Tailscale direct. The product owner records a p95 threshold before the run. Require p95 + ε ≤ threshold on both routes, zero missing or duplicate `seq` values, and zero `expired` events. | `app-compiled` | `pending-validation` | The WS-80 V2 macOS ad hoc bundle was built (executable `e404f3b5…`). The 26/0/0 UI self-test used the older WS-60 build. L-14 used loopback. Wi-Fi and Tailscale direct tests are pending. | GF-PERF (GF-PERF.6) |
| `X-KEY-LAYOUT` | Characters follow the target layout when layouts differ | `adapter-compiled` | `pending-validation` | The Windows x64 app and Linux adapters compiled. Cross-platform layout testing awaits GF-KEY. | GF-KEY |
| `X-KEY-IME` | IME | `adapter-compiled` | `pending-validation` | Cross-platform IME testing is pending. | GF-KEY |
| `X-KEY-DEADKEY` | Dead keys | `adapter-compiled` | `pending-validation` | Cross-platform dead key testing is pending. | GF-KEY |
| `X-KEY-ALTGR` | AltGr | `adapter-compiled` | `pending-validation` | Cross-platform AltGr testing is pending. | GF-KEY |
| `X-KEY-CTRLCMD` | Swap Ctrl and Cmd by target device | `adapter-compiled` | `pending-validation` | Unit tests cover Ctrl and Cmd swapping. Cross-platform testing is pending. | GF-KEY |
| `X-DRAG-macos-macos` | Native drag and drop from macOS to macOS | `not-implemented` | `pending-validation` | WS-75 stopped (Q-9 b). [Two-step copy](gerbang/GF-DRAG.md#two-step-copy) is available independently. | GF-DRAG |
| `X-DRAG-macos-windows` | Native drag and drop from macOS to Windows | `not-implemented` | `pending-validation` | WS-75 stopped (Q-9 b). [Two-step copy](gerbang/GF-DRAG.md#two-step-copy) is available independently. | GF-DRAG |
| `X-DRAG-macos-linux` | Native drag and drop from macOS to Linux | `not-implemented` | `pending-validation` | WS-75 stopped (Q-9 b). [Two-step copy](gerbang/GF-DRAG.md#two-step-copy) is available independently. | GF-DRAG |
| `X-DRAG-windows-macos` | Native drag and drop from Windows to macOS | `not-implemented` | `pending-validation` | WS-75 stopped (Q-9 b). [Two-step copy](gerbang/GF-DRAG.md#two-step-copy) is available independently. | GF-DRAG |
| `X-DRAG-windows-windows` | Native drag and drop from Windows to Windows | `not-implemented` | `pending-validation` | WS-75 stopped (Q-9 b). [Two-step copy](gerbang/GF-DRAG.md#two-step-copy) is available independently. | GF-DRAG |
| `X-DRAG-windows-linux` | Native drag and drop from Windows to Linux | `not-implemented` | `pending-validation` | WS-75 stopped (Q-9 b). [Two-step copy](gerbang/GF-DRAG.md#two-step-copy) is available independently. | GF-DRAG |
| `X-DRAG-linux-macos` | Native drag and drop from Linux to macOS | `not-implemented` | `pending-validation` | WS-75 stopped (Q-9 b). [Two-step copy](gerbang/GF-DRAG.md#two-step-copy) is available independently. | GF-DRAG |
| `X-DRAG-linux-windows` | Native drag and drop from Linux to Windows | `not-implemented` | `pending-validation` | WS-75 stopped (Q-9 b). [Two-step copy](gerbang/GF-DRAG.md#two-step-copy) is available independently. | GF-DRAG |
| `X-DRAG-linux-linux` | Native drag and drop from Linux to Linux | `not-implemented` | `pending-validation` | WS-75 stopped (Q-9 b). [Two-step copy](gerbang/GF-DRAG.md#two-step-copy) is available independently. | GF-DRAG |
| `X-DIST-WIN` | Signed Windows installer | `app-compiled` | `pending-validation` | An [x64 NSIS installer](#windows-x64-build-evidence) is available for per-user installation. Authenticode signing awaits H-DIST. | GF-DIST |
| `X-DIST-MAC` | macOS Developer ID signing and notarization | `app-compiled` | `pending-validation` | `desktop/packaging/build-macos-app.sh` built an ad hoc bundle. `sign-notarize.sh` and `tests/test-sign-notarize.sh` passed without Developer ID. Notarization awaits H-DIST. | GF-DIST |
| `X-DIST-LINUX` | Linux packages | `app-compiled` | `pending-validation` | Version 0.1.13 at `7a8c52e` produced Linux x64 test packages. Clean installation and upgrade still require GF-DIST.3. [Desktop packaging run](https://github.com/rutofui/Tetituts/actions/runs/47926782612) | GF-DIST |
| `X-DIST-UPGRADE` | Preserve pairing across an upgrade | `not-compiled` | `pending-validation` | Signed artifacts for two versions are unavailable. Testing covered `install-dev.sh --replace` in the development build only. | GF-DIST |
| `X-DIST-NOHOOKS` | Distribution build with test hooks disabled (`dev-hooks`) | `app-compiled` | `pending-validation` | `desktop/packaging/tests/test-dist.sh` passed locally on a build without `dev-hooks`. Hook names were absent from the executable, and `--self-test` was rejected. GF-DIST.4 and .5 on the distributed artifact are pending. | GF-DIST |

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

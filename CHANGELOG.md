# Changelog

All notable changes to Tetituts are documented in this file.

The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/). Tetituts is in early development; pre-release builds use test package numbers (`0.1.x`) ahead of signed production releases.

## [Unreleased]

### Changed
- **Clipboard directions** on Home and Sharing show which connected computers can send or receive text, including one-way permissions, paused sharing and idle connections.
- **First control session** highlights the part of the screen edge to cross. Follow the return arrow, change the placement or finish the trial later. Shared pointer is a separate experimental choice.
- **Devices and Settings** group permissions by purpose. The connection port stays under **Change connection port** until you need it.
- **Devices** distinguishes local connections, confirmed relays and slower routes. Round-trip estimates use existing keepalives. Copy diagnostics from Settings or the tray.
- **Local diagnostics** record event codes in two rotating files of up to 1 MiB each. Turn logging off in Settings at any time.
- **Engine diagnostics** retain the latest 64 screen-edge attempts in memory, without device identifiers, pointer coordinates or input content.
- **Screen switching** explains blocked edges and failed handoffs. When the window is hidden, system notifications also report switching and control failures.
- **Alpha scope.** Core testing covers mouse and keyboard control, clipboard text and file transfers on macOS and Windows x64 over LAN. [Physical validation remains pending](docs/matriks-kemampuan.md). Shared pointer, Broadcast, Bluetooth LE, Wayland and drag and drop are experimental and unverified on physical devices.
- **First-time pairing** starts on Home. Select multiple features on one computer and review the request on the other. Older builds and repeat pairings still support manual permission choices.
- **Display placement** now offers **Change position** after pairing. With one display on each of two connected computers, choose a side and select **Apply**.

### Fixed
- **Local network connections** get up to 1.5 seconds for discovery on startup when only a Tailscale address is available. Reconnecting also tries a saved private LAN address before Tailscale. Network settings distinguish a timeout before pairing from an expired code.
- **Clipboard text** already shared directly between two computers no longer gets sent a second time when the pointer crosses screens. This prevents a false rejection when both computers can control each other.
- **Canceling a cross-screen drag** discards the pending folder selection for that gesture, including a late answer from the file manager. A later gesture stays active.
- **Wayland** explains when the desktop needs an edge crossing before control or Broadcast can start. **Bluetooth** offers different recovery steps for search and incoming connection failures.
- **Diagnostics** displays its information icon in both themes.
- **Compact windows** keep clipboard directions, permission review and **Choose files** visible during a remote session with an older computer.
- **Reconnecting** tries a rediscovered LAN address before returning to a remembered Tailscale route.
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

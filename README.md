<h1 align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/brand/banner-dark.png">
    <img src="docs/brand/banner-light.png" alt="Tetituts" width="100%">
  </picture>
</h1>

<p align="center">
  <strong>One keyboard. One mouse. All&nbsp;your&nbsp;computers.</strong><br>
  Move across screens, share your clipboard and send files between computers.
</p>

<p align="center">
  <a href="https://github.com/rutofui/Tetituts/releases"><img src="docs/brand/src/download.svg" alt="Download Tetituts from GitHub Releases" width="212" height="46"></a><br>
  macOS · Windows x64 · Linux<br>
  <sub>Check release signatures and device testing status · <a href="docs/getting-started.md#download-and-verify">Verify your download</a></sub>
</p>

<p align="center">
  <a href="#quick-start">Quick start</a> ·
  <a href="docs/getting-started.md">Guide</a> ·
  <a href="CHANGELOG.md">Changelog</a>
</p>

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/brand/workspace-dark.png">
  <img src="docs/brand/workspace-light.png" alt="Tetituts Workspace with a MacBook Pro on the left controlling a Studio PC on the right over LAN. The outlined PC receives input." width="100%">
</picture>

## Quick start

Install the same version on both computers and connect them to the same local network. Use **A** for the computer with your keyboard and **B** for the one you want to control. On a Mac, allow Local Network access and check **Settings → System permissions** for input control.

1. On B, choose **Allow pairing for 60 seconds** in **Home**. On A, choose **Find nearby computers**, then **Pair** beside B.
2. Compare the six digits on both screens. Decline unexpected requests or mismatched codes. On A, select **Mouse & keyboard**, then **Codes match · Pair**. On B, review the request and choose **Codes match · Allow and pair**.
3. Follow the highlighted edge and cross back. To move B to a different side, choose **Change position** and **Apply**.

If your build shows pairing in **Devices**, follow the [earlier pairing steps](docs/getting-started.md#v0133-alpha-and-pairing-in-devices).

The outlined computer receives your input. Choose **Return to this computer** on A or **Take back control** on B. [More pairing options](docs/getting-started.md#pair-computers) · [Trouble connecting?](docs/troubleshooting.md#connect-two-computers)

## Features

- **Mouse and keyboard.** Find nearby computers or connect by address. Cross a screen edge or choose a computer on Home. [Control and recovery](docs/getting-started.md#mouse-and-keyboard)
- **Display layouts.** Arrange screens, undo or redo a move, and apply the layout. Reconnect a monitor to recall the arrangement for that setup. [How layouts work](docs/troubleshooting.md#switch-between-display-arrangements)
- **Clipboard.** Choose which devices can send or receive text. Pause sharing when you need to keep copies local. [Clipboard permissions](docs/troubleshooting.md#clipboard-sharing)
- **Files and folders.** Review the recipient and selection, track preparation and delivery, and resolve name conflicts in Sharing. [Send files](docs/getting-started.md#clipboard-and-files)
- **Shared pointer.** Use the keyboards and mice of paired Macs and Windows PCs with one visible pointer. [Set up Shared pointer](docs/getting-started.md#shared-pointer)
- **Broadcast.** Review which computers and displays will receive the same input before you start. [Broadcast controls](docs/getting-started.md#broadcast)
- **Connections and desktop integration.** Use LAN or an existing [Tailscale network](desktop/TAILSCALE.md). Enable Bluetooth LE, Wayland or drag and drop where available. [Device integrations](docs/getting-started.md#device-integrations)

Availability depends on each computer, desktop session, route and permissions. Before relying on a setup, check the [physical validation records](docs/matriks-kemampuan.md). A working build alone cannot establish how real hardware behaves.

## Compatibility

| Platform | Package | Before you start |
| --- | --- | --- |
| macOS | Universal DMG | Supports Apple silicon and Intel. Check input permissions on each Mac. |
| Windows x64 | Setup EXE | Requires WebView2. Windows may show an unknown publisher. |
| Linux x64 | AppImage or .deb | X11 is the default. Enable Wayland in Settings → General → Device integrations. |

[Get the installers](https://github.com/rutofui/Tetituts/releases) · [Platform limits and testing status](docs/matriks-kemampuan.md)

## Documentation and support

- [Installation, pairing and updates](docs/getting-started.md)
- [Device integrations](docs/getting-started.md#device-integrations) and [test builds](docs/getting-started.md#getting-a-test-build)
- [Troubleshooting](docs/troubleshooting.md) · [Discussions](https://github.com/rutofui/Tetituts/discussions) · [Report an issue](https://github.com/rutofui/Tetituts/issues/new/choose)

## Build from source

[![CI](https://github.com/rutofui/Tetituts/actions/workflows/ci.yml/badge.svg?branch=main)](https://github.com/rutofui/Tetituts/actions/workflows/ci.yml)
[![License: MIT](https://img.shields.io/badge/license-MIT-456579.svg)](LICENSE)

Install Rust and the [Tauri prerequisites](https://v2.tauri.app/start/prerequisites/), then run this command from the repository root.

```sh
cargo build --locked --manifest-path desktop/Cargo.toml
```

Explore the [Rust engine](src/), [desktop app](desktop/) and [platform adapters](platform/). The [contribution guide](CONTRIBUTING.md) covers testing and pull requests.

[Code of conduct](CODE_OF_CONDUCT.md) · [Security policy](SECURITY.md) · [MIT license](LICENSE)

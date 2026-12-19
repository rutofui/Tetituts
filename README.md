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
  macOS · Windows x64 · Linux&nbsp;(experimental)<br>
  <sub>Unsigned alpha builds · Physical validation pending · <a href="docs/getting-started.md#download-and-verify">Verify your download</a></sub>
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

1. **Install the same version** on both computers and connect them to the same local network. On a Mac, allow Local Network access and check **Settings → System permissions** for input control.
2. **Find the other computer.** On the computer you want to control, open **Home** and choose **Allow pairing for 60 seconds**. On the computer with your keyboard, choose **Find nearby computers**, then **Pair** next to the other computer’s name.
3. **Compare the six digits** on both screens. Decline unexpected requests or mismatched codes. On the computer with your keyboard, select **Mouse & keyboard**, optionally add **Clipboard** or **Files**, then choose **Codes match · Pair**. On the other computer, review the request and choose **Codes match · Allow and pair**. [Pairing on older builds or with more devices](docs/getting-started.md#pair-computers)
4. **Try the pointer.** Tetituts arranges the displays automatically. Move across the indicated edge and back. If the screens are on the wrong side, choose **Change position**, adjust the layout and select **Apply**.

The outlined computer receives your input. Choose **Return to this computer** to bring control back. [Trouble connecting?](docs/troubleshooting.md#connect-two-computers)

## Features

### Core alpha features

Start with two Macs or Windows x64 PCs on the same LAN. These are the primary test scenarios. [Physical validation is still pending](docs/matriks-kemampuan.md).

- **Mouse and keyboard.** Find computers nearby or connect by address. Cross a screen edge or choose a computer in Home. Save display layouts for different desks.
- **Clipboard.** Copy text on one computer and paste it on another. Choose which devices can send or receive text.
- **Files and folders.** Choose a recipient, review the offer and track progress in **Sharing**.

### Experimental features

[Shared pointer](docs/getting-started.md#shared-pointer), Broadcast, Bluetooth LE, Wayland and [drag and drop](docs/getting-started.md#experimental-features) are unverified on physical devices. Linux support is experimental. For testing over an existing Tailscale network, check the [route-specific limits](docs/matriks-kemampuan.md).

## Compatibility

| Platform | Package | Before you start |
| --- | --- | --- |
| macOS | Universal DMG | Supports Apple silicon and Intel. Check input permissions on each Mac. |
| Windows x64 | Setup EXE | Requires WebView2. Windows may show an unknown publisher. |
| Linux x64 | AppImage or .deb | Experimental. X11 is the default. Enable Wayland in Settings. |

[Get the installers](https://github.com/rutofui/Tetituts/releases) · [Platform limits and testing status](docs/matriks-kemampuan.md)

## Documentation and support

- [Installation, pairing and updates](docs/getting-started.md)
- [Experimental features](docs/getting-started.md#experimental-features) and [test builds](docs/getting-started.md#getting-a-test-build)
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

<img src="docs/brand/logo/tetituts-icon.svg" alt="" width="88">

# Tetituts

Share one keyboard and mouse across your computers. Tetituts also shares your clipboard and lets you send files between paired devices.

[![CI](https://github.com/rutofui/Tetituts/actions/workflows/ci.yml/badge.svg?branch=main)](https://github.com/rutofui/Tetituts/actions/workflows/ci.yml)
[Releases](https://github.com/rutofui/Tetituts/releases) · [Report an issue](https://github.com/rutofui/Tetituts/issues/new/choose) · [Contribute](CONTRIBUTING.md)

## What it does

- Move the pointer between paired computers by crossing a configured screen edge. Arrange their displays in **Layout**.
- Optionally share one pointer. With **Share one pointer across devices** on, a single cursor is visible across the paired computers, the mouse or trackpad of any of them moves it, and each keyboard types on the computer that shows the pointer. This mode is off by default and runs on macOS and Windows.
- Share clipboard content and send files with per-device permissions. Pairing prompts show a verification code to compare on both computers.
- Find devices on the local network, connect by address, or use an existing Tailscale network. Paired devices reconnect when reachable if automatic connection is enabled.
- Keep connections running when the window is closed. Reopen Tetituts from the macOS menu bar or Windows notification area.

## Install and pair

The current targets are **macOS** and **Windows x64**. Linux support is experimental. Tetituts is in early development, and some input, clipboard, and transfer scenarios still need verification on physical devices. [Platform and testing status](docs/matriks-kemampuan.md).

1. Run the same Tetituts version on both computers. Look for packages in [Releases](https://github.com/rutofui/Tetituts/releases), or follow the [packaging guide](desktop/packaging/README.md) to build from source.
2. On macOS, grant the Accessibility and Input Monitoring permissions requested for keyboard and mouse control. Allow Local Network access for LAN discovery. Windows requires WebView2. [System prerequisites](https://v2.tauri.app/start/prerequisites/).
3. On the receiving computer, open **Devices → Allow pairing**. On the other computer, select **Pair** next to the device and confirm that both pairing codes match.
4. Enable **Control other devices** in **Settings** on the computer with the keyboard and mouse. Arrange the displays in **Layout**, then move the pointer across the shared edge.
5. Optional: to share one pointer, turn on **Settings → Share one pointer across devices** on every computer. Pair every computer with every other one, and on each computer allow the others to control it. **Control other devices** is not required for this mode. The pointer starts on the computer whose mouse moves first, and it moves to another computer across the edges set in **Layout**. **Devices** and the tray menu show which computer has the pointer. To bring it to the computer you are sitting at, choose **Bring pointer here** or press the return shortcut. Linux does not support this mode yet. [Status and known limits](docs/matriks-kemampuan.md#shared-pointer-mode).

Signed release builds for macOS, Windows x64, and Linux x64 (AppImage) check for updates at startup. Install a new version from **Settings → App updates**. [Release and update setup](desktop/packaging/README.md#desktop-releases-and-updates).

## Build from source

Install Rust and the [Tauri prerequisites](https://v2.tauri.app/start/prerequisites/) for your platform, then run this from the repository root.

```sh
cargo build --locked --manifest-path desktop/Cargo.toml
```

The Rust engine is in [src/](src/). The Tauri application and web UI are in [desktop/](desktop/), and native keyboard, mouse, and clipboard adapters are in [platform/](platform/). The [contribution guide](CONTRIBUTING.md) lists test commands and how to submit changes. [Security policy](SECURITY.md) explains how to report vulnerabilities privately.

## License

Tetituts is available under the [MIT License](LICENSE).

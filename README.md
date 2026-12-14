<img src="docs/brand/logo/tetituts-icon.svg" alt="" width="88">

# Tetituts

Share one keyboard and mouse across your computers. Tetituts also shares your clipboard and lets you send files between paired devices.

[![CI](https://github.com/rutofui/Tetituts/actions/workflows/ci.yml/badge.svg?branch=main)](https://github.com/rutofui/Tetituts/actions/workflows/ci.yml)
[![Pre-release](https://img.shields.io/github/v/release/rutofui/Tetituts?include_prereleases&label=pre-release&color=805540)](https://github.com/rutofui/Tetituts/releases)
[![License: MIT](https://img.shields.io/badge/license-MIT-456579.svg)](LICENSE)
[![Platforms](https://img.shields.io/badge/platforms-macOS%20%7C%20Windows%20%7C%20Linux%20(exp.)-635e59.svg)](docs/matriks-kemampuan.md)

[Releases](https://github.com/rutofui/Tetituts/releases) · [Changelog](CHANGELOG.md) · [Discussions](https://github.com/rutofui/Tetituts/discussions) · [Report an issue](https://github.com/rutofui/Tetituts/issues/new/choose) · [Contribute](CONTRIBUTING.md) · [Code of Conduct](CODE_OF_CONDUCT.md)

## What it does

- Move the pointer between paired computers by crossing a configured screen edge. Arrange their displays in **Workspace → Arrange displays**. Adaptive Layout Profiles remember separate arrangements for the laptop screen, an external monitor, and extended displays. Select **Apply** after arranging each setup.
- Optionally share one pointer. With **Share one pointer across devices** on, a single cursor is visible across the paired computers, the mouse or trackpad of any of them moves it, and each keyboard types on the computer that shows the pointer. This mode is off by default and runs on macOS and Windows.
- Share clipboard content and send files with per-device permissions. Check **Sharing** for each connected computer’s clipboard permissions. A controller is optional for text sharing. Pairing prompts show a verification code to compare on both computers.
- Find devices on the local network, connect by address, use an existing Tailscale network or opt into Bluetooth LE. Paired devices reconnect when reachable if automatic connection is enabled.
- Keep connections running from the macOS menu bar or the Windows notification area. On a Linux desktop without a system tray, leave the window open to keep sharing. Closing it quits Tetituts.

## Install and pair

The current targets are **macOS** and **Windows x64**. Linux support is experimental. Tetituts is in early development, and some input, clipboard, and transfer scenarios still need verification on physical devices. [Platform and testing status](docs/matriks-kemampuan.md).

1. Install the same version on both computers. Download the macOS DMG, Windows x64 installer, or experimental Linux x64 packages from [GitHub Releases](https://github.com/rutofui/Tetituts/releases) (currently published as unsigned pre-releases) or grab the latest commit build from Actions. [Get a test build](#getting-a-test-build)
2. Windows requires WebView2. On macOS, allow Local Network access for LAN discovery. For mouse and keyboard control, check **Settings → System permissions** on each Mac. File sharing alone does not require input access. [System prerequisites](https://v2.tauri.app/start/prerequisites/).
3. Open **Workspace → Devices** on both computers and choose **Add device** if you already have a pair. On the receiver choose **Allow pairing on this computer**. On the other computer, select **Pair** next to the receiver. Compare the six digits on both screens. Decline unexpected requests and mismatches.
4. Select the intended use on each computer and review its permissions before choosing **Codes match · Pair**. For example, **Files only** allows the initiator to send and the receiver to accept file offers. **Pair only** starts a new pairing without granting access.
5. For classic control, choose **Mouse & keyboard**. Check **Settings → General → Control other devices** on the source and the control permission on the receiver. Open **Workspace → Arrange displays** to place screens. On **Home**, selecting a computer shows its details. Choose **Control** with the desired name to switch, or move across an edge you connected. The outlined computer receives input. Use **Return to this computer** to come back.
6. To share one pointer, enable **Settings → General → Share one pointer across devices** on every computer. Pair every computer with every other one and allow control in both directions. The first mouse movement determines the starting computer. Use **Bring pointer here** to bring the pointer back. Shared pointer works without the classic controller role. [Supported platforms and limits](docs/matriks-kemampuan.md#shared-pointer-mode).
7. For text sharing from one computer to another, let the receiver read the source clipboard and let the source write to the receiver clipboard in **Workspace → Devices**. To share both ways, grant the reverse permissions too. Check the scope or pause in **Sharing**. For file offers, choose the recipient explicitly before sending. [Clipboard sharing details](docs/troubleshooting.md#clipboard-sharing).

### Experimental features

Open **Settings → General → Experimental features**, choose the features you need and save. New profiles start with all three off. Standard desktop builds include the adapters. The available switches depend on the running OS and desktop session.

| Feature | How to use it |
|---|---|
| **Bluetooth** on macOS, Windows and Linux | Enable it on both computers. Allow Bluetooth access and open the receiver's pairing window. On the other computer choose **Settings → Network → Bluetooth → Find devices**. Compare the six digits before pairing. Saving the switch starts or stops Bluetooth without restarting. |
| **Drag files between devices** on macOS, Windows, X11 and Wayland | Drop files or folders onto a computer in **Home** or **Sharing**. Check the destination and choose **Send files**. The receiver can enable the same switch and drag a saved item from **Sharing** into a local folder to make a copy. These are two separate gestures. |
| **Wayland** in a Linux Wayland session | Save, choose **Restart Tetituts**, then respond to the desktop permission prompts. Check input and clipboard availability under the switch. File transfers still work when the desktop denies input or clipboard access. |

Physical-device testing is pending. See [troubleshooting](docs/troubleshooting.md#experimental-features) for radio roles, permissions and recovery.

### Getting a test build

Pre-release packages are published under [GitHub Releases](https://github.com/rutofui/Tetituts/releases). To test a newer commit on `main`, sign in to GitHub and open the latest successful **Desktop test packages** run (older runs were named **Desktop release**). Under **Artifacts**, download the ZIP for your platform and extract it. Use the same version on both computers, or build a specific commit from source. [Desktop package runs](https://github.com/rutofui/Tetituts/actions/workflows/desktop-release.yml)

| Artifact suffix | What to open |
|---|---|
| `universal-apple-darwin` | Open the DMG and copy Tetituts to Applications. The ad hoc test signature can cause macOS to ask for input permissions again after an upgrade. |
| `x86_64-pc-windows-msvc` | Run the x64 setup EXE. Windows test packages may show an unknown publisher. |
| `x86_64-unknown-linux-gnu` | Make the AppImage executable and launch it, or install the matching `.deb` with your package manager. Tetituts detects the active session. For Wayland, enable the backend in Settings. |

For a public pre-release, download `SHA256SUMS.txt` from the same release as the installer. Compare the matching line with `Get-FileHash <file> -Algorithm SHA256` in PowerShell, `shasum -a 256 <file>` on macOS or `sha256sum <file>` on Linux. A matching hash verifies the download. These test builds still lack production signing.

To download all four installers and their checksums together, [use ORAS to pull the public GitHub Packages artifact](desktop/packaging/README.md#desktop-pre-release-mirror). No login is required.

Download another build to update a test package. On macOS and Windows releases that include the updater, open **Settings → General → App updates**. For a manual Windows update, quit Tetituts and run the approved installer for the new version. On Linux, replace the experimental AppImage or upgrade the `.deb` through your package manager. To stop Tetituts before switching builds, choose **Quit** from its tray or menu-bar icon. [Troubleshooting and upgrade recovery](docs/troubleshooting.md) · [Release and update setup](desktop/packaging/README.md#desktop-releases-and-updates)

## Build from source

Install Rust and the [Tauri prerequisites](https://v2.tauri.app/start/prerequisites/) for your platform, then run this from the repository root.

```sh
cargo build --locked --manifest-path desktop/Cargo.toml
```

The Rust engine is in [src/](src/). The Tauri application and web UI are in [desktop/](desktop/), and native keyboard, mouse, and clipboard adapters are in [platform/](platform/). The [contribution guide](CONTRIBUTING.md) lists test commands and how to submit changes. See the [changelog](CHANGELOG.md) for recent changes, the [code of conduct](CODE_OF_CONDUCT.md) for community expectations, and the [security policy](SECURITY.md) for private vulnerability reporting.

## License

Tetituts is available under the [MIT License](LICENSE).

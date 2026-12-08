# Contributing to Tetituts

Tetituts currently prioritizes desktop stability on macOS and Windows x64. Linux is experimental. Bug reports, fixes, documentation, and test results from physical devices are welcome.

## Open an issue

Search existing issues first. Describe the result you expected, what happened, and the shortest steps to reproduce it. For problems between devices, include the Tetituts and OS versions on both devices, which one controls the other, and the connection type. Screen arrangement, display scaling, and keyboard layout can matter for input issues. [Open the issue chooser](https://github.com/rutofui/Tetituts/issues/new/choose).

Include the time and time zone, the action that failed, and how often it failed. For example, “14:20 UTC, Mac to Windows over wired LAN, input returned locally in 1 of 3 attempts after disconnecting.” For test packages include the Actions run or commit for each computer. Attachments are optional. Remove credentials, pairing codes, device names, addresses, file paths, clipboard contents and typed text. Use the private reporting process for suspected vulnerabilities. [Troubleshooting](docs/troubleshooting.md) · [Security policy](SECURITY.md)

## Build and test

Install Rust with `rustup` and Node.js 22 or later. On macOS, install Xcode Command Line Tools. On Windows, use the MSVC Rust toolchain, Microsoft C++ Build Tools, and WebView2. [Tauri prerequisites](https://v2.tauri.app/start/prerequisites/).

Run these commands from the repository root.

```sh
cargo build --locked --manifest-path desktop/Cargo.toml
cargo test --locked --all-targets -- --test-threads=1
cargo test --locked --manifest-path desktop/Cargo.toml -- --test-threads=1
node --test --test-concurrency=1 "desktop/ui-tests/*.test.mjs"
cargo fmt --check
cargo fmt --check --manifest-path desktop/Cargo.toml
```

For platform changes, run `cargo test --locked --manifest-path platform/macos/Cargo.toml -- --test-threads=1` on macOS or `cargo test --locked --manifest-path platform/windows/Cargo.toml -- --test-threads=1` on Windows. On macOS, use the development bundle for tests that need system permissions. [Desktop packaging and permissions](desktop/packaging/README.md).

The full local suite includes four quantitative link tests for latency and socket queues. Shared GitHub runners can introduce scheduling delays that affect these measurements. The automatic CI run keeps the functional link tests enabled. To collect the four measurements in Actions, run **CI** manually with **Include link latency and queue measurements** checked.

For input, clipboard, pairing, or transfer changes, test on two physical devices if available. Record the OS versions, connection type, direction, and result. Note where your verification used a simulated peer, cross-compilation, or a single machine. [Hardware test procedures](docs/gerbang/README.md).

## Open a pull request

Create a branch from `main`. Keep each pull request focused and describe the behavior it changes. Link the associated issue if there is one. Include the commands you ran, their results, and any manual checks still needed.

# Contributing to Tetituts

Tetituts targets macOS, Windows x64 and Linux. Check the [capability matrix](docs/matriks-kemampuan.md) for platform coverage and the physical evidence still needed. Bug reports, fixes, documentation, and test results from physical devices are welcome.

## Open an issue

Search existing issues first. Describe the result you expected, what happened, and the shortest steps to reproduce it. For problems between devices, include the Tetituts and OS versions on both devices, which one controls the other, and the connection type. Screen arrangement, display scaling, and keyboard layout can matter for input issues. [Open the issue chooser](https://github.com/rutofui/Tetituts/issues/new/choose).

Include the time and time zone, the action that failed, and how often it failed. For example, “14:20 UTC, Mac to Windows over wired LAN, input returned locally in 1 of 3 attempts after disconnecting.” For test packages include the Actions run or commit for each computer. Attachments are optional. Remove credentials, pairing codes, device names, addresses, file paths, clipboard contents and typed text. Use the private reporting process for suspected vulnerabilities. [Troubleshooting](docs/troubleshooting.md) · [Security policy](SECURITY.md)

## Find the code for a change

Write new comments and documentation in English. Translate older comments as you work on the surrounding code. The [documentation index](docs/README.md) explains the original Indonesian paths.

Start with the [contracts](docs/kontrak/README.md) when changing a port, an IPC payload or the network protocol. The table points to the code that owns each decision.

| Change | Start here |
| --- | --- |
| Platform support | [Ports](src/ports.rs) validate capture settings. [Fallback adapters](src/ports/fallback.rs) implement unavailable capabilities. Each [platform](platform) supplies its native adapters. |
| Engine commands and state | [The actor](src/engine/mod.rs) owns the event loop. [Commands](src/engine/commands.rs) dispatch requests, [lifecycle](src/engine/lifecycle.rs) coordinates restarts and updates, and [snapshots](src/engine/snapshots.rs) expose state. |
| Connections | [Networking](src/engine/net.rs) manages sessions. [Listening](src/engine/net/listener.rs), [dialing](src/engine/net/dial.rs) and [pairing](src/engine/net/pair_link.rs) own their respective workers. |
| Threads that carry input | [Priority](src/priority.rs) starts the capture, control, session and link threads above normal priority. File, discovery and connection workers stay at normal priority. |
| Pointer and keyboard routing | [The router](src/router.rs) owns focus. [Geometry](src/router/geometry.rs) selects destinations, [switching](src/router/switching.rs) handles handoffs and [broadcast](src/router/broadcast.rs) tracks members. |
| Display layouts | [Synchronization](src/layout_sync.rs) ranks layouts and converts them for the network. [Reconciliation](src/layout_sync/reconcile.rs) arranges devices and merges layouts from peers using the [placement rules](src/layout_sync/placement.rs). The desktop [checks each reply](desktop/ui/lib/layout-validation.js) before the editor uses it. |
| File and clipboard sharing | [The engine](src/engine/sharing/xfer/offers.rs) checks the route, clipboard request and local folder selection. [The transfer manager](src/transfer_mgr/offers.rs) validates permissions, [manifests](src/transfer_manifest.rs) and capacity. [Data channels](src/engine/sharing/xfer/channel.rs) handle pacing and progress. [Worker results](src/engine/sharing/xfer/jobs.rs) are checked against the current session and attempt. [Clipboard progress](src/clip_sync/progress.rs) tracks network transfers. |
| Received files | [The receiver](src/transfer_storage/receiver.rs) verifies chunks and publishes entries through the [Windows](src/transfer_storage/windows.rs) and [Unix](src/transfer_storage/unix.rs) staging implementations. [The clipboard cache](src/transfer_storage/cache.rs) owns quotas and eviction. |
| Desktop commands | [IPC helpers](desktop/src/ipc.rs) validate and serialize values. [Support](desktop/src/support.rs) derives the capability matrix. [Lifecycle permits](desktop/src/lifecycle.rs) release the engine reservation if a restart or update stops early. |
| Desktop UI | [Panels](desktop/ui/panels) own DOM events and rendering. [Settings](desktop/ui/lib/settings.js), [transfers](desktop/ui/lib/transfers.js) and [addresses](desktop/ui/lib/addresses.js) can be tested directly with Node.js. |
| Sharing panel | [The panel](desktop/ui/panels/transfer.js) coordinates the transfer list and keyboard focus. [File selection and review](desktop/ui/panels/transfer/send.js) and [clipboard controls](desktop/ui/panels/transfer/clipboard.js) manage their own pending requests. |
| Settings panel | [The panel](desktop/ui/panels/settings.js) owns the form and saving. [App updates](desktop/ui/panels/settings/updates.js) and [diagnostics](desktop/ui/panels/settings/diagnostics.js) manage their own requests. |

### Words in the interface

The interface is in English. Use one word for one thing, in the UI and in the messages the engine sends to it. `desktop/ui-tests/wording.test.mjs` rejects the words on the right.

| Thing | Say | Not |
| --- | --- | --- |
| A machine that runs Tetituts | computer | device, except in **Devices**, the name of the page |
| What one computer lets another do | access | permissions |
| What the operating system lets Tetituts do | system permissions | permissions on its own |
| One pointer for all computers | shared pointer | share one pointer across devices |
| Setting up a computer for the first time | connect a computer | add a device, pair a device, nearby devices, allow pairing |

“Pairing” and “paired” are for the code comparison and the saved relationship it creates. In a sentence, “this computer” is always the one the person is looking at.

### Styles and help in the interface

- Take sizes, spacing, radii and colors from the tokens at the top of [the base styles](desktop/ui/style/base.css). Reuse `ui-primary`, `ui-switch`, `ui-badge`, `ui-rows` and `ui-empty` from the same file before you add a class. `desktop/ui-tests/style.test.mjs` rejects raw values, unused tokens and low contrast.
- A switch or list in Settings saves on its own as soon as it changes. A text field or shortcut has its own **Save** and **Cancel**.
- **Get help** shows [the troubleshooting guide](docs/troubleshooting.md) from the same build. Write one `###` heading for each problem, in the words the app uses. `desktop/ui-tests/help.test.mjs` checks that linked topics exist and that every control named in bold is still in the app.

## Build and test

Install Rust with `rustup` and Node.js 22 or later. On macOS, install Xcode Command Line Tools. On Windows, use the MSVC Rust toolchain, Microsoft C++ Build Tools, and WebView2. [Tauri prerequisites](https://v2.tauri.app/start/prerequisites/).

Run these commands from the repository root.

```sh
cargo build --locked --manifest-path desktop/Cargo.toml
cargo test --locked --all-targets -- --test-threads=1
cargo check --locked --lib --no-default-features
cargo check --locked --lib --no-default-features --features testkit
cargo test --locked --manifest-path desktop/Cargo.toml -- --test-threads=1
node --test --test-concurrency=1 "desktop/ui-tests/*.test.mjs"
cargo fmt --check
cargo fmt --check --manifest-path desktop/Cargo.toml
```

After a dependency change, run `cargo audit --file` on each changed `Cargo.lock` from the repository root. [Dependency advisories](.github/workflows/advisories.yml) repeats this check every day. Give a reason for each entry in the [ignore list](.cargo/audit.toml).

CI also runs the desktop UI with simulated devices and IPC on WebView2, WebKitGTK and macOS WebKit. The tests verify device selection, cancellation and feature availability. The executable for this check uses `--features dev-hooks`. On Linux, run `python3 -B desktop/ui-tests/wayland.py` after this build to check the WebView at 200% on a wide headless Sway display. Build again without that flag before using the app with real devices.

For platform changes, run `cargo test --locked --manifest-path platform/macos/Cargo.toml -- --test-threads=1` on macOS or `cargo test --locked --manifest-path platform/windows/Cargo.toml -- --test-threads=1` on Windows. On macOS, use the development bundle for tests that need system permissions. [Desktop packaging and permissions](desktop/packaging/README.md).

### Optional backends

The desktop defaults include `ble` on all three platforms and `wayland` on Linux. The saved profile controls use of each adapter. Keep the switches off for ordinary smoke tests. Check the reduced builds as well.

```sh
cargo check --locked --manifest-path desktop/Cargo.toml --no-default-features --all-targets
cargo check --locked --manifest-path desktop/Cargo.toml --no-default-features --features ble --all-targets
cargo test --locked --manifest-path platform/ble/Cargo.toml -- --test-threads=1
cargo test --locked --test ble_link -- --test-threads=1
```

On Ubuntu 24.04, install the Tauri development libraries and Xvfb packages listed in [CI](.github/workflows/ci.yml). Run the following command on an isolated virtual display. It includes GTK file copy and Escape, a private D-Bus service for the Clipboard portal and tests that deliberately pause the X server. Keep the display separate from any interactive desktop.

```sh
cargo check --locked --manifest-path desktop/Cargo.toml --no-default-features --features wayland --all-targets
XDG_SESSION_TYPE=x11 GDK_BACKEND=x11 NO_AT_BRIDGE=1 \
  xvfb-run -a -s "-noreset -screen 0 1920x1080x24" \
  cargo test --locked --manifest-path platform/linux/Cargo.toml --all-features --lib -- \
  --include-ignored --test-threads=1
```

With `dbus-daemon` installed, check Bluetooth discovery, signal changes, power loss, GATT subscriptions and re-registration. The test starts a private bus with a simulated BlueZ service and leaves the system radio alone.

```sh
cargo test --locked --manifest-path platform/ble/Cargo.toml --lib private_bluez -- --ignored --test-threads=1
```

With `sway` and `wl-clipboard` installed, run this check as an unprivileged user. It creates a temporary headless compositor, checks GTK drag and cancellation on the isolated seat, verifies monitor geometry and exchanges text and file URLs between two clients. It never connects to the interactive desktop.

```sh
cargo test --locked --manifest-path platform/linux/Cargo.toml --all-features \
  --test wayland_desktop -- --ignored --test-threads=1
```

### Physical and performance checks

Use the [UI and UX test guide](docs/uji-ui-ux.md) for acceptance scenarios, accessibility checks and user testing. The [archive](docs/uji-ui-ux.md#arsip) links to earlier audits, screenshots and prototypes.

The full local suite includes four quantitative link tests for latency and socket queues. Shared GitHub runners can introduce scheduling delays that affect these measurements. The automatic CI run keeps the functional link tests enabled. To collect the four measurements in Actions, run **CI** manually with **Include link latency and queue measurements** checked.

### Large transfers and sustained sessions

These opt-in loopback tests use temporary files and can take several minutes. Leave several GiB free. The first compares SHA-256 digests after transferring 1 GiB. The second runs on Windows and macOS. It alternates control between two peers for 240 rounds, transfers 240 MiB, and checks clipboard and keyboard delivery. It also refuses eight data connections and checks that the original session survives.

```sh
cargo test --locked --release --test engine_sharing -- --ignored --exact one_gib_transfer_hash_matches_source --nocapture --test-threads=1
cargo test --locked --test engine_shared -- --ignored --exact traffic::sustained_shared_traffic --nocapture --test-threads=1
```

On Linux, use two headless peers and a recording sink to check input order, delays during a separate 1 GiB transfer, and release of held controls when either process freezes. Run the following commands in an isolated test environment with Python 3. They use a development build with scripted input. Keep it separate from distribution packages.

```sh
cargo build --locked --release --example headless_peer --features dev-hooks
export HEADLESS_PEER="$PWD/target/release/examples/headless_peer"
python3 -B -m unittest discover -s scripts/local -p test_lat.py
sh scripts/local/latency.sh --report idle.txt
sh scripts/local/latency.sh --under-load --report loaded.txt
sh scripts/local/freeze.sh --report freeze.txt
sh scripts/local/pair-restart.sh --report restart.txt
```

For a one-hour session, run `sh scripts/local/latency.sh --soak --report soak.txt`. The test requires at least an hour between the first and last input, with 100 events per second. Check `keyboard_order` and the sequence and latency fields. Add `--under-load` for one concurrent 1 GiB transfer. Loaded runs require the published copy to match the source hash. Recording writes are part of these measurements. Use `--logs DIR` to preserve the timing logs.

### Physical verification

For input, clipboard, pairing, or transfer changes, test on two physical devices if available. Record the OS versions, connection type, direction, and result. Note where your verification used a simulated peer, cross-compilation, or a single machine. [Hardware test procedures](docs/gerbang/README.md).

## Open a pull request

Create a branch from `main`. Keep each pull request focused and describe the behavior it changes. Link the associated issue if there is one. Include the commands you ran, their results, and any manual checks still needed.

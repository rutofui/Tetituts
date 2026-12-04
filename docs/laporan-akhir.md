# Tetituts final report (WS-80, wave 6)

This report records the verification state on 2026-12-01. The baseline was HEAD `e45235f` (wave 5 of orchestration) plus WS-80 changes across 47 files. The coordinator committed them as `51ded94` and merged them in `74f0394`. Tests ran on one Apple Silicon Mac with macOS 27.3. All resource-intensive commands ran through `jalankan-aman.sh`. The report was written from existing logs. Fix 1, from the WS-80 review in section 10, reran affected tests and saved logs under `RUN/rincian/WS-80-verifikasi/fix1/`. `RUN` denotes the local coordination and log directory, `<folder-log-lokal>`.

Status labels in the prose and tables use their English equivalents. Historical script output, identifiers, and log paths retain the values recorded at the time.

## 1. Summary and DS-L status

**DS-L remained incomplete. This report covers partial local verification.**

Ten of the 18 required L items had yet to pass.

| Item | Status | Manual step |
|---|---|---|
| L-03 | `blocked-on-manual-step (H-3)` | H-3 remains for the UI portion. The automated portion passed. |
| L-04 | `blocked-on-manual-step (H-1a, H-1b)` | H-1a, H-1b |
| L-05 | `blocked-on-manual-step (H-1a, H-1b, H-3)` | H-1a, H-1b, H-3 |
| L-06 | `blocked-on-manual-step (H-1a, H-1b, H-3)` | H-1a, H-1b, H-3 |
| L-08 | `blocked-on-manual-step (H-3, H-1b)` | H-1b, H-3 |
| L-09 | `blocked-on-manual-step (H-1b)` | H-1b |
| L-11 | `blocked-on-manual-step (H-3, H-1b)` | H-1b, H-3 |
| L-12 | `blocked-on-manual-step (H-1b)` | H-1b |
| L-15 | `blocked-on-manual-step (H-3, H-1b)` | H-1b, H-3 |
| L-18 | `blocked-on-manual-step (H-1a, H-1b, H-4)` | H-1a, H-1b, H-4 |

Eight items passed: L-01, L-02, L-07, L-10, L-13, L-14, L-16, and L-17. Zero items failed. All blocked items also require H-3b after their listed manual steps because the macOS path changed after G-4 (section 3).

- No physical gate (GF-*) passed. The project claimed no support for any OS, role, feature, or route (sections 4 and 5).
- Q-10 used option (b). At least one direction of cross-OS native drag and drop must pass GF-DRAG before release to other users. Native drag and drop remains `not-implemented` on every OS after WS-75 stopped, so **an external release remained blocked**. The drop zone is a temporary substitute for the requested cross-screen drag and drop.
- Windows, Linux (X11 and Wayland), and Bluetooth remained outside the support claims. Their adapters were cross-checked (`adapter-compiled`) and physical validation remained pending (`pending-validation`). Neither the Windows nor Linux desktop application had been built.
- The final adversarial review in `RUN/rincian/WS-80-review-akhir.md` found no critical or high-severity issues. Tests covered the fixes for R-1 and R-2 (`RUN/rincian/WS-80-S-F.md`). Fix 1 resolved R-5 for both new and existing peers, covered by `engine::tests::failed_pairing_save_restores_manual_addresses`. R-3 became a K-2 contract erratum and R-4 became a documented limitation (section 7).

## 2. Workstream status

The first-line STATUS entries in `RUN/laporan-WS-<nn>.md` and the reviews in `RUN/review-WS-<nn>*.md` are the sources. Every workstream that ran passed adversarial review after fixes. The notes list remaining work dependent on manual steps or physical devices.

| WS | Status | Notes | Reference |
|---|---|---|---|
| WS-00 | Complete | Baseline and core contract | `laporan-WS-00.md` |
| WS-01 | Complete | Platform crate scaffolding | `laporan-WS-01.md` |
| WS-02 | Complete | Desktop scaffolding and UI relocation | `laporan-WS-02.md` |
| WS-03 | Complete | The ad-hoc path and test identity were verified. The `--identity "Tetituts Local Dev"` path remains blocked on H-1a. | `laporan-WS-03.md` |
| WS-04 | Complete | Thin end-to-end slice and tag `kontrak-beku` | `laporan-WS-04.md` |
| WS-10 | Complete | Multi-peer transport and trust store | `laporan-WS-10.md` |
| WS-11 | Complete | Six-digit pairing | `laporan-WS-11.md` |
| WS-12 | Complete | I/O-free lease logic and link multiplexing | `laporan-WS-12.md` |
| WS-13 | Complete | Router, layout, and Broadcast | `laporan-WS-13.md` |
| WS-14 | Complete | Clipboard synchronization | `laporan-WS-14.md` |
| WS-15 | Complete | Transfer manager | `laporan-WS-15.md` |
| WS-16 | Complete | Discovery, Tailscale, and route diagnostics | `laporan-WS-16.md` |
| WS-20 | Complete for pure logic | Tests requiring permissions await H-1a and H-1b. | `laporan-WS-20.md` |
| WS-21 | Complete for tests without permissions | Clipboard self-test from the signed bundle awaits H-1a and H-1b. | `laporan-WS-21.md` |
| WS-30 | Complete | Engine, sessions, networking, control, and Broadcast | `laporan-WS-30.md` |
| WS-31 | Complete for hooks | The coordinator handled the `src/engine/mod.rs` patch ticket in G3. | `laporan-WS-31.md` |
| WS-40 | Complete | Desktop runtime | `laporan-WS-40.md` |
| WS-50 | Complete | Devices UI, pairing, and permission onboarding | `laporan-WS-50.md` |
| WS-51 | Complete | Multi-device layout UI | `laporan-WS-51.md` |
| WS-52 | Complete | Transfer UI, drop zone, clipboard, and Broadcast | `laporan-WS-52.md` |
| WS-53 | Complete | Manual connections, Tailscale, and settings UI | `laporan-WS-53.md` |
| WS-60 | Complete | Local verification. DS-L remained incomplete due to manual blockers. | `laporan-WS-60.md`, `docs/uji-lokal.md` |
| WS-70 | Complete | Windows adapter compiled. GF-WIN remains pending. | `laporan-WS-70.md` |
| WS-71 | Complete | Linux X11 adapter compiled. GF-X11 remains pending. Xvfb in Docker does not count as L evidence. | `laporan-WS-71.md` |
| WS-72 | Complete | Linux Wayland adapter compiled. GF-WL remains pending. | `laporan-WS-72.md` |
| WS-74 | Complete | BLE core layer ran over a simulated link and adapters compiled. The macOS smoke test awaits H-2. | `laporan-WS-74.md` |
| WS-75 | Complete for tests without permissions. Experiment stopped. | H-4 remained pending and the default decision was to stop. L-18 is `blocked-on-manual-step (H-4)`. | `laporan-WS-75.md`, `docs/spike-drag-macos.md` |
| WS-76 | Did not run | Required WS-75 to continue. WS-75 stopped. | — |
| WS-77 | Complete for local work | CI and bundler files were written and had yet to run (Q-2). `test-dist.sh` passed. Signing awaits H-DIST. | `laporan-WS-77.md` |
| WS-78 | Complete | 11 gate runbooks and the matrix structure | `laporan-WS-78.md` |
| WS-79 | Did not run | Deferred pending hardware and Q-9. Q-9 was treated as (b) because WS-75 stopped. | — |
| WS-80 | Complete and uncommitted at the time of writing | This report. Obligations in `RUN/rincian/WS-80-kewajiban-status.md` and subtask status in `RUN/status-WS-80.md`. | `RUN/laporan-WS-80.md` (written by Opus) |

## 3. L item status

The plan uses `passed`, `failed`, `blocked-on-manual-step (H-n)`, `deferred (Q-n)`, and `not-implemented`. G-5 ran under Q-3, so L-16 was assessed in full.

### 3.1 Build comparison with WS-60 (H-3b)

The report's HEAD was `e45235f` plus working changes. WS-60 had tested `5f8d14d` plus working changes. `git diff --stat 5f8d14d -- platform/macos desktop/src src/engine` showed 10 files, 1637 insertions, and 97 deletions across `desktop/src/{cmd_net,cmd_state,runtime}.rs`, `platform/macos/src/{capture,permissions}.rs`, `platform/macos/tests/system_permissions.rs`, and `src/engine/{control,mod,net,sharing}.rs`. **The macOS path changed after G-4.** Because the hashes differ from WS-60, its manual evidence does not apply to this build. See `RUN/rincian/WS-80-V2.md`.

| Artifact | SHA-256 for this build (WS-80, 2026-12-01) | WS-60 notes |
|---|---|---|
| Release binary `dist-release` without dev-hooks | `6cfdd01c185a0932ef22b2aa834a9b1871e70215fe7833744930e3f1a575a2f7`. `strings` found zero hook markers. | WS-60 did not measure it. |
| Dev-hooks debug binary `devhooks-debug` | `a092a3bee2ebd55835c91ac5f9b5b1bab0a0c12b6c0433fa38e5e1ca25953986`. Three hook markers. | `c741772d…`, later rebuilt as `bbae86ee…` |
| Executable inside the ad-hoc bundle | `e404f3b57fb90090f68fcc2eaf42fba49b94543ab95b30b0c8db4e21db4ad7d1`. `codesign -dv` reported `Identifier=local.tetituts.desktop`, arm64, `flags=0x2(adhoc)`, and no TeamIdentifier. | `a203383d…` (UI self-test), `7d6d9b49…` (last `--check`) |

Manual L items affected by the macOS changes remained blocked and gained H-3b as a prerequisite. Automated items were measured again on this build (section 3.2). All items that passed in WS-60 retained their status.

### 3.2 Item results

| Item | Status | Evidence and measured results | WS-60 comparison and remaining work |
|---|---|---|---|
| L-01 | `passed` | Every command in the regression section returned `rc=0` (`RUN/rincian/WS-80-verifikasi/ringkasan.md`). Core tests recorded 987 passed, 0 failed, and 2 ignored after S-F (982 before S-F, 989 after Fix 1). `one_gib` passed once. Platform tests passed on macOS (172 plus 2 ignored), Windows (92), Linux (85), and BLE (17). Clippy was clean in every crate. Cross-checks passed for Windows, Linux with and without `wayland`, and BLE. Desktop tests passed 110 without features and 129 with `dev-hooks` (111 and 130 after Fix 1). `node --test` passed 296 with zero failures (297 after Fix 1). Linux Xvfb in Docker passed 132 with zero failures (`fix1/xvfb-linux.log`), outside the L evidence. Linux, macOS, and Windows prototypes passed. Desktop builds completed with default features, `dev-hooks`, and `dev-hooks,ble`. Six old core tests were removed, with equivalent replacements documented in `RUN/rincian/WS-80-S-A-pemetaan-tes.md`. | WS-60 totals were 936 core, 170/25/41/3 platform, 108/125 desktop, and 289 Node. Two additional-tool commands failed due to missing `x86_64-w64-mingw32-gcc` (a `cc-rs`/`ring` toolchain error). They cross-checked the core and desktop applications against `x86_64-pc-windows-gnu`. The plan makes these commands conditional on the tool being available. L-01 passed, while Windows application status stayed unchanged. |
| L-02 | `passed` | The in-process integration tests used loopback TLS and simulated adapters. The 987 passes included `engine_pairing` (22), `engine_control` (15), and `engine_broadcast` (7). | Same as WS-60 (`docs/uji-lokal.md`, L-02). A real macOS adapter run remains unverified. |
| L-03 | `blocked-on-manual-step (H-3)` (+H-3b) | The automated portion passed 22 `engine_pairing` tests. `pair-restart.sh` recorded `result=lulus` after pairing, writing `peers.json`, stopping, preserving trust, accepting input 359.6 ms after restart, and blocking a new identity. See `RUN/rincian/WS-80-verifikasi/v2-09-pair-restart.log`. | Comparable to WS-60 at 327.5–368.8 ms. The Connections-panel portion still needs a manual run. |
| L-04 | `blocked-on-manual-step (H-1a, H-1b)` (+H-3b) | Did not run because the “Tetituts Local Dev” identity had yet to be created. `--self-test input` with `TETITUTS_REQUIRE_TCC=1` requires a signed bundle and Accessibility permission. | Same as WS-60. |
| L-05 | `blocked-on-manual-step (H-1a, H-1b, H-3)` (+H-3b) | Did not run. | Same as WS-60. Media keys and trackpad gestures pass through in Suppress mode (T-27 in `docs/kontrak/kecocokan-port.md`). |
| L-06 | `blocked-on-manual-step (H-1a, H-1b, H-3)` (+H-3b) | Did not run. | Same as WS-60. |
| L-07 | `passed` | `freeze.sh --report` recorded `result=lulus`. A released its keys in 468.3 ms and the lease ended in 468.4 ms. When B froze, the controller returned to local control in 894.2 ms (limit 2000 ms). See `v2-06-freeze.log`. | Comparable to WS-60 at 485.8–517.6 ms and 885.9–900.9 ms. The test used SIGSTOP. GF-PERF covers unplugging a cable. |
| L-08 | `blocked-on-manual-step (H-3, H-1b)` (+H-3b) | `run-pair.sh --check` stopped at H-1b with `rc=3` before launching the bundle. The bundle built successfully and left no GUI lock or residual process. See `v2-05-run-pair-check.log`. | Same as WS-60 (code 3). |
| L-09 | `blocked-on-manual-step (H-1b)` (+H-3b) | Bidirectional clipboard text and B→C through the hub passed with an in-memory clipboard. The `NSPasteboard` adapter passed on a named pasteboard. The general pasteboard self-test requires a signed bundle. | Same as WS-60. |
| L-10 | `passed` | `big-transfer.sh` recorded `result=lulus` with 24 passing rows, including `one_gib` over loopback with matching source and destination SHA-256. See `v2-10-big-transfer.log` and `inti-onegib.log`. | WS-60 also passed `one_gib`, in 159 s. Throughput was about 8.4 MB/s (limitation K-16). |
| L-11 | `blocked-on-manual-step (H-3, H-1b)` (+H-3b) | Did not run. `paste-files.sh --check-prereqs` returned `rc=3`. | Same as WS-60. |
| L-12 | `blocked-on-manual-step (H-1b)` (+H-3b) | Tests passed for manual addresses, distinguishing errors, and ignoring the app's own advertisement at unit-test level. Starting two real mDNS instances triggers the macOS Local Network prompt. | Same as WS-60. Unattended scripts used `TETITUTS_NO_DISCOVERY=1` (K-36/K-43). The `run-pair` H-1b gate remains. |
| L-13 | `passed` | `tailscale-local.sh` recorded `result=lulus`. Tailscale was present, `BackendState` was Running, the IP was `<IP-Tailscale>`, and `paired_a=1 paired_b=1`. Both profiles were on the same Mac (`traffic_via_tailnet=tidak`). See `v2-11-tailscale.log`. | Same IP as WS-60. Only parsing, address selection, and bind were verified. Traffic stayed off the tailnet. |
| L-14 | `passed` | Unloaded, 10000/10000 events, p50 0.3 ms, p95 0.7 ms, p99 1.1 ms, max 3.5 ms, p95 threshold 5 ms, zero missing, duplicate, or gapped sequence values (`v2-07-latency.log`). Under a 1 GiB transfer with `--under-load --events 60000`, 60000/60000 events, with 24661 within the transfer window (24660 ms overlap). p50 0.1 ms, p95 0.2 ms, p99 0.2 ms, max 13.8 ms, p95 threshold 10 ms. The transfer moved 1073741824 B in 127.9 s with zero missing, duplicate, or gapped sequence values. See `v2-08c-latency-underload-60k.log`. | WS-60 debug p95 was 0.6–0.7 ms unloaded and 0.2 ms loaded, with max 4.2 ms. The 13.8 ms maximum exceeded 10 ms, as did the 12.4 ms maximum noted for the WS-60 release build. The threshold applies to p95. Two under-load attempts with the old 10000-event default failed and do not count as evidence. In the first, the transfer did not complete (`xfer_bytes=560287173`, `xfer_complete=0`, likely a full disk), and the event window did not overlap. In the second, the event window did not overlap the transfer. `latency.sh --under-load` now defaults to 60000 events (section 7). |
| L-15 | `blocked-on-manual-step (H-3, H-1b)` (+H-3b) | Did not run. The `run-pair.sh --check` prerequisite stopped at H-1b. | Same as WS-60. |
| L-16 | `passed` | (a) Cross-checks passed for `platform/windows` to `x86_64-pc-windows-gnu`, `platform/linux` to `x86_64-unknown-linux-gnu` with and without `--features wayland`, and `platform/ble` to Windows GNU and Linux GNU. (b) `cargo check --no-default-features` passed on the host and with `--target x86_64-pc-windows-gnu`. (c) Pure logic tests on the host passed for Windows (92), Linux (85), and BLE (17). (d) TLS, control, and the data channel over simulated BLE passed 10 tests in `tests/ble_link.rs`. (e) `desktop/src/runtime.rs:309-315` selected the adapter via `cfg(target_os)`. Logs: `plat-*.log`, `inti-win.log`, `inti-nodefault.log`, `plat-ble-*.log`. | Application status was recorded separately. The Windows and Linux applications had never built. The desktop's Windows and Linux `cfg` branches had yet to compile. `app-win-desk` failed for an environment reason. Item (e) was assessed by reading the code. |
| L-17 | `passed` | The 11 `docs/gerbang/GF-*.md` runbooks existed. `docs/matriks-kemampuan.md` and `desktop/support-matrix.json` matched exactly (section 5). The UI read JSON and labeled macOS features as unverified, Windows, Linux, and BLE as never built for that OS, and native drag and drop as unavailable. See `desktop/src/cmd_state.rs` and `desktop/ui/panels/connect.js`. After Fix 1, desktop tests passed 111/130 and `node --test` passed 297. | Reconciled in this report's final evidence. |
| L-18 | `blocked-on-manual-step (H-1a, H-1b, H-4)` | The recorded experiment decision was to stop (`docs/spike-drag-macos.md` and `laporan-WS-75.md`). The H-4 script `platform/macos/examples/drag_probe_h4.sh` had yet to run. | Q-9 was treated as (b). |

## 4. Physical gate status (GF-*)

All gates require physical devices that were unavailable for this local round. The runbooks are in `docs/gerbang/`. The plan assigns no H-n step to gates outside GF-DIST, so gates without physical evidence are marked `not-implemented`. Local evidence does not close a physical gate.

| Gate | Status | Reason and prerequisites |
|---|---|---|
| GF-MAC2 | `not-implemented` | Requires two Macs and a third device for subset Broadcast. Prerequisites are H-1a, H-1b, H-3, and H-3b. |
| GF-WIN | `not-implemented` | Requires a Windows PC. The Windows application had not been built. |
| GF-X11 | `not-implemented` | Requires a Linux PC in an X11 session. Xvfb in Docker does not count as gate evidence. |
| GF-WL | `not-implemented` | Requires a Linux PC with GNOME and KDE sessions. |
| GF-LAN | `not-implemented` | Requires two devices on one segment and four for GF-LAN.9. |
| GF-TS | `not-implemented` | Requires two devices on a tailnet. H-5 was complete and a tailnet IP was present. L-13 traffic stayed off the tailnet. |
| GF-BLE | `not-implemented` | Requires two devices with BLE adapters. H-2 Bluetooth permissions had yet to be granted. |
| GF-DRAG | `not-implemented` | Native drag and drop had no implementation. WS-75 stopped, and WS-76 and WS-79 did not run. Under Q-10(b), at least one cross-OS direction must pass before release to other users. |
| GF-PERF | `not-implemented` | Requires two devices on a wired LAN. L-14 and L-07 loopback measurements do not count as physical gate evidence. |
| GF-KEY | `not-implemented` | Requires OS pairs with different keyboard layouts. |
| GF-DIST | `blocked-on-manual-step (H-DIST)` | Requires signing credentials and clean machines. Partial local evidence is the ALL PASS result from `desktop/packaging/tests/test-dist.sh`. |

## 5. Capability matrix

`docs/matriks-kemampuan.md` contains Table A with 96 cells (4 OS × 8 role/feature combinations × 3 routes) and Table B with 48 entries outside the grid. Each row has a code status and a gate status. Under decision M-6, `desktop/support-matrix.json` contains 96 entries with `code_status` and `gate_status` fields. All rows remained `pending-validation`. Zero rows reached `validation-passed`.

| Code status | Table A (96 cells) | Table B (48 items) |
|---|---|---|
| `verified-locally` | 1 (`macos/both/file_transfer/lan`, L-10) | 0 (L-14/L-07 used only loopback and SIGSTOP, separate from the rows' target paths. See Fix 1, C-1.) |
| `app-compiled` | 13 (macOS, ad-hoc bundle) | 19, including `X-PERF-P95-LAN`, `X-PERF-P95-1GIB`, and `X-PERF-RELEASE-CABLE` |
| `adapter-compiled` | 70 (7 macOS BLE, 21 Windows, 21 Linux X11, 21 Wayland) | 17 |
| `not-compiled` | 0 | 3 (`X-DIST-WIN`, `X-DIST-LINUX`, `X-DIST-UPGRADE`) |
| `not-implemented` | 12 (`drag_native`, 4 OS × 3 routes) | 9 (`X-DRAG-*`) |

**Read-only reconciliation performed during report writing.** The 96 Markdown rows in Table A matched the 96 JSON entries in order, cell, `code_status`, and `gate_status`. The code-status counts (1 / 13 / 70 / 12) agreed across Markdown, JSON, and the decision table in `RUN/rincian/WS-80-S-E-matriks.md`. Table B counts (0 / 19 / 17 / 3 / 9 after Fix 1) matched the same decision table. This report uses those counts. The only `verified-locally` cell was measured on `5f8d14d` and repeated in WS-80 V2, when `big-transfer.sh` passed. H-3b revalidates the evidence after the final commit.

Fix 1 (C-2) made `cmd_state::ipc_status` pass through the adapter-compiled and not-compiled statuses unchanged. The UI then described Windows, Linux X11, Wayland, and macOS BLE as never built for the OS. It described other macOS cells as unverified on physical devices and native drag and drop as unavailable on that OS. The IPC shape stayed the same during WS-80. `SupportCell.status` remained a string, and WS-80 left `src/engine/api.rs` and the IPC fixtures untouched. When computing labels by route or OS, the UI no longer includes `drag_native`. Previously its unimplemented status made macOS LAN appear unavailable on the OS.

Section 7, “Other documentation differences,” records discrepancies outside the three reconciled files.

## 6. WS-80 obligations

`RUN/rincian/WS-80-kewajiban-status.md` maps all 45 obligations (K-01 through K-45) to evidence. Of these, 42 were complete, one was partially complete, and two were limitations (K-15 and K-16). For the partially completed K-44, Xvfb tests passed. Cross-checking `desktop/src/runtime.rs` for Linux remained outstanding. A Docker container with GTK and WebKit can run `cargo check --manifest-path desktop/Cargo.toml --features wayland`.

Removal of the old APIs was complete: `run_authorized`, `run_controller`, `credentials_for`, the old `bind_data`, and the old `LanAdvertisement::start`. A final search across `src tests desktop/src platform/*/src` found zero matches. Six obsolete tests were removed and mapped to replacements in `RUN/rincian/WS-80-S-A.md` and `-S-A-pemetaan-tes.md`. `Credentials::{connect,accept}` was retained as test infrastructure.

## 7. Limitations

- **K-15.** The project did not add the `unicode-normalization` dependency. NFC normalization in `src/engine/sharing/xfer.rs` (`nfc`, line 300) performs minimal composition of Latin letters with a single U+0300–U+036F combining mark. Coverage excludes Vietnamese, Hangul, kana, and canonical ordering. Adding the dependency requires a decision.
- **K-16.** The 1 GiB loopback transfer ran at about 8.4 MB/s (127.9 s) with about 35 s before the first byte (P3). This remained unresolved. L-10 passed because the hashes matched.
- **R-3 (K-2 erratum, Fix 1 C-9).** A `ClipOffer` from a non-controller with a foreign origin or `explicit:true` is rejected at message level using `ClipResult{applied:false}` and staging is canceled (`src/clip_sync.rs:838-841`). K-2 had specified closing the connection. A `TransferOffer` with a spoofed origin produces `Effect::CloseConnection`, which becomes a `transfer_protocol_violation` notice (`src/engine/sharing/xfer.rs:1324`). The frozen `HookCtx` API in `src/engine/api.rs` lacks a connection-close operation, so the offending peer stays connected. The erratum is recorded in `docs/kontrak/perubahan-g0b.md` and the coordination board. Disconnecting the peer requires a `HookCtx` contract change.
- **R-4.** The `dev-hooks` input path flushes the latency log after each line (`src/engine/control.rs:581`). This slightly biases timing and may block the thread if log writes stall. The reported L-14 measurements include that bias.
- **Windows application.** `app-win-core` and `app-win-desk` cross-check the core and desktop applications against `x86_64-pc-windows-gnu`. They failed due to missing `x86_64-w64-mingw32-gcc`. Neither Windows nor Linux application status advanced to `app-compiled`. For local Windows builds, A-10 specifies `brew install mingw-w64` followed by `langkah.sh app-win-core app-win-desk`. For Linux, Docker was approved under Q-1, using an image with GTK and WebKit. These checks can establish `app-compiled` status once a binary builds. Runtime evidence still requires the target OS.
- **`latency.sh --under-load`.** The default now sends 60000 events. The previous 10000-event load did not overlap the transfer window. L-14 explicitly used `--events 60000`, and the new default was not logged separately.
- **Latency thresholds.** The product owner had yet to set p95 thresholds for slow routes, Wi-Fi, and Tailscale. Unscored measurements were loopback p95 0.7 ms without load, 0.2 ms during the 1 GiB transfer, and throughput about 8.4 MB/s. L-13 stayed off the tailnet, so it produced no Tailscale p95. A determination awaits GF-PERF and the threshold decision.
- **L-13.** Tailscale ran on the same Mac (`traffic_via_tailnet=tidak`). It verified parsing, address selection, and bind only.
- **Automatic Tailscale fallback (Final Fix 1, C-1).** The app probes at startup and every 60 s with backoff, supplies a `Tailscale` route for each trusted peer, and binds a node to a peer only after a pinned TLS session succeeds. Evidence was limited to automated tests with simulated status and tailnet addresses redirected to loopback. A real tailnet run under GF-TS.5b remained outstanding. The target port is inferred from another IP address for the peer and falls back to 24832. Until binding, each probe tries up to four nodes, preferring a matching name and rotating through the rest. On a large tailnet, the right node may be tried only after several minutes. The `tailscale` CLI is required. The coordinator replaced D-14's on-demand Tailscale discovery rule with automatic probing.
- **Remaining file transfer hardening (C-7).** Pre-acceptance free-space checks use `statvfs` on Unix only. On Windows, an ENOSPC response during writing still fails cleanly with `no_space`, with no early rejection. The app adds the `com.apple.quarantine` xattr to received files on macOS, with flag `0081` and agent `Tetituts`. Gatekeeper behavior had yet to be tested manually.
- **Ungated `pub mod testkit` and `transport::Credentials` (C-7).** Adding a `cfg` gate would require a new Cargo feature in the frozen root `Cargo.toml` or running all integration verification commands with `--features dev-hooks`. The search found no production callers. The risk is limited to future use of those APIs.
- **Full disk during V2 verification.** The disk was at 100% with 185 MiB free at the start. One dev-hooks link failed with `No space left on device`. An under-load trial also failed to finish, likely because the disk was full, although its log had no ENOSPC message. Cleanup removed only ignored build caches in this worktree (`desktop/target/release`, `desktop/target/debug/incremental`, and `target/debug/incremental`), leaving about 2.6 GiB free. Cleanup in other worktrees requires the coordinator or user.
- **Tauri bundler and CI had yet to run.** The workflow `.github/workflows/ci.yml`, including the new `ble` job, existed without being enabled. Q-2 retained the default because at the time there was no GitHub repository and the orchestrator had never pushed. `X-DIST-WIN`, `X-DIST-LINUX`, and `X-DIST-UPGRADE` were `not-compiled`.
- **Drag and drop.** The drop zone is available. Native drag and drop remained `not-implemented` on every OS. WS-75 stopped, and WS-76 and WS-79 did not run.
- **Run-pair.** The H-1b gate in `run-pair.sh` stayed in place because mDNS advertisements had yet to be shown to avoid the Local Network prompt. `TETITUTS_NO_DISCOVERY=1` works only with dev-hooks bundles. Pass it through `open --env` or run the executable directly.
- **Build hashes.** Tests measured `e45235f` plus uncommitted work. The hash changed after the merge. The macOS path changed after G-4 (section 3.1), so manual items require H-3b.
- **Other documentation differences.** `docs/uji-lokal.md` records WS-60 measurements. WS-80 added a reference to this report near the top of that document and updated the latency log flush ticket (K-17, complete) and 1 GiB throughput ticket (K-16, limitation). Final measurements are in this report.

## 8. Remaining manual steps

| ID | User action | What it completes or blocks |
|---|---|---|
| H-1a | Run `sh desktop/packaging/create-dev-identity.sh` with `--dry-run` first, then without options, then with `--check`, to create the “Tetituts Local Dev” signing identity. | WS-03 `--identity` path. Required by L-04, L-05, L-06, and L-18. |
| H-1b | Install the signed bundle through `desktop/packaging/install-dev.sh`. Grant Accessibility, Input Monitoring, and Local Network permissions to `local.tetituts.desktop`. Allow pasteboard access if macOS asks, and approve the Keychain dialog at first launch. | L-04, L-05, L-06, L-08, L-09 general pasteboard, L-11, L-12, L-15, L-18, and the WS-20, WS-21, and WS-75 permission-dependent tests. |
| H-2 | Grant the bundle Bluetooth permission. | macOS BLE smoke test and GF-BLE prerequisite. |
| H-3 | Follow the WS-60 manual checklist in the H-3 section of `docs/uji-lokal.md`. Pair through Connections, hold a letter and cross an edge, type into TextEdit in profile `b`, use the layout editor with real displays, copy and paste files into Finder (`scripts/local/paste-files.sh`), verify the tray and indicator and use Take control, and lock the screen. | L-03 UI, L-05, L-06, L-08, L-11, L-15. |
| H-3b | After H-1a/H-1b/H-3, rerun a shorter set of manual L items on the final build. The macOS path changed after G-4 and the hash differs from WS-60. | Validates evidence for all affected manual items above. |
| H-4 | Run `bash platform/macos/examples/drag_probe_h4.sh --replace` with 10 trials per step. Then rerun `sh scripts/local/berizin.sh` to restore the bundle. | L-18 and the WS-75 continue/stop decision, which determines whether WS-76 opens. |
| H-DIST | With an Apple Developer account, set `APPLE_SIGNING_IDENTITY` and `APPLE_API_KEY`, `APPLE_API_ISSUER`, and `APPLE_API_KEY_PATH`. Run `desktop/packaging/sign-notarize.sh <Tetituts.app>`. Have a Windows certificate and clean machines ready. | GF-DIST. |
| A-10 | Run `brew install mingw-w64`, then `bash RUN/rincian/WS-80-verifikasi/langkah.sh app-win-core` and `... app-win-desk`. | Local Windows core and desktop cross-checks. Built binaries can advance Windows to `app-compiled`. Runtime evidence remains separate. |
| Docker (Q-1, approved) | Use a Linux image with GTK and WebKit development libraries. In the container, run `cargo check --manifest-path desktop/Cargo.toml` and repeat with `--features wayland`. | K-44 cross-check of `desktop/src/runtime.rs` for Linux. Provides a local path to Linux `app-compiled` without GitHub. |
| Q-2 (GitHub repository) | The proposed step was to create a private GitHub repository and enable `.github/workflows/ci.yml` with `workflow_dispatch` if builds on Windows and Ubuntu runners were needed. | Allows Windows and Linux to advance to `app-compiled` and changes the relevant `X-DIST-*` entries from `not-compiled`. |

H-0 (A-1, Q-1, Q-9, Q-10) and H-5 were complete, with answers under user decisions in `RUN/tugas.md`. For H-5, `tailscale ip -4` returned `<IP-Tailscale>`. Once the H steps are complete, DS-L can be declared only after every item in section 1 passes. GF-* still requires physical devices.

## 9. Verification evidence

Logs are under `RUN/rincian/WS-80-verifikasi/`, with file names matching the step names. `langkah.sh --daftar` lists 33 steps. The summary is `ringkasan.md`. Reruns after S-F are in `akhir/*.log`.

| Command or check | Result | Log |
|---|---|---|
| `cargo test --all-targets --locked -- --test-threads=1` (core) | 982 passed in V1. **987 passed**, 0 failed, 2 ignored after S-F. | `inti-test.log`, `akhir/inti-test.log` |
| `cargo clippy --all-targets --locked -D warnings`, also with `--features dev-hooks` | Clean | `inti-clippy.log`, `akhir/inti-clippy*.log` |
| `cargo check --locked --no-default-features` (host and `x86_64-pc-windows-gnu`) | Clean | `inti-nodefault.log`, `inti-win.log` |
| `cargo test ... one_gib` | 1 passed | `inti-onegib.log` |
| Platform tests for macOS, Windows, Linux, and BLE | 172 (plus 2 ignored), 92, 85, and 17 passed respectively. | `plat-*-test.log` |
| Platform Clippy and cross-checks for Windows, Linux, Linux with Wayland, and BLE for Windows and Linux | All returned `rc=0`. | `plat-*-clippy.log`, `plat-win-x.log`, `plat-linux-x.log`, `plat-linux-wl.log`, `plat-ble-win.log`, `plat-ble-linux.log` |
| Desktop tests with and without `dev-hooks` | 110 without `dev-hooks` and 129 with it, including after S-F. | `desk-test*.log`, `akhir/desk-test*.log` |
| Desktop Clippy and build, `dev-hooks` build, and `ble` build, tests, and Clippy | `rc=0` | `desk-*.log`, `akhir/desk-*.log` |
| `node --test --test-concurrency=1 desktop/ui-tests/*.test.mjs` | 296 passed, 0 failed. After Fix 1, 297 passed, 0 failed. | `ui-test.log`, `fix1/ui-test.log` |
| Linux, macOS, and Windows prototype cross-checks and tests | Passed | `proto-*.log` |
| Core and desktop application cross-check for `x86_64-pc-windows-gnu` | **Environment failure** (`rc=101`, missing `x86_64-w64-mingw32-gcc`). | `app-win-core.log`, `app-win-desk.log` |
| Desktop `cargo build --release --locked` and `test-dist.sh dist-release` | Build 51 s. `test-dist.sh` ALL PASS, and the control “dev-hooks binary fails 7 checks” ran. | `v2-01-build-release.log`, `v2-03-test-dist.log` |
| Debug build with `dev-hooks` | `rc=0` on the second attempt. The first failed due to a full disk. | `v2-02-build-devhooks.log`, `v2-02b-build-devhooks.log` |
| `build-macos-app.sh devhooks-debug <dir>` (ad-hoc) | `rc=0`, with ad-hoc signing reported by `codesign -dv`. | `v2-04-bundel.log` |
| `run-pair.sh --check` | `rc=3`, `blocked-on-manual-step (H-1b)`, same as WS-60. | `v2-05-run-pair-check.log` |
| `freeze.sh --report` (L-07) | `result=lulus` | `v2-06-freeze.log` |
| `latency.sh --report` (L-14) | `result=lulus`, p95 0.7 ms. | `v2-07-latency.log` |
| `latency.sh --under-load` (10000 events) | `rc=1` twice. Excluded from evidence. | `v2-08*.log` |
| `latency.sh --under-load --events 60000` (L-14) | `result=lulus`, p95 0.2 ms. | `v2-08c-latency-underload-60k.log` |
| `pair-restart.sh` (automated L-03) | `result=lulus` | `v2-09-pair-restart.log` |
| `big-transfer.sh` (L-10) | `result=lulus` | `v2-10-big-transfer.log` |
| `tailscale-local.sh` (L-13) | `result=lulus`, `traffic_via_tailnet=tidak`. | `v2-11-tailscale.log` |

At this stage, no step was stopped with code 75/96/97/98/99/143. No rollout, migration, deployment, or environment change outside the repository took place.

## 10. Fix 1 (WS-80 adversarial review, C-1 through C-10)

The source is `RUN/review-WS-80.md`. The “Fix 1” section of `RUN/laporan-WS-80.md` records each defect. Mutation tests ran on a scratchpad copy of the source tree so the worktree stayed untouched.

| Finding | Fix | Evidence |
|---|---|---|
| C-1 | Lowered three PERF rows in Table B from `verified-locally` to `app-compiled`. Table B counts became 0 / 19 / 17 / 3 / 9. | Table B in `docs/matriks-kemampuan.md` and section 5. |
| C-2 | `ipc_status` passed through adapter-compiled and not-compiled statuses. The UI's `supportFor` excluded `drag_native` from route and OS labels. | Rust test `ipc_status_keeps_not_built_and_gate_wins`, Windows assertions in the matrix tests, and the UI suite for the real support matrix. Tests caught mutants with the old `ipc_status` and `supportFor`. |
| C-3 | The macOS Bluetooth permission test rejects `Unknown` and `NotApplicable`. | Unit tests and `tests/system_permissions.rs` caught the `bluetooth: PermState::Unknown` mutant. |
| C-4 | Matrix evidence recorded 132 Xvfb tests, V2 bundle `e404f3b5…`, V2 PERF measurements, one `freeze.sh` run, and `drag.rs:47`. | `fix1/xvfb-linux.log`. Table A and JSON had zero differences. |
| C-5 | Recorded 22 `engine_pairing` tests, removed the “3x” wording, treated Q-9(a) as (b), and qualified the first under-load failure as likely due to a full disk. | Section 3 and `BUILDING_PLAN.md`. |
| C-6 | Resolved all of R-5 by saving the route book before `add_manual` and restoring it on a save failure, for new and existing peers. | `failed_pairing_save_restores_manual_addresses` failed against the pre-fix code, which leaked address `10.0.0.2`. |
| C-7 | Moved the capture bridge into `bridge()` and added a direct test of the `stop` flag. | The test caught the mutant that always returned Fatal on Disconnected. |
| C-8 | Added A-10 and the Docker path in sections 7 and 8, and corrected K-44. | Sections 6–8. |
| C-9 | Recorded a K-2 erratum. Closing the connection requires a change to the frozen `HookCtx`. This fix changed the documented contract behavior only. | `docs/kontrak/perubahan-g0b.md` and the coordination board. |
| C-10 | The macOS slow-route test requires `SO_SNDBUF` to equal exactly 8192. | The test caught the 12 KiB mutant. |

Rerun after Fix 1 (`fix1/` logs): 989 core tests passed with zero failures. Core and desktop Clippy passed, and `cargo fmt --check` passed at the root and in desktop. `--no-default-features` passed on the host and `x86_64-pc-windows-gnu`. Desktop passed 111 tests without dev-hooks and 130 with `dev-hooks`. The UI passed 297. macOS platform tests passed 172 and Clippy was clean. Linux Xvfb passed 132.

The release build, `test-dist.sh`, ad-hoc bundle, and V2 automated L items ran before Fix 1. Fix 1 changed `src/engine/{mod,control,net}.rs`, `src/link.rs` tests, `desktop/src/cmd_state.rs`, `desktop/ui/panels/connect.js`, and tests. It left `dev-hooks` gating in place. V2 binary hashes (`e404f3b5…` for the bundle and `6cfdd01c…` for release) therefore differ from the final source tree. A rebuild and H-3b after the final commit resolve the evidence gap.

## 11. Final Fix 1 (final review, C-1 through C-7)

The source is `RUN/review-akhir.md`. Per-defect details and mutation evidence are in `RUN/laporan-perbaikan-akhir-1.md`. Each new regression test was shown to fail when its fix was removed. Mutations changed files temporarily while the originals were copied to the scratchpad and subsequently restored.

| Finding | Fix | Regression test |
|---|---|---|
| C-1 (D-14 Tailscale) | Added automatic probes at startup and at intervals. `Net::apply_tailscale` sets `RouteSource::Tailscale` for each trusted peer. Only a pinned TLS session can bind a node. The engine sets `paired_hint`. | `lan_fails_then_dial_succeeds_via_tailnet_and_binds_the_node`, `unbound_peers_skip_nodes_bound_to_other_peers_and_prefer_matching_names` (`src/engine/net.rs`), and `tailscale_is_probed_at_start_and_periodically` (`tests/engine_pairing.rs`). |
| C-2 (receiver memory) | `end()` discards the manifest. `MAX_XFERS_PER_PEER` is 32. The oldest finished record is evicted, and if all are active the response is `Busy`. | `offer_cancel_berulang_catatan_dan_memori_terbatas` (1000 repetitions), `catatan_peer_penuh_aktif_semua_ditolak_busy`. |
| C-3 (`unknown_ca` denial of service) | Stopped labeling `connect_trusted` handshake errors `unknown_ca`. The label applies only to the first read after server verification. | `plaintext_unknown_ca_before_server_auth_is_not_trusted` with a simulated server. |
| C-4 (ineffective toggles) | `drag_native` is always disabled. `ble` is disabled when the desktop build lacks the `ble` feature. Its cell status at the time was `tidak-ada-di-build` (English equivalent `not-in-build`), which affects only the `ble` route label. See U-1 below. | UI tests C-4 and U-1, and `ble_cells_follow_the_ble_build_feature`. |
| C-5 (target pairing window closed) | `PairingResult.why = "target_window_closed"` when the target rejects with `unknown_ca`. The UI advises allowing pairing on the target device and trying again. | `pairing_to_a_closed_window_reports_target_window_closed` and the UI pairing failure text test. |
| C-6 (B-1 relay) | The 32 s relay test uses `ManualClock` on the hub. `#[ignore]` was removed and the test runs in about 2.4 s. | The test caught the B-1 mutant that removed `!r.finished`. |
| C-7 | Corrected the claim in README line 3. Pairing again does not downgrade an existing peer to `pending`. File names containing bidirectional or line separator characters are rejected. macOS received files get a quarantine xattr. A free-space check and ENOSPC bring the `no_space` result. Pairing and the controller role are saved atomically (D-08). `cfg` gating for testkit and `Credentials` remained outstanding (section 7). | `repairing_a_confirmed_peer_does_not_downgrade_it_to_pending`, `controller_role_save_failure_rolls_back_the_trust_entry`, `rejects_traversal_absolute_and_bad_components` (bidirectional character case), `received_files_are_quarantined_on_macos`, and `free_space_check_rejects_offers_larger_than_the_disk`. |

The frozen contract stayed intact during these fixes: `src/engine/api.rs`, IPC fixtures, `tests/ipc_snapshot.rs`, proto/ports/lease/lib, and the root `Cargo.toml`. The new values `PairingResult.why = "target_window_closed"` and `SupportCell.status = "tidak-ada-di-build"` used existing `String` fields. `NetTuning` is outside the contract and gained `tailscale_auto` and `tailscale_cli`. The testkit gained `fail_next_settings_save`.

Verification after the fix used `jalankan-aman.sh`. Core passed 848 unit and 153 integration tests, with zero failures and one ignored test (`one_gib`). The single `--all-targets` command hit the script's 300 s limit (rc=98) during `engine_sharing`. Running the remaining targets separately passed. Core Clippy was clean with and without `dev-hooks`. `cargo fmt --check` passed at the root and in desktop. `--no-default-features` passed on the host and `x86_64-pc-windows-gnu`. Desktop tests passed 112 with no additional feature, 131 with `dev-hooks`, and 112 with `ble`. Clippy passed for all three desktop feature selections. Desktop builds passed with and without `dev-hooks`. UI passed 298. `platform/*` remained unchanged. The same limitation from section 10 applies. The release build, bundle, and V2 L items were not repeated and binary hashes changed again.

### Final Fix 2 (first final re-review, U-1/U-2 and optional work)

Details and mutation evidence are in round 2 of `RUN/laporan-perbaikan-akhir-1.md`.

| Item | Fix | Regression test |
|---|---|---|
| U-1 (C-4 regression) | `supportFor` (`desktop/ui/panels/connect.js`) considers cells with the historical `tidak-ada-di-build` status only when the requested route is `ble`. `controller`, `auto_accept_files`, `drag_native`, and `wayland` no longer display “Unavailable in this build” from that BLE status. The status was added to `docs/matriks-kemampuan.md`. | Two U-1 UI tests cover `macos/controller/capture` cells for `lan` and `ble`, and the actual no-BLE matrix for macOS, Windows, and Linux. |
| U-2 (flaky test) | The simulated CLI in `tailscale_is_probed_at_start_and_periodically` reads `mode` before recording the count. | The `engine_pairing` test binary passed four times. Tests caught the old-order mutant deterministically with a 0.3 s delay. |
| Optional | Clear relay `Meta.entries` during cleanup and refill them when an offer with the same ID returns (`src/engine/sharing/xfer.rs`). Test the per-peer limit along `offer_relay`. Disable automatic Tailscale probing in `examples/headless_peer.rs`. | `relay_entries_dilepas_saat_cleanup_dan_diisi_ulang`, the assertion in `forget_relay_membatalkan_kedua_kaki`, and `relay_catatan_per_peer_terbatas`. |

Verification used `jalankan-aman.sh`. UI passed 300. The core library passed 850, `engine_pairing` passed 25 in each of four runs, and `engine_sharing` passed 32 with one ignored. Core Clippy passed with and without `dev-hooks`. `cargo fmt --check` passed at the root and in desktop. Desktop tests passed 112 with no additional feature, 131 with `dev-hooks`, and 112 with `ble`. Desktop Clippy passed for all three. The `headless_peer` example built with and without `dev-hooks`. The frozen contract stayed intact.

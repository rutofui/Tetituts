# GF-PERF: Input latency, release after cable disconnection, and slow routes

Gate status: Pending. This gate requires physical devices. Local evidence alone cannot advance a matrix cell.

## Objective

Measure the following on two physical devices over wired LAN.

1. Input latency p95 ≤ 20 ms under no load.
2. Input latency p95 ≤ 40 ms during a 1 GiB file transfer.
3. All session keys and buttons released within 2 seconds of cable disconnection.
4. Input latency on slow routes while large messages are in flight.
5. Input latency on Wi-Fi and Tailscale direct (GF-PERF.6).

These are the initial targets from the “Input response” and “Disconnection” rows in Section 8 of `BUILDING_PLAN.md`. L-14 (loopback using one host's monotonic clock, p95 ≤ 5 ms idle and ≤ 10 ms during a 1 GiB transfer) and L-07 provide separate local evidence. The physical test uses a network, the target's OS adapter, and separate host clocks.

## Devices and prerequisites

- For GF-PERF.1–.4, connect two devices over Gigabit Ethernet, directly or through a single switch. Disable Wi-Fi and keep VPN and Tailscale traffic off the LAN test route. GF-PERF.6 tests Wi-Fi and Tailscale direct separately. Designate one controller and one target. Record each OS, version, and NIC model. Record the results by operating system pair. GF-PERF covers Table B items.
- For GF-PERF.5, follow the prerequisites for GF-TS (confirmed Tailscale relay) and/or GF-BLE (BLE without IP).
- For GF-PERF.6, use one Wi-Fi access point. Connect both devices over Wi-Fi, disconnect Ethernet, and record the Wi-Fi standard, band, and signal strength. For the tailnet test, follow GF-TS and verify a direct route with `tailscale ping`.
- Build with `dev-hooks` (K-9) to enable the scripted source (`TETITUTS_SOURCE=script` and `TETITUTS_SCRIPT_PATH`), latency logging (`TETITUTS_LATENCY_LOG`), and recording sink (`TETITUTS_SINK=record` and `TETITUTS_RECORD_PATH`). GF-DIST uses the distribution build. Report logging overhead as part of the measurement. The scripted source sends synthetic input to the target. Work in a test area without important documents open. Run GF-PERF.2–.3 with the `native` sink so measurement includes delivery to the target OS. Record `record` sink results separately as supplementary evidence.
- Complete six-digit pairing. Prepare a random 1 GiB test file and record its source SHA-256.
- For GF-PERF.4b, you need administrative access to drop packets silently at the target with `pfctl`, `iptables`, or `New-NetFirewallRule`. If access is unavailable, mark variant b `blocked-on-manual-step`.
- Both hosts need NTP, PTP, or equivalent clock synchronization. Follow the cross-host timing requirements below.

## Cross-host timing

The diagnostic logger writes host-monotonic and UTC nanoseconds on version 2 rows. Four-column lifecycle rows use the local monotonic clock. L-14 uses a single host clock.

- **Single-host measurement.** Compute elapsed time from timestamps recorded on the same host. This works for target key release in GF-PERF.4, return to local control on the controller, and lease events (`granted`, `expired`, `ended`).
- **Method A, required for cross-host input latency passes in GF-PERF.2, .3, and .5.** Synchronize both hosts to a common source, using PTP or NTP with one LAN host or server as the reference. Measure and record offset and jitter before and after each session, for example with `chronyc tracking`, `sntp -d`, or `w32tm /stripchart`. Record the synchronization error ε and report p95 alongside it. A pass requires p95 + ε ≤ the threshold. Use a conservative pairwise ε in nanoseconds that bounds both hosts throughout the run. For each host, take the larger of its before/after absolute offset plus synchronization uncertainty (including jitter and drift), then sum the two host bounds. Keep the raw calibration readings. A clock step or missing calibration makes the measurement inconclusive.
- **Method B, a comparison estimate.** Add the controller's local elapsed time (router intake to socket write), one-way network time, and the target's local elapsed time (frame receive to dispatch complete). A full application RTT from `Ping`/`Pong` bounds each one-way interval without assuming symmetry. RTT/2 estimates one-way latency only when the route is symmetric. The building plan does not specify logging points for socket write and frame receive. Those points await WS-30. Report Method B separately for comparison.
- Use synchronized wall-clock measurements for cross-host subtraction. Label any RTT/2 estimate with the method and error.

### Collect and correlate a paced trial

Use fresh file paths on each host for each trial. The latency log appends. Keep SHA-256 of both diagnostic executables (D), their source SHA and build flags, and record the uninstrumented distribution artifact (B) separately. Repeat the same scripted workload with logging off and on. Set `TETITUTS_PLAYBACK_REPORT` to a fresh output path on the scripted controller in each trial. Leave `TETITUTS_LATENCY_LOG` unset on both hosts for the logging-off trial. The standalone report carries playback status, admitted counts and source jitter. Compare these with CPU/RSS and use independent timing and delivery counts for the overhead comparison. Build B without `dev-hooks` and check its marker/log behavior separately.

On the controller, supply a synthetic script via `TETITUTS_SCRIPT_PATH`. Put `wait-us 1000` between every two inputs (adjust the declared interval to the test rate). Use paired downs/ups and interleave motion. A short preflight can verify the route before collecting 10,000 events. Desktop playback starts once, on remote focus. The worker schedules from an absolute monotonic origin and stops on loss of suppression or an admission deadline. Restart with fresh files to repeat.

Collect the controller log `a.lat`, its sibling `a.lat.playback.json`, and the native target log `b.lat` after the worker reports completion and counts settle. Confirm the adapter and independent visible input in the pilot document. Run the offline analyzer with the calibrated integer error bound in nanoseconds:

```sh
sh scripts/local/latency.sh --cross-host a.lat b.lat a.lat.playback.json 10000 "$EPSILON_NS"
```

Version 2 rows contain `v2 mono_ns utc_ns lease|- event n first last count`. Controller `capture` rows mark drained inputs with source timestamps. A `mux` row assigns a capture span to a wire sequence and lease. Target `dispatch` marks successful sink delivery. Separate `mux_entry` and `dispatch_entry` rows identify the control entry MoveTo. Each merged capture is charged the interval from the oldest capture in the span to dispatch. Check the scheduled, admitted, drained and delivered counts, merges, source jitter, duplicates, missing sequences, and final backlog. A single physical playback must retain its lease throughout.

For the transfer trial append the transfer start and completion UTC nanoseconds measured at the target. Use enough scripted events for **at least 10,000 complete samples within that transfer window** after the uncertainty margin. Record source and destination file hashes, verified size, and lease expiry count during the trial. The analyzer reports exact p50/p95/p99 and maximum in nanoseconds and adds ε to the unrounded p95. Its exit code 0 means complete correlation in the selected window. QA checks sample count, threshold, route, native sink, hashes, source timing, overhead and calibration before signing a result. A mux-only trace or a legacy cross-host pair gives inconclusive evidence. Retain the aggregate report and keep raw diagnostics local.

## Step 0. Build and launch

1. Build the desktop app separately on each test device with `cargo build --locked --manifest-path desktop/Cargo.toml --features dev-hooks`. Follow each platform runbook's Step 0 and add `--features dev-hooks`. On macOS, bundle the app with `desktop/packaging/install-dev.sh`. [GF-MAC2](GF-MAC2.md), [GF-WIN](GF-WIN.md), [GF-X11](GF-X11.md), [GF-WL](GF-WL.md)
2. Launch on the default port (`24832`, `DEFAULT_PORT` in `desktop/src/profile.rs`). Set `TETITUTS_SINK=native`, use `TETITUTS_SOURCE=script` on the controller, and set `TETITUTS_LATENCY_LOG` to the log file path. On macOS, use `desktop/packaging/run-profile.sh <profile> <port> TETITUTS_SINK=native ...` to launch the bundle through LaunchServices. On Windows, use the same PowerShell window for `$env:TETITUTS_SINK='native'; $env:TETITUTS_LATENCY_LOG='C:\gf\lat.log'; desktop\target\debug\tetituts-desktop.exe`. On Linux, use `TETITUTS_SINK=native TETITUTS_LATENCY_LOG=/tmp/gf-lat.log desktop/target/debug/tetituts-desktop`. On each device, check `dev-hooks-active.json` in the profile directory for the PID and active hooks (K-9).
3. Verify that the native adapter is selected. Record what the app reports and the results of the relevant OS functional gate. Adapter diagnostics are pending under WS-40. If the recording sink is active or you cannot verify the native adapter, record “unverified” and leave GF-PERF.2–.3 pending.
4. Record the OS and version, NIC, link speed (`1000Mb/s full-duplex`), whether Wi-Fi is disabled, and the initial clock offset ε.

## Test steps

- **GF-PERF.1. Network baseline.** Collect 100 idle `ping` or application RTT samples and report min, median, p95, and max. Measure raw TCP throughput if a tool such as `iperf3` is available.
- **GF-PERF.2. Idle p95.** Focus on the target. Send at least 10,000 scripted key press and release events interleaved with mouse motion, matching the event count in L-14. Calculate p95 per-event latency using Method A and record ε. Check that no `seq` values are missing or duplicated. The target is ≤ 20 ms.
- **GF-PERF.3. p95 during a 1 GiB transfer.** Start a 1 GiB transfer over LAN using `both/file_transfer`. Repeat the GF-PERF.2 input stream while the transfer runs. Require p95 ≤ 40 ms. When the transfer completes, compare the source and destination SHA-256, record duration and throughput, and verify that no `seq` values are missing or duplicated and there were zero `expired` events.
- **GF-PERF.4. Input release after disconnection.** Measure each interval on a single host. For a cable disconnection, use the OS link-down event on the disconnected host as the starting timestamp. Use `log stream --predicate 'subsystem == "com.apple.network"'`, `journalctl -k`, or Windows events. Record the command used and measure release on that same host. Hold Ctrl and one mouse button while the target has focus.
  - **a. Target cable disconnection.** Measure from target link-down to release of all session keys and buttons on the target, using release events in the lease log or recorder (K-9).
  - **b. Silent bidirectional drop.** Configure the target firewall to drop incoming and outgoing packets without closing TCP. Measure from applying the rules on the target until input release.
  - **b1. Silent one-way drop.** First drop only packets arriving at the target from the controller. The target can still send. Run a separate trial dropping only outgoing packets from the target to the controller. The reference time is rule application. Measure release at the target and return to local control at the controller, using the respective host clock for each measurement (building plan Section 8).
  - **c. Controller cable disconnection.** Measure from link-down at the controller to its return to local mode. Use capture and focus logs (K-9), with a 2-second limit from the local controller lease deadline (D-05 item 1).
  - **Recording sink.** Only the recording sink logs release events with `seq` and timestamps (`TETITUTS_SINK=record`). Run variants a and b with that sink, then repeat once with the native sink and confirm visually that no keys or mouse buttons remain held in the OS. Record the sink for each trial.
  - **d. Recovery.** After reconnecting the cable or removing the firewall rule in each a–c trial, including b1, verify that no stale clicks or keystrokes execute after the lease ends. The peer must come online without pairing again.

  Run each variant at least 10 times, unless the product owner sets a different count. The link-down event follows the last exchange that could renew the lease by at most one heartbeat under the criterion in Section 8 of `BUILDING_PLAN.md`. Use 200 ms for a fast route (`LEASE_FAST_DEFAULT` in `src/proto.rs`). A trial passes when measured time + 200 ms ≤ 2 seconds. Record raw and adjusted times separately. GF-PERF uses logs from the `dev-hooks` build, and other runbooks use video for the same AP method. [Measuring release timing (AP)](README.md#measuring-release-timing-ap)
- **GF-PERF.5. Slow routes carrying large messages.** Run Tailscale relay and BLE as separate tests. Verify the relay using GF-TS and BLE using GF-BLE. Both use a 1,500 ms lease, a 400 ms heartbeat, a 1,500 ms grant deadline and a default file limit of 5 MiB (`LEASE_SLOW_DEFAULT` and `Limits::default` in `src/proto.rs`). The controller waits up to 1,100 ms for the next challenge (`MAX_CHALLENGE_WAIT` in `src/control_session.rs`). The relay uses 2 KiB `Part` chunks and requests an 8 KiB TCP control send buffer (`MuxConfig::for_route` in `src/link.rs`). Bluetooth uses 384-byte chunks (`setup_session` in `src/engine/sessions.rs`) over GATT. Record the negotiated MTU when available. Apply the TCP buffer estimates below only to the relay. Use the GF-PERF.2 input stream and Method A (a) while sending repeated ~1 MiB ClipData messages, (b) while sending a ~5 MiB file and, if the feature produces one, a TransferOffer ≤ 2 MiB, and (c) while idle for comparison. Record input latency p95 and max, `expired` count, and effective ClipData and file throughput in KiB/s for each condition.

  Under R-3 of the design errata, an 8 KiB send buffer yields roughly 4–6 KiB of effective payload per RTT on Linux. At 250–300 ms RTT, ClipData and TransferOffer throughput through a relay can fall to ≤ 20 KiB/s. Use measured figures as the final GF-PERF results. Report unacceptable throughput as evidence for a design decision such as `TCP_NOTSENT_LOWAT` in D-04.

  The product owner must record the slow-route latency threshold on the results sheet before the run. The building plan defers measured slow-route latency to GF-PERF. X-PERF-SLOW-ROUTE requires the written threshold to pass. In every run, require zero `expired` events while large messages are in flight and input delivery without missing or duplicated events.
- **GF-PERF.6. Wi-Fi and Tailscale direct.** Repeat the idle GF-PERF.2 test and 1 GiB GF-PERF.3 test using Method A. Record ε and the GF-PERF.1 RTT for each separate route. For Wi-Fi, connect both devices to one access point. For Tailscale direct, use two physical networks and verify the direct route with `tailscale ping` before and after. The plan gives thresholds only for wired LAN. The product owner must write the Wi-Fi and Tailscale direct p95 thresholds on the results sheet before the run. Without thresholds, record the measurements and leave GF-PERF.6 pending. In every run, check for zero missing or duplicate `seq` values and zero `expired` events.

## Measurements to record

| Measurement | Units or format | Step |
|---|---|---|
| OS and version, NIC, link speed, `dev-hooks` build, active sink | Text | 0 |
| Timing method (A or B), synchronization source, ε before and after | Text and ms | All |
| LAN RTT min, median, p95, max, and raw throughput | ms and Mbit/s | GF-PERF.1 |
| Idle p95 and maximum input latency, event count, missing or duplicate sequence numbers | ms and count | GF-PERF.2 |
| Input latency p95 and max during 1 GiB transfer, transfer throughput, and SHA-256 match | ms, MB/s, yes/no | GF-PERF.3 |
| Input release times by trial (a, b, b1), return to local control (b1, c), trial count, and maximum | ms and count | GF-PERF.4 |
| Stale input applied after the lease ended | Count | GF-PERF.4d |
| Slow routes: latency p95 and max by condition, `expired` count, throughput, and agreed threshold | ms, count, KiB/s | GF-PERF.5 |
| Wi-Fi and Tailscale direct: RTT, p95 + ε idle and during file transfer, thresholds, Wi-Fi standard and band | ms and text | GF-PERF.6 |

## Pass criteria

1. X-PERF-P95-LAN (GF-PERF.2) requires p95 + ε ≤ 20 ms under Method A, a confirmed native sink, zero missing or duplicate `seq` values, and at least 10,000 events.
2. X-PERF-P95-1GIB (GF-PERF.3) requires p95 + ε ≤ 40 ms, matching file hashes, and zero `expired` events.
3. X-PERF-RELEASE-CABLE requires measured time + 200 ms ≤ 2 seconds in every GF-PERF.4a, b, b1 (both directions), and c trial, and zero stale input events.
4. X-PERF-SLOW-ROUTE requires a written threshold met under Method A, zero `expired` events, zero missing or duplicate input events, and a recorded effective throughput.
5. X-PERF-WIFI-TS (GF-PERF.6) requires a product-owner p95 threshold recorded before the run and p95 + ε within the applicable threshold on both routes under Method A. `tailscale ping` must confirm a direct route before and after the run. Require zero missing or duplicate `seq` values, zero `expired` events, and matching file hashes after the transfer. X-PERF-WIFI-TS cannot pass without written thresholds.

This gate requires the physical runs above. Automated tests and L-14/L-07 provide separate evidence.

## Matrix cells covered

GF-PERF covers these Table B items and no `os/role/feature/route` grid cells: X-PERF-P95-LAN (GF-PERF.2), X-PERF-P95-1GIB (GF-PERF.3), X-PERF-RELEASE-CABLE (GF-PERF.4), X-PERF-SLOW-ROUTE (GF-PERF.5), and X-PERF-WIFI-TS (GF-PERF.6). [Capability matrix](../matriks-kemampuan.md)

## If a test fails

Record the failed trials with raw data, logs, versions, and ε. Mark the relevant item `failed`. Retain slow trials and the original targets. If the timing method is unavailable and the measurement is invalid, mark the item `not-implemented` or `blocked-on-manual-step`, as applicable. The product owner must document any change to these initial thresholds before the next run.

## Results sheet

```
Date:                   Commit:               Tester:
Controller: OS/version:      NIC/link:          Target: OS/version:      NIC/link:
Build (dev-hooks):        Active sink (native/record):      Adapter (evidence or "unverified"):
Timing method: A | B     Synchronization source:      initial epsilon=  ms  final epsilon=  ms
GF-PERF.1 : RTT min/median/p95/max=          throughput=
GF-PERF.2 : event=    p95=  ms   max=  ms   missing/duplicate sequence numbers=      -> X-PERF-P95-LAN:
GF-PERF.3 : p95=  ms   max=  ms   throughput=  MB/s  SHA match?  expired=   -> X-PERF-P95-1GIB:
GF-PERF.4 : (a) n=  max=  ms   (b) n=  max=  ms   (b1 incoming) n=  max=  ms   (b1 outgoing) n=  max=  ms   (c) n=  max=  ms   stale input=
            initial reference command:                -> X-PERF-RELEASE-CABLE:
GF-PERF.5 : route= Tailscale relay | BLE    RTT=
            input latency threshold set by the owner (ms):
            idle p95=   ClipData p95=   file transfer p95=   expired=   throughput=  KiB/s   -> X-PERF-SLOW-ROUTE:
GF-PERF.6 : Wi-Fi threshold=  ms  direct Tailscale threshold=  ms (set by the owner before the run)   -> X-PERF-WIFI-TS:
            Wi-Fi: RTT=   idle p95+eps=   during file transfer=   missing/duplicate sequence numbers=   expired=
            Tailscale direct (did tailscale ping show a direct connection?): RTT=   idle p95+eps=   during file transfer=   missing/duplicate sequence numbers=   expired=
```

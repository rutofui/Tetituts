# GF-BLE — Bluetooth without IP, Bluetooth with IP, and slow-route lease measurements

Gate status is pending. The [two-Mac baseline](hasil/adb28455cfeaaad072cf52e367bf7996c5a12df8/GF-BLE.md) reproduced loss of control during large transfers. The [flow control retest](hasil/adb28455cfeaaad072cf52e367bf7996c5a12df8/GF-BLE-pacing.md) records the subsequent engine changes on the same radios. The installed apps kept their LAN session. Desktop validation with all IP routes disabled remains open.

## Objective

Use two devices with physical BLE adapters to verify pairing, input, clipboard text, and files up to the size limit without an IP route. Under D-18, the same TLS transport runs over a GATT pipe with logical channels. Verify route selection when BLE and IP are both available, and measure whether the slow-route lease parameters work over BLE.

The source criteria are the Bluetooth-only row in `BUILDING_PLAN.md` section 2 and the Bluetooth row in section 8. Local evidence L-16(d) verifies TLS, control, and the data channel over a simulated single-pipe BLE link. Physical radios, adapters, and devices are required for this gate.

## Devices and prerequisites

- Use at least two devices with Bluetooth LE adapters. Record OS and version, adapter model, and supported radio roles (central, peripheral, or both). This gate can cover `<os>/*/*/ble` only for participating operating systems. Each OS requires a working BLE adapter implementation in `platform/ble` under matrix rule 3b.
- Standard desktop builds include the `ble` Cargo feature. Both computers start with Bluetooth off on a new profile. A reduced build with `--no-default-features` requires `--features ble` for these checks.
- Grant Bluetooth permission to the app (H-2). On macOS, this is the `local.tetituts.desktop` bundle. On Windows and Linux, follow and record the OS permission or BlueZ requirements.
- For GF-BLE.2–.6, have a way to disable every IP route on both sides. Turn off Wi-Fi, Ethernet, and Tailscale, or use airplane mode with Bluetooth still active. Have one IP route you can restore for GF-BLE.7.
- Record distance, radio interference, and the physical Bluetooth mouse used for GF-BLE.8. Start with the devices less than 1 m apart. Record changes to distance and obstructions.
- Use six-digit pairing and explicitly open the 60-second pairing window.
- For GF-BLE.9, use a build with `dev-hooks` under K-9 only for measurement. The `TETITUTS_LATENCY_LOG` timestamps use a monotonic clock per host. Compare timestamps only within the same host.

## Step 0. Build and launch

1. Build with `cargo build --locked --manifest-path desktop/Cargo.toml`. Follow the OS steps in [GF-MAC2](GF-MAC2.md), [GF-WIN](GF-WIN.md), [GF-X11](GF-X11.md), or [GF-WL](GF-WL.md).
2. On both computers, turn on **Settings → Advanced → Bluetooth** and grant access when the OS prompts. Enable incoming connections on the computer acting as a peripheral. In **Connect a computer → Other ways to connect → Bluetooth**, check incoming availability independently of **Find computers**. Scan from the central. If a device supports only one role, reverse the discovery direction and record that restriction. Either device can subsequently control the other with permission.
3. Record the adapter, permission status, `AppState.support` labels, `backends.radio.scan` and `backends.radio.advertising`. Check that denying permission, switching off a radio and retrying report the correct role. Confirm that leaving the panel stops scanning while incoming connections remain available. Save Bluetooth off and back on without restarting. A disabled radio must stop scans and advertising, release any active BLE session and leave IP connections usable. A simulated link alone leaves the physical gate pending.

## Test steps

- **GF-BLE.1. Adapter capabilities and discovery.** Start Bluetooth discovery on both devices. Before pairing, verify that each device reports its radio roles and the other device appears as a candidate from `ble`. Unsupported combinations of adapter roles must display their limitation. BLE addresses use `ble://<id>` with an identifier of at most 64 bytes ([`MAX_BLE_ID_BYTES`](../../src/routes.rs)).
- **GF-BLE.2. Pairing without IP.** Disable IP routes on both devices. Pair over Bluetooth and verify the same six-digit code appears on both screens. Pairing must succeed on channel 0, and the peer must be saved with a `ble://<id>` address.
  Record the time from successful pairing to the first online control session separately from any later reconnect. On macOS, check that the old notification subscription ends and a new one can receive the first write. Record any timeouts even if the next attempt succeeds. Leave pairing codes, identifiers and payloads out of the logs.
- **GF-BLE.3. Input.** Move focus to the target. Type and move the mouse in the target's test area, then hold a key and leave the target's focus. Input must arrive without duplicate or missing keystrokes or clicks. Held keys must release when the lease ends. When both roles are supported, repeat with the controller as peripheral and as central. Record which role combinations pass.
- **GF-BLE.4. Clipboard text.** Copy short text and then about 1 MiB of text on one device and paste on the other. See [`Limits::max_clip_text_bytes`](../../src/proto.rs). Record transfer durations and verify the text arrives intact with matching hash or length.
- **GF-BLE.5. Files up to the size limit.** Send a small file, a file near the 5 MiB slow-route limit, and a file just over it. See [`Limits::max_file_bytes_slow`](../../src/proto.rs). Files at or below the limit must arrive with a matching SHA-256. The larger file must be rejected with a clear Bluetooth route size-limit message. IP routes are deliberately off for this step, so the app should only offer routes that are available. Test the D-18 offer to switch to IP during GF-BLE.7. With IP available and `ble` still the active route, send an oversized file and check whether the app offers an IP route. Record throughput in KiB/s and successful data connections.
- **GF-BLE.6. Concurrent control and transfer.** While a file is transferring on the data channel, request a lease, move the input, and send text. Input must keep working with no `expired` events. D-18 gives channel 0 priority.
- **GF-BLE.7. Bluetooth and IP together.** Enable IP and Bluetooth on both sides for a paired peer. Under D-14, Tetituts tries LAN, manual addresses, Tailscale, then Bluetooth. It should connect via IP with a fast route. Disable IP during the session and start route selection again. The app may reconnect over BLE after verifying identity again. Select the target again to start control, as described in `BUILDING_PLAN.md` section 2. Restore IP and wait for the local address to appear. Between transfers, disconnect and reconnect. Confirm the new connection uses IP. Record the active route at each stage. One fingerprint must correspond to a single device entry.

  Also pair over Bluetooth with IP disconnected and no saved LAN address. Disconnect in **Devices**, restore LAN on both computers and choose **Reconnect** while discovery is still in progress. Check that a discovered LAN address can be used immediately. Repeat with multicast blocked. The discovery wait after a local address returns lasts up to 2.5 seconds. Authentication and connection time are separate. Check that Bluetooth remains available as a fallback. Repeat and choose **Cancel connection attempt** during the wait. Verify that the connection stays closed until another explicit request. Restore the original network settings.
- **GF-BLE.8. Physical Bluetooth mouse and interference.** Repeat GF-BLE.3 with a physical Bluetooth mouse active on the controller. Then repeat under radio interference, for example with many nearby 2.4 GHz devices or at greater distance. Record the conditions. Input must remain correct. If the link drops, held keys must release at lease expiry and the peer must recover without pairing again.
- **GF-BLE.9. Measure the slow-route lease over BLE.** The target lease and the grant deadline each last 1500 ms. After a grant or a response, the controller waits up to 1100 ms for the next challenge. The engine caps the default response interval at 200 ms. Each response needs a challenge. See `session_lease_timing` in `src/engine/mod.rs` and `ControllerLease` in `src/control_session.rs`. The lease guarantee requires RTT below 750 ms.

  BLE sends large control messages in 384-byte `Part` chunks. Channel 0 queues one pending write at a time. The platform can hold eight outgoing GATT packets before the radio drains them. File data uses separate channels with a 120 s I/O deadline. Record both write and notification limits. They can differ and can change after subscription. Check whether both Hello messages advertise `BLE_CREDIT_PACING`. With this capability, the sender limits outstanding bytes to 1,024 on the control channel and 960 on each data channel. See `src/engine/sessions.rs`, `src/ble_link.rs` and `platform/ble/src/pipe.rs`.

  1. Measure app or BLE RTT and record minimum, median, p95, and maximum. Use `Ping` and `Pong` logs from the `dev-hooks` build or another method documented by the tester. Record the method.
  2. Keep a lease active for at least 30 minutes, the runbook's proposed duration unless the product owner sets a different duration. Count `expired` and `ended` events in `TETITUTS_LATENCY_LOG` under K-9.
  3. During that interval, send about 1 MiB of ClipData and a 5 MiB file together. Type while both transfers are in progress. Compare the received text, key order and file digest. Record expired leases, input latency and throughput. Try the opposite direction with explicit permission. Verify a file one byte over the limit is rejected before the recipient sees an offer.
  4. Measure the time from lease request to `Grant` against the 1500 ms grant deadline.
  5. Disable Bluetooth on one device or suspend the target process without a clean disconnect. Measure when the controller returns to local control and when keys release on the target. Begin AP timing at Bluetooth shutdown or process suspension. The slow-route criterion is measured time + 400 ms ≤ 2 seconds. See [Measuring release timing](README.md#measuring-release-timing-ap).

  Record any measurement outside the limit and mark the check `failed`. Parameter changes, including D-05's 1500 ms lease limit, belong outside this gate.
- **GF-BLE.10. Repeat features by OS.** For each participating operating system, test at least `controller/capture`, `target/inject`, `both/clipboard_text`, `both/file_transfer` (up to 5 MiB), `both/drop_zone`, and `both/clipboard_files` on the `ble` route. Test clipboard files only when the payload fits the slow-route limit. Test `controller/broadcast` only when repeating it with subset evidence from at least three devices under matrix rule 3c. Test `both/drag_native` only when repeating GF-DRAG on this route with a separate results sheet. The feature still requires GF-DRAG.

## Measurements to record

| Measurement | Format | Step |
|---|---|---|
| OS and version, adapter model, and supported radio roles | Text | 0, GF-BLE.1 |
| Passing combinations of central and peripheral roles | Text | GF-BLE.3 |
| Pairing, input, and 1 MiB text results | Passed/failed and duration | GF-BLE.2–.4 |
| Files ≤ 5 MiB and matching hash, and oversized-file message | Yes/no and text | GF-BLE.5 |
| Whether the app offers an IP route for an oversized file when IP is available | Yes/no | GF-BLE.7 |
| Throughput and number of successful data connections | KiB/s and count | GF-BLE.5 |
| Active route at each Bluetooth and IP stage | lan/ble/... | GF-BLE.7 |
| Radio interference conditions and distance | Text | GF-BLE.8 |
| RTT minimum, median, p95, maximum, and measurement method | ms and text | GF-BLE.9.1 |
| `expired` and `ended` events during measurement | Count and duration in minutes | GF-BLE.9.2–.3 |
| Time from request to Grant | ms | GF-BLE.9.4 |
| Time to return to local control and release held keys | ms | GF-BLE.9.5 |
| Results by feature and OS on the BLE route | Passed/failed | GF-BLE.10 |

## Pass criteria

1. GF-BLE.1 reports each device's radio roles before pairing. Devices appear as `ble` candidates within 60 seconds in 3 of 3 attempts. Unsupported role combinations display their limitation, with zero silent failures.
2. GF-BLE.2–.5 succeed without an active IP route. Confirm IP is off on both devices and the active route is `ble`. Pairing works, input has zero lost or duplicate keystrokes out of 200 characters, 1 MiB text has matching hash or length, and files up to 5 MiB have matching SHA-256. Larger files are rejected with a clear size-limit message and only available routes can be offered.
3. GF-BLE.6 has zero `expired` events during transfer and zero lost or duplicate keystrokes out of 200 characters typed during transfer.
4. GF-BLE.7 follows D-14 route selection, keeps one entry per device, and offers an IP route for oversized files when `ble` is active and IP is available.
5. GF-BLE.8 has zero lost or duplicate keystrokes out of 200 characters with the physical Bluetooth mouse active and under interference. If the link drops, AP release timing is measured time + 400 ms ≤ 2 seconds and the peer recovers without pairing again.
6. GF-BLE.9 achieves zero `expired` events at RTT p95 < 750 ms, including while sending about 1 MiB of ClipData and a file of about 5 MiB. Request to `Grant` is ≤ 1500 ms. Return to local control and key release each satisfy AP measured time + 400 ms ≤ 2 seconds. Record the measured values as the final BLE slow-route results. The plan in `BUILDING_PLAN.md` section 8 specifies that input must meet a latency target during BLE transfer and leaves the p95 threshold open. Before the run, the product owner must set a threshold and record it on the results sheet. A run with no written threshold cannot pass. At RTT p95 ≥ 750 ms, leave X-LEASE-SLOW-BLE unassessed. Mark GF-BLE.9 `not-implemented`, record the RTT conditions, and repeat at a shorter distance or with less interference.
7. For GF-BLE.10, each repeated feature and OS meets the measurable criteria in the same OS runbook step, such as zero lost or duplicate keystrokes in 200 characters and matching file hashes. Apply the 5 MiB file limit and the AP adjustment of + 400 ms. Advance `<os>/<role>/<feature>/ble` only if the feature passes here and in the relevant OS functionality gate.

## Matrix cells covered

Under matrix rule 3, this gate covers `macos/*/*/ble`, `windows/*/*/ble`, `linux/*/*/ble`, and `linux_wayland/*/*/ble` for participating operating systems and features repeated and passed in GF-BLE.10. The relevant OS functionality gate must also pass and Step 0 must verify the OS's BLE adapter. Table B items are X-BLE-NOIP (GF-BLE.2–.6), X-BLE-PLUS-IP (GF-BLE.7), and X-LEASE-SLOW-BLE (GF-BLE.9). See [the capability matrix](../matriks-kemampuan.md).

## If a test fails

Record the step, radio roles and conditions, logs, and OS and adapter versions. Mark the check `failed` without a partial claim and keep the affected BLE cells `pending-validation`. Record unsupported radio roles as limitations and retain the cells. If permission or an adapter is unavailable, mark the check `blocked-on-manual-step (H-2)`. If X-LEASE-SLOW-BLE fails, report measurements to the D-05 decision owner without changing parameters in this runbook.

## Results sheet

```
Date:                   Commit:               Tester:
Device 1: OS/version:      adapter:      radio role:
Device 2: OS/version:      adapter:      radio role:
Build (ble enabled? dev-hooks for timing?):   Bluetooth on in Settings → Advanced?   H-2 permissions:
Selected adapter (evidence or "unverified"):
GF-BLE.1 :       GF-BLE.2 (IP confirmed unavailable?) :       GF-BLE.3 (role pairing) :
GF-BLE.4 : duration=      GF-BLE.5 : <=5 MiB hash=  throughput=  KiB/s   over limit: message=
GF-BLE.6 :       GF-BLE.7 : route stage 1=  stage 2=  stage 3=      GF-BLE.8 : condition=  result=
GF-BLE.9 : RTT min/median/p95/max=   method=     duration=  min  expired=    request->Grant=  ms
           ClipData ~1 MiB: expired=    file ~5 MiB: expired=    returned to local control in=  ms
           Input latency p95 threshold during transfer (set by the owner before the run):      result:
GF-BLE.7 : file over the limit with IP available: did the IP offer appear?
GF-BLE.10 : feature x OS -> passed | failed | not-implemented (without rerunning the test)
Table B items: X-BLE-NOIP=   X-BLE-PLUS-IP=   X-LEASE-SLOW-BLE=
```

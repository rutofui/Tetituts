# GF-BLE exploratory results on two Macs, 2026-12-28

**Gate status remains `pending-validation`.** The engines delivered 1 MiB of text and a 5 MiB file intact over physical Bluetooth LE. Control expired 11.929 s into the combined workload while the peer remained online. The installed Tetituts apps kept a separate LAN connection.

The [flow control retest](GF-BLE-pacing.md) covers the subsequent changes to the BLE queue, TLS scheduling and simultaneous connections. The results below apply to the original revision.

## Test conditions

- Both checkouts were clean at `adb28455cfeaaad072cf52e367bf7996c5a12df8`. Two automated test processes ran on macOS 27.4 (26D5036l), arm64. The MacBook Pro reported BCM_4388 and the Mac mini reported BCM_4388C2. Both supported central and peripheral roles. Distance, interference and physical mouse use were unmeasured. Times below are UTC.
- Bluetooth was enabled in both installed apps, version `0.1.33-local.63`. An established TCP socket on the Mac mini matched the MacBook Pro's advertised LAN address. IP remained available to the machines throughout. No network change, desktop re-pairing or failover was attempted.
- The tests used temporary copies of [the BLE adapter](../../../../platform/ble/src/macos.rs) with a separate GATT service and two private characteristics. CoreBluetooth access was granted. The raw probe used [BleLink](../../../../src/ble_link.rs) without the core's `net` feature.
- The engine runs used the same physical transport with [TestPeer](../../../../src/testkit/net.rs), `net` and `testkit`. Each run created disposable identities, paired over TLS and checked `Ble` and `Slow` on both ends. The test peers had loopback-only TCP listeners and no IP peer addresses. The harness confirmed the test pairing automatically and compared a code-derived marker after pairing. The keyboard source, recording sink and clipboard were in memory. Files used temporary directories.
- [Executable hashes](GF-BLE-binaries.csv) distinguish the installed apps and temporary test programs. The source revision identifies the code used by the probes. The build provenance of the installed apps was not verified against a packaging receipt.

## Discovery and radio

The private service filter found no candidate in 167.79 s while the installed app also advertised. Mac mini logs showed both services registered. A scan for the installed app's UUID saw one candidate. Three fresh scans for either UUID then found that same candidate, each in under 364 ms. All service discovery after connection, subscriptions and data exchange targeted only the private service. The private-filter failure limits what the three successes establish about discovery.

The MacBook Pro opened three fresh connections to the Mac mini. Each round echoed 32 control frames of 64 bytes and 64 data blocks of 1,024 bytes. All 96 frames, 196,608 data bytes per direction and three final acknowledgements matched. The write and notification limits were both 512 bytes. The pooled control round-trip times were 57.927 ms minimum, 59.990 ms median, 89.620 ms p95 and 90.679 ms maximum. Waiting for each block's echo yielded 5.755 KiB/s of original payload. [Sanitized round measurements](GF-BLE-radio.csv)

## Engine results

The central was also the controller. Each run required 200 synthetic key-down and key-up pairs in order. Both small runs returned to local focus with no extra keys and zero `lease_berakhir` notices. Each target sent a five-byte readiness file back to the controller. Both controllers rejected a 5 MiB + 1 byte file with a Bluetooth size-limit notice. Neither receiver saw an oversized offer. Focus timings measure the local transition to the remote state. The acknowledgement times include text, input, file verification and the reply.

| Controller → target | Text | File | Focus | Events sent while file state was `Running` | Acknowledgement | Result |
|---|---:|---:|---:|---:|---:|---|
| MacBook Pro → Mac mini | 4 KiB | 64 KiB | 96.004 ms | 218 of 400 | 8.423 s | passed |
| Mac mini → MacBook Pro | 4 KiB | 64 KiB | 92.774 ms | 269 of 400 | 8.429 s | passed |

Both received files matched SHA-256 `c2a19b29e9a734066ffb748d00176ca95e52545a0b0afe9e73f085740aeb97f8`. Payload byte at offset `k` was `(31 * k + 7) % 251`. The larger runs used the same pattern, with the MacBook Pro controlling the Mac mini.

| Load after the readiness exchange | Observation | Control continuity |
|---|---|---|
| 1 MiB text and 5 MiB file | At 06:42:55.598 focus returned locally about 11 s after acquisition. The last transfer snapshot showed zero bytes. The client exited before the target reported losing the route. | failed |
| 1 MiB text alone | At 06:46:06.249 control expired 12.132 s after focus. The controller and target still reported online with RTT buckets of 680 and 670 ms. | failed |
| 5 MiB file alone | At 06:46:52.115 control expired 9.656 s after focus. The controller and target still reported online with RTT buckets of 400 and 540 ms. The receiver advanced from 65,523 to 262,092 bytes over the next 10 s. | failed |

The separate runs recorded an explicit control lease expiry on both sides. The Mac mini received all 200 key pairs before expiry in each run. Both peers were still online 10 s later when the harness stopped. These runs did not establish final payload integrity. The RTT buckets are snapshots. The unloaded echo percentiles do not measure latency during transfers.

## Continuous observation

The first connection attempt preceded the host opening its pairing window. The next attempt succeeded. Control stayed active for 45.007 s without bulk traffic. Eleven controller RTT samples fell between 40 and 70 ms. At 06:49:35.482 the controller started the 1 MiB clipboard and 5 MiB file workload. The target received all 200 key pairs in order. The controller recorded lease expiry 11.929 s into the workload. Both peers still reported online, an RTT bucket of 700 ms and a file offer in `Accepted` at zero bytes.

The receiver subsequently reported `Suspended`. It verified all 1,048,576 text bytes at 06:50:36.728, 49.353 s after its own control expiry. The sender reported `Offered` again and first recorded nonzero file progress at 06:50:38.951. The receiver saw `Running` at 06:50:42.527. The test left the connection open without requesting control again.

**Payload integrity passed.** At 06:56:13.673 the Mac mini verified all 5,242,880 file bytes against SHA-256 `8fe7b73f659d909daa4328740dd7b0b197b9ac615dbbe82c8bcabcd4ac49148f`. From the first receiver sample at 65,523 bytes to verification, 5,177,357 more bytes arrived in 331.144 s on that host's monotonic clock, averaging 15.27 KiB/s. The controller received the digest acknowledgement and confirmed `Done` after 398.492 s from starting the mixed workload, including the initial delay. The receiver observed no extra keystrokes.

**Control continuity failed.** Both engines finished on `Ble` and `Slow`. The final assertion on each side reported `control continuity failed` and exited with status 101. The earlier lease-expiry notice had already been consumed by the diagnostic code.

## Follow-up for debugging

A separate Windows simulation used the working tree and [FakeBle](../../../../src/testkit/ble.rs) with a 512-byte MTU, 20 KiB/s per direction, 4 ms jitter bound and seed 74. With the same 1 MiB clipboard and 200 key pairs, control expired at a simulated queue depth of 64 messages. At depth 8, all text and key pairs arrived and control stayed active. Each configuration ran once.

The [platform queue](../../../../platform/ble/src/pipe.rs) already limits outgoing traffic to eight packets. The [macOS central](../../../../platform/ble/src/macos.rs) hands packets to CoreBluetooth while it accepts writes without response. The physical run did not measure the backlog inside CoreBluetooth. To test the queueing hypothesis, measure challenge-to-response delay and outstanding writes during both large workloads, keeping the current lease deadlines.

## Release gate disposition

The status terms follow the [gate rules](../../README.md). They apply to the [desktop runbook](../../GF-BLE.md). A pending run uses `not-implemented` even when an engine test exercised part of the feature.

| Step | Status | Evidence or outstanding check |
|---|---|---|
| Step 0 and GF-BLE.1 | `not-implemented` | Both radio roles worked. Repeat stock discovery, permission and toggle tests in the desktop app. |
| GF-BLE.2–.5 | `not-implemented` | Repeat with all IP routes unavailable, manual code comparison, native input and the system clipboard. |
| GF-BLE.6 | `failed` | The engine lost control during transfer on real radios. Repeat the concurrent workload after correcting the failure. |
| GF-BLE.7 | `not-implemented` | LAN observed with both radios enabled. Failover, restoration and duplicate peer checks remain open. |
| GF-BLE.8 | `not-implemented` | Physical mouse and interference tests remain open. |
| GF-BLE.9 | `failed` | Lease continuity failed during the workload. The 30-minute timing run, owner-defined input threshold, loaded RTT distribution and forced-disconnect release measurements remain open. |
| GF-BLE.10 | `not-implemented` | Native OS functionality and route combinations remain open. |

Keep `X-BLE-NOIP`, `X-BLE-PLUS-IP`, `X-LEASE-SLOW-BLE` and all desktop support cells pending. The observations isolate the symptom to control under load. They do not establish the cause or justify changing lease deadlines.

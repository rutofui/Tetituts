# Bluetooth LE flow control on two Macs, 2026-12-28

This follow-up uses the [original two-Mac setup](GF-BLE.md#test-conditions). The stock engine lost control 11.929 s into a mixed load. That result remains the baseline for the original revision. These retests used temporary builds derived from that revision with the changes below. The desktop gate stays `pending-validation`.

Both test engines used physical CoreBluetooth radios, a separate GATT service, temporary identities and TLS. Each side checked for a slow BLE route and the new capability in the other side's Hello. Input and clipboard contents stayed in memory. Files used temporary directories. The installed apps and machine networking remained available. The test processes had no IP peer addresses. Times are UTC.

## Tracking the failure

The MacBook Pro controlled the Mac mini. Each mixed load used 1 MiB of text, a 5 MiB file and 200 synthetic key presses with matching releases. After pairing, the fixture checked a short clipboard marker, a five-byte file in the reverse direction and rejection of a 5 MiB + 1 byte file. It then held control for 45 seconds before starting the load. Only the fixture's observation deadline increased.

| Build | Observation |
|---|---|
| First credit limit | The receiver saw all 400 input events but lost control after 8.664 s. Text arrived after 134.883 s. The file offer waited behind the text and missed the 60 s answer deadline. The sender reported `no_answer` and the receiver reported `setup_timeout`. |
| Smaller windows and file signaling between text fragments | The file reached `Running`. Control expired on the receiver after 4.582 s. Its sink contained 217 raw events. The run stopped early because the final acknowledgement required all 400 events. |
| Wait for credit before sealing the next TLS record | The mux kept input available for batching and priority scheduling during radio backpressure. The receiver verified all 200 key pairs at 07:42:11.842, 7.218 s after the load began. The full text matched at 07:48:57.426, after 412.802 s. |

The first attempt at each of the last two builds paired successfully but missed the fixture's 45 s deadline for establishing the control session. A fresh run with identical binaries established control in both cases. These attempts are separate from the tests of control continuity after connection.

## Full load with TLS record scheduling

**Control stayed active until release.** After 45.019 s at idle, the controller started the load at 07:42:04.624. The receiver verified the 5,242,880-byte file at 07:54:24.531. Its SHA-256 matched `8fe7b73f659d909daa4328740dd7b0b197b9ac615dbbe82c8bcabcd4ac49148f`. The controller checked the 32-byte acknowledgement and `Done` at 07:54:24.965. Both test processes exited successfully with zero lease expirations and no extra keys.

The reported completion time increased from 398.492 s in the baseline that lost control to 740.339 s in this run. Signal strength at discovery also changed from −45 to −67 dBm. The observations do not isolate the throughput cost of pacing. The first file progress sample came after the input burst, so this run alone does not establish typing during the file data phase.

| Endpoint and interval | RTT snapshots | Minimum | Median | p95 | Maximum |
|---|---:|---:|---:|---:|---:|
| MacBook Pro, idle | 11 | 40 ms | 90 ms | 160 ms | 160 ms |
| Mac mini, idle | 11 | 50 ms | 100 ms | 150 ms | 150 ms |
| MacBook Pro, load | 183 | 40 ms | 170 ms | 320 ms | 590 ms |
| Mac mini, load | 184 | 60 ms | 190 ms | 380 ms | 500 ms |

These periodic keepalive buckets describe the connection. Per-event input latency and the full RTT distribution require separate measurement.

## Input during the file data phase

The next build waited for the sender to reach `Running` with a 192 KiB file before copying 48 KiB of text and emitting 200 simulated key pairs. The receiver verified the order, complete text and SHA-256 digest before acknowledging. Each side checked the route again and released control. The controller then disconnected, reconnected to the same identity without another pairing, regained focus and sent a key down. The receiver acknowledged the held key with a small file. The controller requested a second disconnect without sending key up.

| Controller → target | Events emitted during `Running` | Time from file request to acknowledgement | Reconnect after explicit Connect | Return to local focus after second disconnect |
|---|---:|---:|---:|---:|
| Mac mini → MacBook Pro | 400 of 400 | 31.746 s | 3.792 s | 84 ms |
| MacBook Pro → Mac mini | 400 of 400 | 26.972 s | 3.414 s | 50 ms |

Both targets received the full text and ordered keys without an expired lease. Both files matched `084bc66093e88385caacac5676ce1be14ba1e8930456eac1062ecc820071b237`. Each target released the held key exactly once on the final disconnect. The MacBook Pro as controller needed a second attempt to start the session after pairing. Its first attempt timed out after 45.004 s, before transfer. The reconnect column covers an explicit reconnect after a working session.

## From pairing to control on macOS

Three first attempts with the MacBook Pro as central reached the 45 s observation deadline after pairing. No transfer had started. To isolate this transition, the same computers ran three shorter tests with the overlap build and timestamped callbacks. All three succeeded. The MacBook Pro reported a live control session 6.016, 5.081 and 5.066 s after pairing.

Each run recorded six `AddrInUse` results while the pairing pipe was still draining. The MacBook Pro closed the old pipe about 3 s after pairing. The Mac mini saw a new subscription for each control session and accepted the first write on all six subscriptions, including pairing. These successful runs identified redundant connection attempts. They did not reproduce or explain the earlier timeouts.

The next build waits on the calling thread for the same device's disconnect callback. CoreBluetooth stays free to finish the old connection on its own queue. The wait uses at most 4 s of the existing 15 s connection deadline. A duplicate notification callback leaves the active pipe in place.

With this change alone, both runs recorded zero `AddrInUse` results. The first established control after 5.285 s. The second reproduced the timeout. The client received its disconnect callback at 08:11:58.461 and saw active notifications 55 ms after requesting the next connection. The host saw neither an unsubscribe nor a new subscription. Three writes reached its GATT callback without a pipe to deliver them to. The first arrived at 08:11:58.638. The client timed out after 45.006 s. A local disconnect callback alone was insufficient.

The subsequent build explicitly turns off notifications for the previous pipe before cancelling the connection. If CoreBluetooth omits the notification callback, a 750 ms timer cancels only that pipe. The timer checks pipe identity so it cannot close a newer session with the same device.

**All five completed pairings reached a control session.** Each time, the Mac mini observed an unsubscribe followed by a new subscription. It delivered all ten first writes across the pairing and control connections. The MacBook Pro recorded zero `AddrInUse` results and no timer fallback.

| Trial | Time to confirm notifications were off on MacBook Pro | Pairing to online on MacBook Pro | Pairing to online on Mac mini |
|---|---:|---:|---:|
| 1 | 83.403 ms | 6.988 s | 6.955 s |
| 2, after initial connection retry | 52.590 ms | 5.195 s | 5.162 s |
| 3 | 55.782 ms | 5.902 s | 5.842 s |
| 4 | 56.371 ms | 6.117 s | 6.092 s |
| 5 | 55.427 ms | 5.039 s | 5.002 s |

There were six initial connection attempts in the five short trials. In trial 2 the MacBook Pro disconnected 576 ms into the first connection, before the pairing prompt or a subscription on the Mac mini. The same host remained open and the next attempt succeeded. The logs do not identify the original cause of this early disconnect. The final adapter patch allows one retry on a connection reset before returning a pipe to the engine, within the same 15 s deadline. It does not retry pairing messages, authentication or permission failures.

An additional run without callback instrumentation repeated the 192 KiB file, 48 KiB clipboard text and 400 input events from MacBook Pro to Mac mini. All 400 events were emitted during `Running`. The target verified every pair, text and digest. The controller confirmed completion after 30.410 s. There was no loss of control. Explicit reconnect took 1.823 s without pairing again. After the final disconnect the controller returned to local focus in 71 ms and the receiver recorded one release for the held key.

## Unresponsive peer with a held key

The final build reversed the roles. The Mac mini controlled the MacBook Pro. In two separate runs the test wrapper suspended just one isolated process with `SIGSTOP` and resumed it with `SIGCONT`. The radios and desktop apps stayed on. Each receiver observed exactly one simulated key down and one release. Both runs ended with local control and exit code 0 on both machines.

| Paused process | Pause duration | Observation on the other computer | Upper bound | With the 400 ms margin |
|---|---:|---|---:|---:|
| Mac mini controller | 3.009 s | MacBook Pro released the held key | 1.431 s | 1.831 s |
| MacBook Pro target | 3.006 s | Mac mini returned to local focus | 1.141 s | 1.541 s |

Each bound uses the active computer's monotonic clock. Its timer starts before sending the key down or the acknowledgement that the key is held. The opposite process waits at least 1 s after receiving that trigger before suspension. Subtracting only that fixed second leaves transport and scheduling delays in the bound. Both bounds, rounded up to whole milliseconds, meet the 2 s criterion with the margin included. This measures recovery on the running computer. The suspended process cannot deliver input until it resumes.

## Local regression checks

The [engine test](../../../../tests/ble_link.rs) exercises both endpoints with a 512-byte MTU, 20 KiB/s each way, a 64-message queue, jitter up to 4 ms and seed 74. It checks session identity, transfer start during text delivery, ordered input, file contents and control continuity. A separate local run with the full 1 MiB and 5 MiB payloads confirmed both payloads and 400 events in 342.935 s with zero expired leases. The original [queue-depth comparison](GF-BLE.md#follow-up-for-debugging) used text and input alone.

In the simulated crossed-dial test, focus failed in 10 of 20 trials before preserving the pending outbound link during teardown. After the fix, one of the first 20 trials failed. A separate diagnostic run passed 50 times and the original integration test then passed 50 consecutive trials. The [network regression test](../../../../src/engine/net/tests.rs) checks that the selected connection can still open a data channel.

On Windows, 1,616 tests passed across the core library, BLE and slow-link integration tests, control, pairing, sharing, IPC snapshots, the BLE adapter and the desktop suite. The signed-installer and 1 GiB file tests were ignored. The desktop suite ran serially after an updater test reported an installation in progress during a parallel run. The BLE adapter and core passed Clippy with warnings denied. The core also compiled without default features. Each Mac passed all 28 adapter library tests, including the early reset retry and disconnect tests.

## Remaining desktop checks

The tests used simulated input and clipboard backends. The disconnect and suspension checks affected only the isolated peers. The [desktop runbook](../../GF-BLE.md) still calls for native input and clipboard, disabled IP routes, route failover and restoration, interference tests, a 30-minute timing run and release checks with the desktop backends. Keep the support matrix pending.

## Build identification

All temporary cores started from `adb28455cfeaaad072cf52e367bf7996c5a12df8`. Hashes identify the LF patches applied in the isolated builds. The second patch replaces the first. The third applies on top of the second. The overlap build also preserves the winning connection after simultaneous dials and alternates long transfer manifests with clipboard text.

| Patch | SHA-256 |
|---|---|
| First credit limit | `f8ac45a0c2e811821751bc2bebaca2538cb49eac573221c19ce11e226b48d743` |
| Smaller windows and file signaling | `ec25877289f8ac0b505670b414f20b2f0c609d91c7040ffe931cb6a9d43a2d66` |
| TLS record scheduling, incremental | `182e56a15896314b47028c65a62c72d35dff01d37266876236f6b7027dfe525f` |
| Overlap build, incremental | `58541618404fe5319b25a5251467472a5d4def02e8e1fbe30e48d3e9e8c0a36a` |
| macOS disconnect handling alone on the overlap build | `a04b0c60d04f11ca9fbd92e9425d766fd61822f1d9a252717ded975b0ccf1abd` |
| macOS disconnect handling with explicit unsubscribe, replacing the previous patch | `027abc0f05581e9d0d1312dd81d7713bd81c972ee742f60ccb63a952d49fce62` |
| Early disconnect retry, incremental | `d721c04a99e4dc2e469da1707a53d98253ae0e37b3b7dfabcd0957c779e9a710` |

[Binary hashes](GF-BLE-binaries.csv) distinguish each pair of executables. The overlap fixture had SHA-256 `a17713b1e0295ff59719da9ee44a5a9e1b8f0ee61e773c3c70e091d08e4837ff`. The suspension fixture had SHA-256 `750e7648092af0b3b095253f2eb7e1439dfe75e8d5e0011466d3ce59c08ac18c`.

# GF-TS — Tailscale across two networks and slow-route lease measurements

Gate status is pending. No hardware runs are recorded. Leave capability-matrix cell statuses pending when only local evidence is available.

## Objective

Verify that two devices on the same tailnet and different physical networks can pair and work over a tailnet IP address and a MagicDNS name, both directly and through a relay. Verify that diagnostics identify connection failures when grants or a firewall block the application port. Measure whether the slow-route lease parameters work on a real relay.

See the Tailscale row in `BUILDING_PLAN.md` section 2, the approval/routing and input responsiveness rows in section 8, and D-05 item 3. Local evidence L-13 uses Tailscale on a single Mac. It verifies parsing `tailscale status --json`, address selection, and binding. Its traffic does not cross a tailnet, so it does not count for this gate.

## Devices and prerequisites

- Use at least two devices on the same tailnet and different physical networks, such as a home LAN and a hotspot. They must be on separate network segments. Record the OS and version of each device. This gate covers `<os>/*/*/tailscale` only for participating operating systems.
- Run Tailscale and sign in to the tailnet on both devices (H-5). Confirm `tailscale ip -4` returns an address. Setting up the account and tailnet requires a manual step.
- For GF-TS.6, have permission to change the tailnet grants or ACLs and the target OS firewall. Mark GF-TS.6 `blocked-on-manual-step` if that access is unavailable.
- To obtain a relay path, use a network or tailnet that blocks direct UDP, such as restrictive NAT or blocked outbound UDP, or test while a direct path has yet to form. Confirm the path with `tailscale ping`. If you cannot establish a relay, mark GF-TS.4 and GF-TS.7 `blocked-on-manual-step`.
- Pair the devices on this network with a six-digit code and explicitly open the 60-second pairing window. Tetituts pairing is required even when both devices are on Tailscale.
- Use the default application port `24832`. Enable incoming connections on that port. Restrict grants to `tcp:24832`. [`DEFAULT_PORT`](../../desktop/src/profile.rs)
- For GF-TS.7, build with `dev-hooks` under K-9 solely for measurement. Use a build without `dev-hooks` for functional testing. `TETITUTS_LATENCY_LOG` uses each host's monotonic clock. Compare timestamps only within the same host.

## Step 0. Build and launch

1. Build the desktop app on each participating device using `cargo build --locked --manifest-path desktop/Cargo.toml`. Follow Step 0 in the OS runbook for additional instructions: [GF-MAC2](GF-MAC2.md), [GF-WIN](GF-WIN.md), [GF-X11](GF-X11.md), or [GF-WL](GF-WL.md).
2. Run Tetituts on the default port. In **Connect a computer → Other ways to connect**, confirm the Tailscale section shows the client status, local tailnet IP, and local MagicDNS name. Detection runs `tailscale status --json` with a [two-second timeout](../../src/tailscale.rs). Record the message as well as the client state. When the client requires sign-in or device approval, verify the message identifies the action needed even though both use the same stopped state.
3. Confirm the native adapter is selected. WS-40 tracks this step, and the plan specifies no adapter diagnostic flag. Record `AppState.support` labels and relevant OS functionality gate results. If selection cannot be established, record “not verified” and leave the gate pending.
4. Use `tailscale status` and `tailscale ip -4` to record the tailnet IP and MagicDNS name of each device and whether the peer is online.

## Test steps

- **GF-TS.1. Different physical networks.** Confirm both devices are on different physical networks and record the visible SSID, ISP, or public address. Confirm LAN discovery via mDNS lists no peer candidates, so the test cannot use the LAN path.
- **GF-TS.2. Tailnet IP.** On the controller, enter the manual address `100.x.y.z`, first with the port and then without it. Pair and move focus to the target. Verify the connection succeeds and the route is `tailscale`. Direct is fast and relay or unknown is slow under [`route_class`](../../src/routes.rs). Repeat with the tailnet IPv6 address when available, for example `[fd7a:...]:24832`.
- **GF-TS.3. MagicDNS.** Switch to a MagicDNS name with a port, such as `device.tailnet.ts.net` or `device-name` when using a short name. Verify the name resolves and the connection succeeds. A device with the same authenticated fingerprint must have a single entry. Turn MagicDNS off or enter an incorrect name and run the check again. Expect `NameNotResolved` while the tailnet IP still works.
- **GF-TS.4. Direct and relay paths.** Run `tailscale ping <peer>` before and after each test and record whether the path is direct, a DERP relay, or a peer relay. Run GF-TS.2 once over a direct path and once over a relay. Both must work. In **Workspace → Devices**, compare the indicated route with the active peer in `tailscale status --json`. Check `Active`, `CurAddr`, `PeerRelay` and `Relay` as described in the [Tailscale guide](../../desktop/TAILSCALE.md#how-tetituts-uses-tailscale). An idle peer's home relay alone cannot verify a relayed connection. Repeat after a path change on the same session. Confirm a 5 MiB file succeeds and a file one byte larger is rejected before an offer on a relayed path. Retry the larger file once both peers report a direct path.
- **GF-TS.5. Tailnet peers.** In the Tailscale section, select **Check Tailscale**. Status is also read at launch and every 60 seconds, per final review 1 C-1. An online peer with a Tailscale IP should appear as a candidate. Offline peers should be absent, and a peer already connected through the tailnet should be marked paired.
- **GF-TS.5b. Automatic fallback (C-1).** Pair two devices on the same LAN with the controller role active. Move the target to a network where only the tailnet can reach it, without pairing again. The controller should reconnect over `tailscale` within about two minutes, allowing for a 60-second probe and dial backoff. Restart the controller and confirm it reconnects to the same tailnet IP. Record the time to reconnect.
- **GF-TS.6. Port access denied.** Test three variants and restore the original configuration after each one. (a) Revoke the controller's `tcp:24832` grant to the target in the tailnet policy. (b) Close the port in the target OS firewall. (c) Stop Tetituts on the target and keep Tailscale running. Run **Check connection** against the target in **Connect a computer → Other ways to connect → By address**, and run `tailscale ping`. The app action uses the `diagnose` command in `desktop/src/cmd_net.rs`. Expect `tailscale ping` to succeed in (b) and (c) while the app connection fails. Record the observed `DiagCode` and advice from [the connection check](../../src/netdiag.rs). Expect `Timeout` or `Refused` according to the block, and check that guidance covers grants, the firewall, and whether the app is listening without assuming a single cause. Restore grants and the firewall, restart the app if stopped, and verify the connection works again.
- **GF-TS.7. Measure the slow-route lease over a relay.** Use a relay confirmed by GF-TS.4. Start a new session on the confirmed relay. Measure the 1500 ms target lease, 1500 ms grant deadline and 200 ms default heartbeat interval. After a grant or a response, the controller waits at most 1100 ms for the next challenge (`src/control_session.rs`). The engine caps the 400 ms slow-route interval at the fast interval in `session_lease_timing`. A response still requires a challenge. Control timing stays conservative on Tailscale even when file transfers qualify for direct limits. Slow-route defaults include 2 KiB `Part` chunks, an 8 KiB control socket send buffer, a 120 s data I/O deadline, a 5 MiB limit per file and up to 1 MiB of plain text. See `src/engine/mod.rs`, `src/link.rs`, `src/proto.rs` and `src/routes.rs`. The `ControllerLease` erratum requires RTT below half the lease duration, or < 750 ms.
  1. Measure relay RTT with `tailscale ping -c 30 <peer>`. Record minimum, median, p95, and maximum.
  2. Keep an active lease on the target for at least 30 minutes with no user activity. This is the runbook's proposed duration and the product owner can set a different duration. Count `expired` and `ended` lease events on the app indicator or in `TETITUTS_LATENCY_LOG` using the `dev-hooks` build under K-9.
  3. During that interval, send about 1 MiB of ClipData text and one file of about 5 MiB over the relay. Verify the full text at the destination and compare the saved file with the source. Record transfer durations and expired leases. If text takes longer than five seconds, check that active progress keeps the request alive. During a separate transfer, make a new local copy before the text arrives and confirm it survives. The R-3 erratum estimates 4–6 KiB per RTT of effective slow-route payload on Linux. Record observed throughput in KiB/s.
  4. Measure lease request to `Grant` from the log and compare it with the 1500 ms grant deadline.
  5. Suspend the target process with `kill -STOP` or the OS equivalent without closing TCP. AP starts at suspension. The controller must return to local control within measured time + 400 ms ≤ 2 seconds. The slow-route lease is 1500 ms. Resume with `kill -CONT` and confirm the old session stays inactive. See [Measuring release timing](README.md#measuring-release-timing-ap).

  Record and mark the test `failed` if an `expired` event occurs at RTT < 750 ms or measured time + 400 ms exceeds 2 seconds. If relay RTT p95 is ≥ 750 ms, this run cannot assess X-LEASE-SLOW-TS. Record measured values as D-05 input, mark GF-TS.7 `not-implemented` with the note “RTT p95 < 750 ms was not achieved,” and repeat in another relay environment or DERP location. Parameter changes, including D-05's 1500 ms lease limit, belong outside this gate.
- **GF-TS.8. Repeat features by OS.** On a `tailscale` route, test at least `controller/capture`, `target/inject`, `both/clipboard_text`, `both/clipboard_files`, `both/file_transfer`, and `both/drop_zone` for every participating OS. For file transfer, use up to 5 MiB over a relay and the fast-route limit on a direct path. Test `controller/broadcast` only when repeating it with subset evidence from at least three devices under matrix rule 3c. Test `both/drag_native` only when repeating the GF-DRAG steps over this route, with a separate results sheet. The feature still requires GF-DRAG. Follow the procedures and criteria in the Matrix cells covered section of GF-MAC2, GF-WIN, GF-X11, or GF-WL. Apply the 5 MiB relay size limit and AP adjustments of + 200 ms for direct and + 400 ms for relay. Record each cell separately by path.

## Measurements to record

| Measurement | Format | Step |
|---|---|---|
| OS and version, physical network, tailnet IP, and MagicDNS name | Text | 0, GF-TS.1 |
| Path from `tailscale ping` (direct, relay, or peer relay) | Text per test | GF-TS.4 |
| Tailnet IP and correct and incorrect MagicDNS results | Yes/no and code | GF-TS.2, .3 |
| `DiagCode` and advice for each port-access variant | Code and text | GF-TS.6 |
| Relay RTT minimum, median, p95, and maximum | ms | GF-TS.7.1 |
| `expired` and `ended` events during the measurement | Count and duration in minutes | GF-TS.7.2–.3 |
| Time from request to Grant | ms | GF-TS.7.4 |
| ClipData and file throughput over relay | KiB/s | GF-TS.7.3 |
| Time to return to local control when the target is suspended | ms | GF-TS.7.5 |
| Results by feature and OS on the Tailscale route | Passed/failed | GF-TS.8 |

## Pass criteria

1. GF-TS.2 and .3 work across two physical networks, with no LAN candidates, and pairing succeeds.
2. GF-TS.4 works on direct and relay paths, each confirmed by `tailscale ping`.
3. GF-TS.6 produces useful diagnostic distinctions across the three variants without assuming one cause. The connection works again after restoration.
4. For GF-TS.7 on a relay with RTT p95 < 750 ms, record zero `expired` events, including while transferring about 1 MiB of ClipData and a file of about 5 MiB. Every request receives `Grant` within 1500 ms. After suspending the target, the controller returns to local control within AP measured time + 400 ms ≤ 2 seconds. The old session stays inactive after the target resumes. Record measured values as the final Tailscale slow-route results. RTT p95 ≥ 750 ms cannot be scored under GF-TS.7.
5. For GF-TS.8, each repeated feature and OS meets the measurable criteria in the same OS runbook step, such as zero lost or duplicate keystrokes in 200 characters, position difference ≤ 1 px, matching file hashes, and AP release timing with the route adjustment. Promote `<os>/<role>/<feature>/tailscale` only if that feature passes here and in the applicable OS functionality gate.

Automated tests and L-13 do not count.

## Matrix cells covered

Under matrix rule 3, this gate covers `macos/*/*/tailscale`, `windows/*/*/tailscale`, `linux/*/*/tailscale`, and `linux_wayland/*/*/tailscale` for participating operating systems and features repeated in GF-TS.8. Each covered feature must pass here and in the relevant OS functionality gate. Table B items are X-TS-MAGICDNS (GF-TS.3), X-TS-IP (GF-TS.2), X-TS-DIRECT and X-TS-RELAY (GF-TS.4), X-TS-PORT-DENIED (GF-TS.6), and X-LEASE-SLOW-TS (GF-TS.7). See [the capability matrix](../matriks-kemampuan.md).

## If a test fails

Record the step, error code, `tailscale status` and ping output, and logs. Mark the check `failed`, make no partial claim, and keep affected Tailscale cells `pending-validation`. Distinguish environmental issues such as tailnet policy and NAT from app defects. Repeat in another environment when needed. If X-LEASE-SLOW-TS fails, report measurements to the D-05 decision owner without changing parameters in this runbook.

## Results sheet

```
Date:                   Commit:               Tester:
Device 1: OS/version:      physical network:      tailnet IP:      MagicDNS:
Device 2: OS/version:      physical network:      tailnet IP:      MagicDNS:
Functional build (no dev-hooks?):   Timing build (dev-hooks):   Selected adapter (evidence or "unverified"):
GF-TS.1 :        GF-TS.2 (v4/v6) :        GF-TS.3 (correct/incorrect) :
GF-TS.4 : direct ping=    relay ping=    direct result=    relay result=
GF-TS.5 :
GF-TS.6 : (a) code=  advice=    (b) code=  advice=    (c) code=  advice=    recovery=
GF-TS.7 : RTT min/median/p95/max=      duration=  min  expired=      request->Grant=  ms
          ClipData ~1 MiB: duration=   expired=      file ~5 MiB: duration=   expired=   throughput=  KiB/s
          freeze->return to local control=  ms     did the previous session resume?
GF-TS.7 : RTT p95 < 750 ms? (if not, mark not-implemented and repeat in another environment)
GF-TS.8 : feature x OS x route (direct/relay) -> passed | failed | not-implemented (without rerunning the test)
Table B items: X-TS-MAGICDNS=  X-TS-IP=  X-TS-DIRECT=  X-TS-RELAY=  X-TS-PORT-DENIED=  X-LEASE-SLOW-TS=
```

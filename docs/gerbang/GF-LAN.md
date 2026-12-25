# GF-LAN: mDNS, blocked multicast, cable disconnection, and multiple targets on a physical LAN

Gate status: Pending. This gate requires physical devices. Local evidence alone cannot advance a matrix cell.

## Objective

Use a physical network to verify that two devices discover one another with mDNS/DNS-SD (`_tetituts._tcp.local.`, [`SERVICE_TYPE`](../../src/discovery.rs)), manual IP and hostname connections still work with multicast blocked and report distinct errors, cable or network disconnection releases input and recovers, and one controller controls three physical targets (required for `X-MULTI-3` under “Multiple devices” in Section 8 of the building plan). The source criteria appear in Sections 2 and 8 of `BUILDING_PLAN.md`, including the “Consent and routes” and “Disconnection” rows. L-12 covers two local profiles on one host. This gate requires separate devices.

## Devices and prerequisites

- Use at least two devices on the same L2/L3 segment. Use wired Ethernet for the cable disconnection steps. One device can use Wi-Fi for mDNS. GF-LAN.9 requires four physical devices, one controller and three targets. A mix of operating systems is recommended. If any required device is unavailable, mark GF-LAN.9 `not-implemented` and leave GF-LAN pending. Record each device's OS and version. To cover more than two operating systems, use a separate Device 1/2 block for each pair and run GF-LAN.1–.8 in each block, for example macOS and Windows in the first block and Linux X11 and Wayland in the second.
- Use a router, access point, or switch that can block multicast, for example via AP or client isolation, IGMP snooping without a querier, separate VLANs, or a firewall rule for UDP 5353. If these controls are unavailable, mark GF-LAN.4 `blocked-on-manual-step`.
- Pair the two devices using the six-digit code before GF-LAN.5. On the receiver, select **Connect a computer** to open the pairing window for 60 seconds (WS-50).
- Grant macOS **Local Network** permission (H-1b). The OS firewall must permit incoming TCP on the app port (default `24832`, [`DEFAULT_PORT`](../../desktop/src/profile.rs)) and UDP 5353 for mDNS.
- Run every GF-LAN step with a desktop build without `dev-hooks`. GF-LAN.6, .8, and .9 use AP release measurements with a visible clock and a raw input viewer at the target. Use GF-PERF for measurements that require lease logs from a `dev-hooks` build. [Measuring release timing (AP)](README.md#measuring-release-timing-ap)
- Use a screen recorder or camera at ≥ 30 fps (60 fps recommended) and a raw input viewer on each target.

## Step 0. Build and launch

1. Build the desktop app on each device with `cargo build --locked --manifest-path desktop/Cargo.toml`, without `dev-hooks`. Follow Step 0 in each OS runbook for additional requirements: a signed macOS bundle via `desktop/packaging/install-dev.sh`, MSVC and WebView2 on Windows, Linux Tauri packages for X11, and the `wayland` feature for Wayland. On Wayland, turn on **Settings → Advanced → Wayland** and restart. [GF-MAC2](GF-MAC2.md), [GF-WIN](GF-WIN.md), [GF-X11](GF-X11.md), [GF-WL](GF-WL.md)
2. Launch one instance per device on the default port. Leave additional `--profile` instances closed so that their sessions cannot affect the result.
3. Verify native adapter selection. WS-40 covers platform selection through `cfg` in `desktop/src`, and the plan did not specify a diagnostic flag. Record the app's report, including the `AppState.support` labels (WS-53), and the relevant OS functional gate result (GF-MAC2, GF-WIN, GF-X11, or GF-WL). If you cannot verify the native adapter, record “unverified” and leave the gate pending.
4. Record OS and version, hostname, addresses (`ipconfig`, `ip addr`, or `ifconfig`), and whether the interface is Ethernet or Wi-Fi.

## Test steps

- **GF-LAN.1. Bidirectional discovery with mDNS enabled.** Connect two devices to the same segment with multicast enabled. Open **Connect a computer** on both. Each must show the other by device name and omit itself (self-advertisements with its own `id` are ignored, D-14). Advertisements must omit Tailscale addresses in `100.64.0.0/10` and `fd7a:115c:a1e0::/48` ([`advertisable_ip`](../../src/discovery.rs)). If available, run `dns-sd -B _tetituts._tcp` on macOS or `avahi-browse -r _tetituts._tcp` on Linux to confirm the same service from outside the app. Record the output.
- **GF-LAN.2. Connect from discovery.** Select **Connect a computer** on both, then **Connect** next to the receiver’s name on the controller. Compare the six digits. Select **Codes match** on both, or **Codes don’t match** if they differ. On the controller, choose **Mouse & keyboard** and **Allow and pair**. Review the request and select **Allow and pair** on the receiver. Switch focus to the target. Confirm that it receives input and that the route is `lan`.
- **GF-LAN.3. Devices with the same name.** Give two devices the same name, or record matching hostnames. Expect two distinct entries with unique hostnames of the form `tetituts-<id8>.local.` (D-14), with neither entry replacing the other.
- **GF-LAN.4. Block multicast.** Block multicast between the devices using client isolation or a firewall rule, then restart discovery. Confirm that the candidate is absent as expected. Open **Connect a computer → Other ways to connect → By address** and try (a) a numeric IP and port, (b) a hostname and port, and (c) an IP alone, using the default port. Pair and connect by each manual route. A paired device must remember the last address (`last:<address>`, [`REMEMBERED_PREFIX`](../../src/routes.rs)). Check that the app distinguishes paired and discovered devices.
- **GF-LAN.5. Distinct connection errors.** On the controller, use **Check connection** under **By address** in **Connect a computer** for each condition below. Open **Technical details** to record the failing step, code (`DiagCode`) and advice. Repeat the check on a known paired address and verify that it identifies a paired computer. A successful TLS probe alone cannot confirm pairing. Checking must leave trust and pairing windows unchanged.
  1. Unresolvable name such as `missing.invalid:24832`. Expect `NameNotResolved` or `NoAddresses`.
  2. An unreachable or unresponsive IP, for example an unused subnet address with packets dropped. Expect `Timeout` (3 seconds for resolution and 3 seconds per connection attempt, [`DiagOptions`](../../src/netdiag.rs)).
  3. A reachable device with the app stopped or the wrong port. Expect `Refused`.
  4. The target is listening but uses an unpaired or untrusted identity. Remove trust at the target or use an unpaired device. For a completed handshake with an unknown identity, expect `UntrustedPeer` at the trust step and advice to check the address. If negotiation fails earlier, record the TLS error separately.
  5. A firewall actively rejects traffic. Expect `PermissionDenied` or `Refused`, depending on the OS. Record the observed code.
- **GF-LAN.6. Disconnect Ethernet.** Pair the devices and establish control. Hold one modifier and one mouse button while the target has focus, then disconnect the controller's Ethernet cable. Repeat with the target's cable. Record five trials per side. Confirm release of every session key and button at the target, and return to local control on the controller. Both measurements must meet measured time + 200 ms ≤ 2 seconds under AP. Use cable disconnection as the reference, visible in the same recording as the target's raw input viewer. GF-PERF.4 records the equivalent lease-log measurements.
- **GF-LAN.7. Reconnect.** Reconnect Ethernet. Confirm that the peer comes online without pairing again and focus remains local until the user crosses the edge again (D-05). Confirm input arrives after the user crosses and no stale input executes.

  For a delayed reconnect, review a Broadcast monitor and a file destination before the interruption. Make a new copy while disconnected. During the connection attempt, verify that Broadcast and Sharing show **Connecting…** and hide the previous monitors and folder. An attempted clipboard send must stay local. Once the peer reconnects, confirm that no old copy arrives and no broadcast starts. Select the monitor again, verify the file draft and review the destination again. Choose **Send to** to share the existing clipboard explicitly. Verify the exact text and then try a fresh automatic copy with the relevant permissions enabled.
- **GF-LAN.8. Disconnect Wi-Fi.** Repeat GF-LAN.6 by turning off Wi-Fi on a wireless device. Apply the same expected results.
- **GF-LAN.9. Three targets (required for `X-MULTI-3`).** Connect controller A and physical targets B, C, and D over LAN. Record the OS of each. Pair B, C, and D only with A, and check the peer lists on B and C to confirm that they are not paired with each other. Arrange A, B, C, and D in that order in A's layout. Open a raw input viewer and editor on each target and record all screens at 60 fps.
  - **a. Chained focus.** Cross from A to B, then directly from B to C to D, and back from D to C to B to A. Avoid returning to A midway through the chain. Type 50 random characters at each target. Repeat for five rounds. Measure from the frame where the cursor touches the edge to the frame where it appears on the next device.
  - **b. Relay clipboard and files via A.** Copy about 1 KiB of Unicode text with accents, CJK, and emoji on B and paste on C. Copy three files on B and paste on C. Include a ~10 MiB file, a nested directory, and a Unicode name. Then drop another ~10 MiB file with a unique name such as `gflan9b-<date>.bin` into B's drop zone and select C from Devices. Compare SHA-256 on B and C. Search A's entire disk, including the app data directory, under administrator or root permissions. Use `find / -name 'gflan9b-*' 2>/dev/null` under `sudo` on macOS/Linux or `where /r C:\ gflan9b-*` in a Windows administrator shell.

    A file search after the transfer detects only files left behind. Start monitoring writes on A before the drop and stop after delivery. On macOS, use `sudo fs_usage -w -f filesystem` filtered by the app process name or PID. On Linux, use `sudo inotifywait -m -r -e create,modify,moved_to` on app data, temporary paths (`$TMPDIR` and `/tmp`), and A's receive folder. On Windows, use Process Monitor with Process Name set to the app and Operation filtered to `CreateFile` and `WriteFile`. Save the log. B and C must communicate only through A.
  - **c. Broadcast to subsets.** Select {B, C} and type 100 random characters. Then select {C, D} and type 100 characters.
  - **d. Slow or disconnected target.** (1) Broadcast to {B, C, D} and type 100 characters. Partway through, disconnect D's Ethernet cable for 10 seconds and reconnect it. (2) Repeat, this time freezing D's app for 10 seconds before resuming, using `kill -STOP <pid>` on macOS/Linux or Sysinternals `PsSuspend` or Resource Monitor → Suspend Process on Windows. (3) With focus on D outside Broadcast, freeze D, switch focus to C using the device selector, and type 50 characters.

## Measurements to record

| Measurement | Units or format | Step |
|---|---|---|
| OS and version, interface type, and IP of each device | Text | 0 |
| Whether the other device appears on each side and the displayed name | Yes/no and text | GF-LAN.1, .3 |
| `dns-sd` or `avahi-browse` output, if available | Text | GF-LAN.1 |
| Multicast blocking method, including device or rule | Text | GF-LAN.4 |
| Success for manual IP, hostname, and IP without a port | Yes/no | GF-LAN.4 |
| `DiagCode` and advice for each error | Code and text | GF-LAN.5 |
| Key release and return to local control, raw and +200 ms under AP using video | ms | GF-LAN.6, .8 |
| Recovery without pairing again | Yes/no | GF-LAN.7 |
| Each participating OS that qualifies for the LAN route, from the Device 1/2 blocks | Text | 0, GF-LAN.1–.5 |
| Missing and duplicate characters per target and target-to-target switch time | Count and ms | GF-LAN.9a |
| Hashes of B-to-C text and files (clipboard and drop zone), peer lists for B and C, whether the drop-zone file appeared on A during an admin/root search, app file writes during the transfer, and monitoring tool and log path | Hex, text, and count | GF-LAN.9b |
| Characters received by each target during Broadcast | Count | GF-LAN.9c, .9d |
| Stale input and stuck keys at D, release time at D, and return to local control at A (AP) | Count and ms | GF-LAN.9d |

## Pass criteria

All criteria must pass. Apply criteria 1–5 to each Device 1/2 block and criterion 6 once per run.

1. GF-LAN.1–.3. Both devices discover the other, omit their own entry, connect from discovery via the `lan` route in .2, and remain separate entries when they share a name in .3.
2. GF-LAN.4. With multicast blocked (the candidate is absent), manual IP and hostname connections succeed.
3. GF-LAN.5. The five scenarios distinguish name resolution failure, timeout, refusal, and untrusted TLS at a minimum. Advice varies with the failure and reflects uncertainty where the cause is ambiguous.
4. GF-LAN.6 and .8. In every trial, measured key and button release time and return to local control time each meet measured time + 200 ms ≤ 2 seconds under AP. Zero stale inputs execute after the lease ends.
5. GF-LAN.7. The connection recovers without pairing again or automatically resuming remote control.
6. GF-LAN.9 (`X-MULTI-3`). All four substeps pass.
   - **a.** Zero missing or duplicate characters at each target and zero stuck keys at the previous target. Each target-to-target switch takes < 500 ms from the first frame where the cursor touches the edge. Waiting for the previous 750 ms lease to expire, with a heartbeat every 200 ms, would take 550–750 ms ([`LEASE_FAST_DEFAULT`](../../src/proto.rs)). A result below 500 ms demonstrates that switching precedes lease expiry even allowing more than 30 ms for the resolution of the 60 fps recording. The normal LAN grant arrives well within this interval.
   - **b.** Text matches and the three clipboard files have identical source and destination SHA-256. The drop-zone file also matches. An administrator or root search finds no copy on A, and the write log shows that A did not stage the transfer data (D-13). Check for any new `gflan9b-*` or transfer-sized file in app data, temporary paths, and the receive folder. Record small log and status writes separately. B and C are not paired. The disk search and live monitoring are both required.
   - **c.** Selected targets receive 100/100 identical characters, and unselected targets receive zero.
   - **d.** B and C each receive 100/100 characters with none missing or duplicated while D is slow or disconnected. A can still change focus or Broadcast, and the UI shows D as unavailable. In (1), input at D releases within measured time + 200 ms ≤ 2 seconds under AP. After resuming in (2), D applies zero stale inputs and leaves zero keys stuck. In (3), A resumes sending to C within measured time + 200 ms ≤ 2 seconds under AP, and C receives 50/50 characters.

Automated tests provide separate evidence from this physical gate.

## Additional hostname check

For GF-LAN.4–.5, use a test hostname that resolves to both IPv6 and IPv4. Arrange for the preferred address to time out and the other family to reach the paired device. Check the resolver order on the controller. Run **Check connection**, then connect manually with the same hostname and verify the device identity. Repeat with the address families reversed. Record which address succeeded and the elapsed time for each operation.

Both paths try up to four distinct addresses, keeping a candidate for each family when available. The manual connection shares one time budget across resolution and connection attempts. Diagnostics allow a separate timeout for each attempt.

## Additional control recovery checks

These checks supplement GF-LAN.6–.9. Use a test network with a controllable delay and a raw input viewer on the target.

- Start a switch, return locally before the target replies, and immediately select the same target again. The late first reply must leave capture local. Only the second accepted request can take control. Repeat with the delay longer than both request deadlines. Restoring the connection must leave control local.
- Press a key locally while waiting for a switch, then disconnect the destination or revoke control before releasing the key. Both ends of the keystroke must stay local. With all other activity stopped, check that the controller can restart.
- With two controllers paired to one target, start Broadcast from the first and hold a modifier. Request ordinary control from the second. After that request is refused, revoke only the first controller's Broadcast permission. The target must release the modifier. Repeat with ordinary control active and Broadcast refused. Revoking Broadcast alone must leave ordinary control active.

Run the simulated controller and target cases with `cargo test --locked --lib engine::control::tests -- --test-threads=1`. The tests use an injected clock and simulated adapters.

## Matrix cells covered

Under matrix rule 3b, a GF-LAN pass can satisfy the LAN route requirement for `macos/*/*/lan`, `windows/*/*/lan`, `linux/*/*/lan`, and `linux_wayland/*/*/lan`. At least one device of the corresponding OS must pass GF-LAN.1–.5 as Device 1 or 2. The environment must match the matrix OS, including X11 for `linux` and the tested compositor for `linux_wayland`. Participation only in GF-LAN.9 does not count. The OS functional gates (GF-MAC2, GF-WIN, GF-X11, and GF-WL, or GF-DRAG for `drag_native`) verify each feature over LAN. Each grid cell also requires the relevant functional gate to pass.

Table B items covered are X-LAN-MDNS (GF-LAN.1–.3), X-LAN-MCAST-BLOCKED (GF-LAN.4–.5), X-LAN-CABLE (GF-LAN.6–.8), and X-MULTI-3 (GF-LAN.9). [Capability matrix](../matriks-kemampuan.md)

## If a test fails

Record the failing step, error code, screenshots, and logs. Mark the item `failed`. Retain `pending-validation` for the affected OS's `…/lan` cells and for the relevant Table B items. Add “GF failed <date>” and the results sheet to Evidence. Identify access point and firewall issues separately from application defects. Repeat an environment-related failure on another segment before claiming a pass.

## Results sheet

```
Date:                   Commit:               Tester:
Build: no dev-hooks [ ]
--- Block k (copy once per pair; one block per pair for GF-LAN.1–.8) ---
Block k: Device 1: os (matrix)=        OS/version:        interface:        IP:        name:
         Device 2: os (matrix)=        OS/version:        interface:        IP:        name:
         Selected adapter (evidence or "unverified"):
GF-LAN.1 : passed | failed | blocked-on-manual-step (H-n)   evidence:
GF-LAN.2 :     GF-LAN.3 :     GF-LAN.4 (a/b/c) :
GF-LAN.5 : case 1 code=   case 2 code=   case 3 code=   case 4 code=   case 5 code=
GF-LAN.6 : per trial (AP, raw / +200 ms): key release=  ms  returned to local control in=  ms  disconnected side:
GF-LAN.7 :     GF-LAN.8 :
--- End block k ---
GF-LAN.9 : A: OS=     B: OS=     C: OS=     D: OS=     B and C are unpaired with each other [ ]
           a: missing/duplicate characters by target=      max edge-crossing time=  ms
           b: text hash=   hashes for the 3 files=   B->C drop zone hashes match=   found on disk A? (must be no; search with admin/root access)=   file write log on A (tool/path; transfer data files written? must be no)=
           c: {B,C}= / D=     {C,D}= / B=
           d: (1) B/C=   release D (AP)=  ms   (2) stale input at D=   stuck input at D=   (3) A->C (AP)=  ms  C=
Participating OSes in this run (LAN route requirement per OS; count only devices 1/2 from blocks where GF-LAN.1–.5 passed; devices used only for GF-LAN.9 do not count):
Table B items: X-LAN-MDNS=   X-LAN-MCAST-BLOCKED=   X-LAN-CABLE=   X-MULTI-3=
```

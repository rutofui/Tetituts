# Connect Tetituts over Tailscale (v2)

Use Tailscale to connect two computers on different physical networks. Tailscale provides IP connectivity. Tetituts uses its own TCP/TLS listener, device pairing, and control permissions.

## Verification status

Tetituts has yet to be tested between two devices on a tailnet over a direct or relay route, or with the application port blocked. Local check L-13 verified address selection, listener binding, and parsing `tailscale status --json` on one Mac. The traffic stayed on that Mac. The [GF-TS hardware test](../docs/gerbang/GF-TS.md) defines the per-OS checks required before marking a Tailscale route as verified. See the [capability matrix](../docs/matriks-kemampuan.md) for current results. The steps below describe the v2 design (D-14, WS-16, WS-53).

The core (`src/tailscale.rs`, `src/netdiag.rs`, and `src/routes.rs`), desktop commands, and UI for six-digit pairing, Tailscale connections, and diagnostics are implemented and passed automated tests on one Mac. The `tailscale` route has code status `app-compiled` on macOS and Windows x64 and `adapter-compiled` on Linux. All Tailscale routes have validation status `pending-validation`.

## How Tetituts uses Tailscale

- **Pairing.** Compare the six-digit code displayed on both devices. The v2 commit-reveal design (D-08) replaces the manual certificate or fingerprint exchange from v1. **Allow pairing** opens a 60-second window (WS-50), which closes after three failed attempts and never extends automatically. Devices still pair in Tetituts when they connect over Tailscale.
- **Finding the target.** Enter a tailnet IP or MagicDNS name in **Settings → Network**, with an optional port. The default is `24832` (`desktop/src/profile.rs:16`). IPv6 addresses can be entered without brackets. See `RouteTarget::parse_input` in `src/routes.rs:326`. The Tailscale section (WS-53) shows client status, the local device's IP and MagicDNS name, and online tailnet peers. Users can also search the tailnet. Tetituts checks Tailscale status at startup and every 60 seconds. It doubles the interval up to 16 times the base interval while Tailscale is stopped or the CLI is unavailable (`NetTuning::tailscale_auto` and `auto_probe_tailscale` in `src/engine/mod.rs`). This replaces D-14's on-demand probing after final review C-1. Paired peers remember their last successful address.
- **Detecting Tailscale.** Tetituts runs `tailscale status --json` with a two-second timeout and a bounded output size (`src/tailscale.rs:42,44,468`). It finds the CLI with `locate_cli` (`src/tailscale.rs:371`). The CLI supplies the client state, the local IP and MagicDNS name, and online peers with Tailscale IPs. Tetituts does not use Tailscale LocalAPI (D-14). The status interface exposes only state and addresses, so the UI cannot distinguish a signed-out client from a stopped one (WS-16 blocker).
- **Discovery order.** Tetituts excludes Tailscale address ranges (`100.64.0.0/10` and `fd7a:115c:a1e0::/48`) from mDNS advertisements (`src/discovery.rs:280,302`). On a tailnet it uses the entered address or the Tailscale peer list. It tries LAN, manual, Tailscale, then Bluetooth addresses for each device (D-14, `RouteBook::attempt_order`).
- **Automatic Tailscale fallback for devices paired on a LAN (C-1).** When `tailscale status` reports `Running`, `Net::apply_tailscale` (`src/engine/net.rs`) adds Tailscale route candidates for trusted peers. Tetituts can reconnect through the tailnet after LAN and manual addresses fail, without pairing again. A node name is a hint. Tetituts binds a node to a peer only after a TLS session verifies the pinned certificate at that node's tailnet IP. Either an incoming or outgoing connection can establish the binding. Subsequent attempts use that IP and mark the candidate `paired_hint`. Before binding, Tetituts tries up to four online nodes that are still unbound, prioritizing name matches and rotating other candidates between probes. The wrong node fails certificate verification. The application infers the port from the peer's other IP routes and falls back to `24832`. A large tailnet can require several probes when names differ. This requires the `tailscale` CLI. Automated tests use simulated status data (`lan_fails_then_dial_succeeds_via_tailnet_and_binds_the_node` and `tailscale_is_probed_at_start_and_periodically`).
- **Connection diagnostics.** **Check connection** runs address lookup, TCP connection, and TLS checks through the desktop `diagnose` command (`desktop/src/cmd_net.rs:60`, which sends `EngineCommand::Diagnose`). `DiagCode` (`src/netdiag.rs:32`) distinguishes a name that does not resolve (`NameNotResolved` or `NoAddresses`), a timeout (`Timeout`), refusal (`Refused`), an unreachable destination (`Unreachable`), a local policy block (`PermissionDenied`), a handshake failure (`HandshakeFailed`), and an untrusted or unpaired peer (`UntrustedPeer`). Address resolution and TCP connection each have a three-second default timeout (`src/netdiag.rs:79-84`). When several causes are possible, the diagnostic message gives a set of checks.
- **Direct and relay routes.** Tailscale chooses the connection type. Tetituts treats a `tailscale` route as slow unless `tailscale status` indicates a direct connection. A nonempty `CurAddr` indicates direct. A relay-only or unknown route is slow (`src/tailscale.rs:272-276` and `src/routes.rs:397-411`). Slow routes use a 1,500 ms control lease, a 400 ms heartbeat, and a 1,500 ms grant deadline (`src/proto.rs:1105-1109`), 2 KiB data chunks (`src/proto.rs:38`), an 8 KiB send buffer (`src/link.rs:221`), and a 5 MiB per-file limit (`src/proto.rs:1077`). Tetituts offers another route if available for an oversized file. Clipboard and file transfers are expected to take longer over a relay, and the lease requires an RTT below half of the lease duration (750 ms). GF-TS and GF-PERF are the measurement gates for these design parameters.

## Set up the tailnet

1. Run the Tailscale client on both computers and sign both in to the same tailnet. `tailscale ip -4` should return an address on each. This is manual step H-5.
2. Allow TCP from the controller to the target's Tetituts port in the tailnet policy. If the policy uses grants, scope the port selector to the application port, such as `tcp:24832`. Also allow inbound TCP on that port in the target's OS firewall. The grants and the firewall each apply independently.
3. If you change the default port (`24832`) in Tetituts, use the same value in the grants, firewall, and address you enter. Enable **Accept incoming connections** on the target.
4. Verify that the listener is reachable through the target's tailnet IP. The v2 plan did not specify the listener's bind address, and the old session implementation referenced `desktop/src/peer.rs` prior to WS-30/WS-40. Check the actual listener, for example with `lsof -nP -iTCP:24832 -sTCP:LISTEN` on macOS or Linux, or `Get-NetTCPConnection -LocalPort 24832` on Windows. Record the result in GF-TS.

See the Tailscale documentation for [MagicDNS](https://tailscale.com/docs/features/magicdns), [grants](https://tailscale.com/docs/features/access-control/grants/grants-explained), [grant syntax](https://tailscale.com/docs/reference/syntax/grants), and [connection types](https://tailscale.com/docs/reference/connection-types).

## Pair and connect two devices

1. On each computer, start Tailscale and Tetituts and enable incoming connections.
2. On the target, open **Workspace → Devices**, choose **Add device** if needed and select **Allow pairing on this computer** to open the 60-second pairing window.
3. On the controller, open **Settings → Network**. Choose a peer from the Tailscale section or enter its tailnet IP or MagicDNS name and port. To isolate name resolution from connectivity, try the numeric IP first, then the MagicDNS name.
4. Compare the six-digit codes. If they match, choose **Mouse & keyboard** for this control test, review permissions and confirm on both devices. Tetituts remembers the peer for later connections.
5. On **Workspace → Home**, select the target, choose **Control** with its name and verify input in an empty test document or another area without important work.
6. Run `tailscale ping <ip-or-name>` and `tailscale status` to identify the route. Record `direct`, `relay` (DERP), or `peer-relay`. `tailscale ping` checks the connection between Tailscale daemons. Use a separate check for OS ICMP or the Tetituts application port.

## Troubleshoot a connection

- `NameNotResolved` means that the name did not resolve. Check its spelling, Tailscale status, and MagicDNS. Try the tailnet IP to test connectivity separately.
- If `tailscale ping` succeeds and Tetituts still cannot connect, check that the target app is running. Verify its port, listener address, tailnet grants, and OS firewall rules. A successful ping only verifies that the daemons can reach each other.
- If `tailscale ping` fails, check the status of both devices and the tailnet policy. The ping alone cannot determine which part failed.
- `Refused` usually means there is no listener at the specified address and port, or the connection was explicitly rejected. `Timeout` can mean filtering, an unavailable route, or a listener that did not respond. Check `tailscale ping`, the grants, and the firewall alongside the diagnostic.
- If TCP connects but TLS or pairing fails (`HandshakeFailed` or `UntrustedPeer`), check pairing, trust, and both application versions. Old and new builds can reject each other during the handshake.

## Hardware verification

- [GF-TS](../docs/gerbang/GF-TS.md) covers MagicDNS, numeric tailnet IPs, direct and relay routes, blocked ports, and slow-route lease measurements. Record results from an actual two-device test before marking Tailscale verified.
- L-13 establishes local parsing, address selection, and listener binding. Run GF-TS to establish behavior across a tailnet.
- [GF-PERF](../docs/gerbang/GF-PERF.md) covers latency and input release measurements.

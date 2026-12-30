---
type: process
universe: live
status: verified
verified_on: 2026-12-30
revision: main
consumes: [../objects/connections/peer-record.md, ../objects/connections/route-book.md, ../objects/connections/live-session.md]
produces: [../objects/connections/live-session.md, ../objects/desktop/app-state.md]
---

# Switch an active connection between transports

## Input → Movement → Output

For an eligible [paired computer](../objects/connections/peer-record.md), the engine probes alternate [addresses](../objects/connections/route-book.md). A selected standby replaces the [active session](../objects/connections/live-session.md). The [desktop view](../objects/desktop/app-state.md) shows the current and ready routes.

## Why this shape

Both computers can discover and dial alternate paths. Choosing one side to coordinate the switch avoids competing decisions and keeps a single active input session.

## Steps

1. [`manage_paths`](../../../src/engine/paths.rs#L422) checks eligibility, active use and standby readiness. The computer with the smaller device ID leads selection.
2. [`probe`](../../../src/engine/paths.rs#L328) looks for missing transports. A peer without multi-route support follows the separate [`legacy_upgrade`](../../../src/engine/paths.rs#L390) rules. Each failure doubles the wait before the next attempt, up to 24 seconds. Only a keepalive reply seen by [`check_spares`](../../../src/engine/paths.rs#L197) resets it, because the other computer can close a link right after the handshake.
3. [`choose`](../../../src/engine/paths.rs#L266) compares sampled quality and distinguishes voluntary upgrades from recovery after loss. Busy periods defer voluntary switches.
4. When a spare is accepted, [`promote`](../../../src/engine/paths.rs#L698) retires the old session and starts its replacement. [`on_hello`](../../../src/engine/sessions.rs#L444) exposes the new generation to control and sharing.
5. If reconnection needs a fresh dial, [`maybe_dial`](../../../src/engine/sessions.rs#L838) uses [`dial_after_loss`](../../../src/engine/net/dial.rs#L441) to reprioritize the next batch.

## If you change this

- **Hits** — Check the [path ranking tests](../../../src/engine/paths.rs#L743), session transitions and the [standby routes in PeerView](../../../src/engine/snapshots.rs#L55).
- **Does not hit** — Transport selection does not decide which screen receives pointer focus.

## Surfaces

Network workers report connections to the engine. The [Devices panel](../../../desktop/ui/panels/devices/route.js#L25) labels ready alternatives. The integration test uses loopback and simulated Bluetooth.

## See

[src/engine/paths.rs:422](../../../src/engine/paths.rs#L422) · [Bluetooth failover and return to IP](../../../tests/ble_link.rs#L565)

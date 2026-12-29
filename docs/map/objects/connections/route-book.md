---
type: object
cluster: connections
universe: live
status: verified
verified_on: 2026-12-29
revision: b0002b8
entity: src/routes.rs
---

# Connection addresses (RouteBook)

`RouteBook` keeps the connection targets known for each computer.

## Why this shape

Discovery can withdraw an address that the user also entered manually. The engine needs to remember which sources still supply it.

## Shape

- [`replace_source`](../../../../src/routes.rs#L580) refreshes the entries from one source. [`attempt_order`](../../../../src/routes.rs#L631) builds the candidate list and accounts for a remembered target.
- [`persisted_addresses`](../../../../src/routes.rs#L736) and [`restore`](../../../../src/routes.rs#L766) define which addresses survive a restart.

## Connected to

[`routes`](../../../../src/engine/net.rs#L731) belongs to `Net`. It feeds the dialer and [saved peer records](../connections/peer-record.md). Selection among already connected paths lives in [`Paths`](../../../../src/engine/paths.rs#L118).

## If you change this

- **Hits** — For a new address priority, follow [`control_targets`](../../../../src/engine/net/dial.rs#L324) into [`dial_after_loss`](../../../../src/engine/net/dial.rs#L441), which can reorder the candidates again.
- **Does not hit** — Dial ordering alone leaves the scoring of warm standby connections unchanged.

## Surfaces

Network discovery and manual edits supply targets. The dialer reads them and the engine records successful connections.

## See

[src/routes.rs:538](../../../../src/routes.rs#L538) · [Discovery and manual address precedence](../../../../src/routes.rs#L903)

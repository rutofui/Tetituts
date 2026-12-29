---
type: object
cluster: control
universe: live
status: verified
verified_on: 2026-12-29
revision: b0002b8
entity: src/router.rs
---

# Input focus (Router)

`Router` decides which computer receives input and when focus can move across a display edge.

## Why this shape

Moving onto an edge starts a possible handoff. The controller needs a grant from the destination before it can forward input there.

## Shape

- [`handle`](../../../../src/router.rs#L806) consumes `RouterIn` events and returns `RouterOut` actions. [`tick`](../../../../src/router.rs#L799) advances time-dependent transitions.
- [`edge_target`](../../../../src/router/geometry.rs#L194) resolves the destination. [`on_lease`](../../../../src/router/switching.rs#L300) matches the peer and request before accepting a pending focus grant.

## Connected to

The controller combines [layout geometry](../control/layout-doc.md) with events from the [input source](../control/adapters.md). [`apply`](../../../../src/engine/control/controller.rs#L736) executes the resulting actions.

## If you change this

- **Hits** — For an edge gesture change, inspect [`try_cross_observe`](../../../../src/router.rs#L1271), the [barrier path](../../../../src/router.rs#L1648) and [`observe_edge`](../../../../src/engine/control/controller/edges.rs#L208) for feedback.
- **Does not hit** — Tuning the gesture alone leaves LAN, Tailscale and Bluetooth selection unchanged.

## Surfaces

The controller drives the router. Focus changes feed the [desktop view](../desktop/app-state.md) and control availability.

## See

[src/router.rs:562](../../../../src/router.rs#L562) · [Leaving an edge during handoff](../../../../src/router/tests.rs#L421)

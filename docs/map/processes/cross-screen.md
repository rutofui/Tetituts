---
type: process
universe: live
status: verified
verified_on: 2026-12-29
revision: b0002b8
consumes: [../objects/control/layout-doc.md, ../objects/control/adapters.md, ../objects/connections/live-session.md]
produces: [../objects/control/router.md, ../objects/desktop/app-state.md]
---

# Move the pointer across a screen edge

## Input → Movement → Output

An [input source](../objects/control/adapters.md) reports motion against the active [display geometry](../objects/control/layout-doc.md). The [router](../objects/control/router.md) requests control over the destination’s [connection](../objects/connections/live-session.md). A grant can change the focus in the [desktop view](../objects/desktop/app-state.md).

## Why this shape

A user can move away from the edge or hold a key while the request is pending. The controller has to keep the input destination consistent through that delay.

## Steps

1. [`on_captured`](../../../src/engine/control/controller/capture.rs#L338) handles source events. The controller drains queued inputs through [`settle`](../../../src/engine/control/controller.rs#L639).
2. For observed motion, [`try_cross_observe`](../../../src/router.rs#L1271) selects a destination and checks outward movement and held controls. Barrier activations enter via [`on_activated`](../../../src/router.rs#L1648).
3. [`launch_focus`](../../../src/router/switching.rs#L64) starts a request. The controller executes [`RequestLease`](../../../src/engine/control/controller.rs#L752) for the destination.
4. [`on_lease`](../../../src/router/switching.rs#L300) matches the reply to the pending request. A grant can enter remote focus, while a denial fails the switch. [`cancel_departed_edge`](../../../src/router.rs#L1121) handles an early departure.

## If you change this

- **Hits** — Check edge selection, cancellation, capture mode and the [controller’s focus notification](../../../src/engine/control/controller.rs#L813).
- **Does not hit** — Changing the push gesture does not alter the layout file format.

## Surfaces

The source computer handles capture. The target receives input after control is granted. Home shows the active destination.

## See

[src/router.rs:1271](../../../src/router.rs#L1271) · [Leaving the edge](../../../src/router/tests.rs#L421) · [Input after switching focus](../../../tests/engine_control.rs#L319)

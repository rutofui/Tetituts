---
type: object
cluster: control
universe: live
status: verified
verified_on: 2026-12-29
revision: b0002b8
entity: src/ports.rs
---

# Platform services (Adapters)

`Adapters` supplies the engine with operating system services through Rust traits.

## Why this shape

The engine can use the same operations on several desktops, including when a backend lacks a capability or a test supplies a simulated service.

## Shape

- [`Adapters`](../../../../src/ports.rs#L704) bundles capture, injection, displays, clipboard, session state, OS permissions, power and an optional Bluetooth transport.
- [`os_adapters`](../../../../desktop/src/runtime.rs#L446) selects the platform implementation. [`ble_transport`](../../../../desktop/src/runtime.rs#L507) handles Bluetooth separately.

## Connected to

Input capture feeds the [router](../control/router.md) through the controller. The [clipboard coordinator](../sharing/clip-sync.md) uses a different service from the same bundle.

## If you change this

- **Hits** — For a trait change, inspect the [fallback](../../../../src/ports/fallback.rs), [test doubles](../../../../src/testkit/), and implementations on [Windows](../../../../platform/windows/src/lib.rs#L147), [macOS](../../../../platform/macos/src/lib.rs#L66) and [Linux](../../../../platform/linux/src/lib.rs#L162).
- **Does not hit** — A native capture fix behind the same trait leaves the saved display format alone.

## Surfaces

Desktop startup selects the adapters. The engine derives advertised support through [`compute_caps`](../../../../src/engine/capabilities.rs#L11).

## See

[src/ports.rs:704](../../../../src/ports.rs#L704) · [Adapter construction test](../../../../desktop/src/runtime.rs#L1124)

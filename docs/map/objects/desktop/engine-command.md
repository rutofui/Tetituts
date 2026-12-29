---
type: object
cluster: desktop
universe: live
status: verified
verified_on: 2026-12-29
revision: b0002b8
entity: src/engine/api.rs
---

# Requests to the engine (EngineCommand)

`EngineCommand` expresses a request to the Rust engine from a client such as the Tauri app.

## Why this shape

The engine owns shared state. Each call has its own reply channel, so a caller can receive an answer even when later events update the desktop independently.

## Shape

- [`EngineCommand`](../../../../src/engine/api.rs#L692) defines the operations. [`Reply`](../../../../src/engine/api.rs#L505) defines their successful results.
- [`call`](../../../../src/engine/api.rs#L1722) submits the request and waits. The actor routes calls to [`handle_call`](../../../../src/engine/commands.rs#L8), which can defer lifecycle replies.

## Connected to

[`call`](../../../../desktop/src/app_rt.rs#L159) connects the desktop runtime to `EngineHandle`. The [current desktop view](../desktop/app-state.md) travels back through a separate event path.

## If you change this

- **Hits** — For a new operation, check [`dispatch`](../../../../src/engine/commands.rs#L35) and its client. A new Tauri command also needs [registration](../../../../desktop/src/main.rs#L56) and [command permissions](../../../../desktop/permissions/commands.rs).
- **Does not hit** — An engine-only request does not require a new network message.

## Surfaces

Desktop handlers and test clients submit requests. The actor and its workers complete them.

## See

[src/engine/api.rs:692](../../../../src/engine/api.rs#L692) · [Desktop toggle forwarding](../../../../desktop/src/cmd_state.rs#L280) · [Save reply before a snapshot](../../../../desktop/ui-tests/settings.test.mjs#L304)

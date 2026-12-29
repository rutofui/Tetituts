---
type: process
universe: live
status: verified
verified_on: 2026-12-29
revision: b0002b8
consumes: [../objects/desktop/engine-command.md]
produces: [../objects/desktop/app-state.md]
---

# Refresh the desktop after an engine change

## Input → Movement → Output

A state-changing [command](../objects/desktop/engine-command.md) reaches the actor. When the snapshot is due, the desktop bridge publishes [AppState](../objects/desktop/app-state.md) and mounted panels update.

## Why this shape

The initial snapshot request and the live event stream can finish in either order. An older read must never erase a newer event.

## Steps

1. For example, [`set_listening`](../../../desktop/src/cmd_state.rs#L45) submits a request. [`handle_call`](../../../src/engine/commands.rs#L8) routes it and sends a reply independently of snapshot delivery.
2. The actor calls [`maybe_snapshot`](../../../src/engine/snapshots.rs#L142) from its [event loop](../../../src/engine/mod.rs#L814). It builds and sends a state event when due.
3. The [event bridge](../../../desktop/src/runtime.rs#L90) passes the view to [`publish_state`](../../../desktop/src/app_rt.rs#L216). It preserves newer cached settings, updates the cache and emits the state payload.
4. On startup, [`start`](../../../desktop/ui/lib/state.js#L28) subscribes before requesting [`app_state`](../../../desktop/src/cmd_state.rs#L25). It discards a late initial value after an event. The [app subscriber](../../../desktop/ui/app.js#L410) updates the mounted panels.

## If you change this

- **Hits** — For a snapshot field, check [serialization](../../../desktop/src/ipc.rs), the cached read, live events and the consuming panels.
- **Does not hit** — Changing the initial read race handling leaves the engine’s snapshot interval intact.

## Surfaces

The desktop bridge and JavaScript state module distribute full snapshots. [Transfer progress](../../../desktop/ui/app.js#L190) can also update Sharing between snapshots.

## See

[src/engine/snapshots.rs:142](../../../src/engine/snapshots.rs#L142) · [Event before initial read](../../../desktop/ui-tests/shell.test.mjs#L115) · [One update per panel](../../../desktop/ui-tests/shell.test.mjs#L2406)

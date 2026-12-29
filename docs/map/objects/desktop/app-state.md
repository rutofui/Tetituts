---
type: object
cluster: desktop
universe: live
status: verified
verified_on: 2026-12-29
revision: b0002b8
entity: src/engine/api.rs
---

# Desktop snapshot (AppState)

`AppState` is the snapshot the desktop uses to render the current state of Tetituts.

## Why this shape

The webview needs a consistent starting view even if it opens after the engine starts emitting events.

## Shape

- [`AppState`](../../../../src/engine/api.rs#L1508) combines peer views, focus, transfers, clipboard, layout, pairing, settings and support information.
- [`build_state`](../../../../src/engine/snapshots.rs#L25) assembles the view. [`maybe_snapshot`](../../../../src/engine/snapshots.rs#L142) sends a full state event when the snapshot gate permits it.

## Connected to

The snapshot reflects [session readiness](../connections/live-session.md) and [input focus](../control/router.md). A successful [command reply](../desktop/engine-command.md) can arrive before the view changes.

## If you change this

- **Hits** — For a serialized field, check [IPC fixtures](../../../../fixtures/ipc/), [`publish_state`](../../../../desktop/src/app_rt.rs#L216) and the [panel](../../../../desktop/ui/panels/) that reads it.
- **Does not hit** — Adding a derived display field alone leaves the saved profile format unchanged.

## Surfaces

The bridge caches and publishes snapshots. The webview reads [`app_state`](../../../../desktop/src/cmd_state.rs#L25) and subscribes to later events through [`start`](../../../../desktop/ui/lib/state.js#L28).

## See

[src/engine/api.rs:1508](../../../../src/engine/api.rs#L1508) · [IPC snapshot tests](../../../../tests/ipc_snapshot.rs#L566)

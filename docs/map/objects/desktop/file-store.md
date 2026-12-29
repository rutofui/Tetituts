---
type: object
cluster: desktop
universe: live
status: verified
verified_on: 2026-12-29
revision: b0002b8
entity: desktop/src/store.rs
---

# Saved profile (FileStore)

`FileStore` implements the engine’s `Store` interface for a desktop profile.

## Why this shape

An interrupted pairing can affect both the list of paired computers and the local controller setting. A restart must recover a consistent pair of files.

## Shape

- [`Persisted`](../../../../src/engine/api.rs#L415) groups peers, settings, the current layout and local display profiles. [`read_profile`](../../../../desktop/src/store.rs#L332) recovers pending pairing writes before loading them.
- [`save_pairing`](../../../../desktop/src/store.rs#L367) coordinates peer and settings changes. [`save_layout_state`](../../../../desktop/src/store.rs#L384) saves monitor history with the active arrangement.

## Connected to

The [`Store`](../../../../src/engine/api.rs#L425) contract joins [paired computers](../connections/peer-record.md) and [layouts](../control/layout-doc.md) to the desktop. [AppState](../desktop/app-state.md) has its own serialization contract.

## If you change this

- **Hits** — For a profile format change, inspect the matching loader and writer, [`prepare_startup`](../../../../desktop/src/store.rs#L345) and the existing recovery tests.
- **Does not hit** — Changing a local history field leaves the layout sent to peers unchanged when the wire conversion stays the same.

## Surfaces

Desktop startup reads the profile. Engine operations save updates through the store interface.

## See

[desktop/src/store.rs:36](../../../../desktop/src/store.rs#L36) · [Interrupted pairing recovery](../../../../desktop/src/store.rs#L698)

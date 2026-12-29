---
type: object
cluster: connections
universe: live
status: verified
verified_on: 2026-12-29
revision: b0002b8
entity: src/engine/mod.rs
---

# Active connection (LiveSession)

`LiveSession` represents one generation of a control connection to a paired computer.

## Why this shape

A connection can exist while its first `Hello` is still pending. A late event from the previous connection must stay with that generation.

## Shape

- [`LiveSession`](../../../../src/engine/mod.rs#L463) holds the generation, multiplexer, route metadata and exposure flag. [`PeerEntry`](../../../../src/engine/mod.rs#L493) keeps standby paths separately.
- [`exposed`](../../../../src/engine/sessions.rs#L30) filters for ready sessions. [`handle_session`](../../../../src/engine/sessions.rs#L426) discards events whose generation is no longer current.

## Connected to

The engine can replace the session while retaining the [pairing](../connections/peer-record.md). The [desktop snapshot](../desktop/app-state.md) distinguishes an active connection from available standby routes.

## If you change this

- **Hits** — A change to when a session becomes visible affects [`on_hello`](../../../../src/engine/sessions.rs#L444), control notifications and the online state built by [`build_state`](../../../../src/engine/snapshots.rs#L25).
- **Does not hit** — Changing session readiness alone leaves the on-disk peer format intact.

## Surfaces

The engine starts and retires sessions. Control workers and sharing hooks consume the ready connection.

## See

[src/engine/mod.rs:463](../../../../src/engine/mod.rs#L463) · [Waiting for Hello](../../../../tests/engine_pairing.rs#L1759) · [Focus after recovery](../../../../tests/engine_control.rs#L419)

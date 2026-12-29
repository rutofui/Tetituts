---
type: object
cluster: connections
universe: live
status: verified
verified_on: 2026-12-29
revision: b0002b8
entity: src/engine/api.rs
---

# Paired computer (PeerRecord)

A `PeerRecord` is the saved relationship with one paired computer.

## Why this shape

Access choices and connection preferences must survive restarts, including when the other computer is offline.

## Shape

- [`PeerRecord`](../../../../src/engine/api.rs#L377) stores identity, grants, addresses, options and pairing state. Check the deserialization defaults before adding a field.
- [`from_record`](../../../../src/trust.rs#L83) loads each trusted peer. [`load_trust`](../../../../src/engine/peers.rs#L8) counts invalid or duplicate entries while retaining valid ones.

## Connected to

[FileStore](../desktop/file-store.md) saves the records. The [address book](../connections/route-book.md) supplies the addresses. A [connection](../connections/live-session.md) has a separate lifetime.

## If you change this

- **Hits** — For a saved option, check [`to_record`](../../../../src/trust.rs#L120), its inverse and [`commit_peers`](../../../../src/engine/peers.rs#L44).
- **Does not hit** — Changing a saved preference alone leaves the standby path scoring formula intact.

## Surfaces

Pairing and peer edits write records through the engine. Startup reads them to rebuild trust.

## See

[src/engine/api.rs:377](../../../../src/engine/api.rs#L377) · [Damaged record recovery](../../../../desktop/src/store.rs#L1048)

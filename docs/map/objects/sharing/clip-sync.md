---
type: object
cluster: sharing
universe: live
status: verified
verified_on: 2026-12-29
revision: b0002b8
entity: src/clip_sync.rs
---

# Clipboard coordination (ClipSync)

`ClipSync` coordinates clipboard versions, destinations and publication on the receiving computer.

## Why this shape

An OS change notification may describe a user copy or the app’s own last write. A new copy can supersede a pending fetch while that fetch is still in flight.

## Shape

- [`record_local_change`](../../../../src/clip_sync.rs#L878) tracks tokens and versions and ignores the app’s own acknowledged write. [`announce_local`](../../../../src/clip_sync.rs#L968) checks the destination’s capabilities and access.
- [`Output`](../../../../src/clip_sync.rs#L165) requests work from the engine. [`publish_result`](../../../../src/clip_sync/publication.rs#L74) handles the result of a local write.

## Connected to

The engine connects the coordinator to the [OS clipboard](../control/adapters.md) and [online peers](../connections/live-session.md). Requests for files pass through [`pump`](../../../../src/engine/sharing.rs#L527) to the [transfer manager](../sharing/transfer-manager.md).

## If you change this

- **Hits** — For a change to what can be shared, check [clipboard policy](../../../../src/clip_sync/policy.rs), the [`refresh_perms`](../../../../src/engine/sharing/clip.rs#L233) path and paused-copy behavior.
- **Does not hit** — Changing text announcements does not affect how received files are renamed on disk.

## Surfaces

The engine observes local copies and network messages, performs the requested operations and exposes clipboard status in Sharing.

## See

[src/clip_sync.rs:464](../../../../src/clip_sync.rs#L464) · [Clipboard delivery and focus](../../../../tests/engine_sharing.rs#L431)

---
type: process
universe: live
status: verified
verified_on: 2026-12-29
revision: b0002b8
consumes: [../objects/control/adapters.md, ../objects/connections/live-session.md]
produces: [../objects/sharing/clip-sync.md, ../objects/control/adapters.md, ../objects/desktop/app-state.md]
---

# Share a clipboard text change

## Input → Movement → Output

A local copy changes the [OS clipboard token](../objects/control/adapters.md). [ClipSync](../objects/sharing/clip-sync.md) announces an eligible version to connected peers. A recipient can apply the text and report the result in the [desktop view](../objects/desktop/app-state.md).

## Why this shape

An older network response can arrive after a new local copy. The receiver needs to detect that change before replacing clipboard contents.

## Steps

1. [`tick_k2`](../../../src/engine/sharing/clip.rs#L849) polls the clipboard. [`observe_local`](../../../src/engine/sharing/clip.rs#L883) skips paused and already observed copies.
2. [`record_local_change`](../../../src/clip_sync.rs#L878) rejects sensitive or unsuitable content and assigns a version to an eligible copy. [`announce_local`](../../../src/clip_sync.rs#L968) checks access for each candidate.
3. The engine exchanges announcements, requests and data over the [current session](../objects/connections/live-session.md). [`on_message_k2`](../../../src/engine/sharing/clip.rs#L696) feeds incoming messages to [`on_message`](../../../src/clip_sync.rs#L1130).
4. For [`Output::Publish`](../../../src/engine/sharing/clip.rs#L362), the engine calls [`write`](../../../src/engine/sharing/clip.rs#L495) with the expected token and feeds the outcome to [`publish_result`](../../../src/clip_sync/publication.rs#L74).

## If you change this

- **Hits** — Changes to automatic sharing affect pause and resume behavior, access checks and the handling of the app’s own clipboard writes.
- **Does not hit** — Text publication bypasses the file staging and filename conflict handlers.

## Surfaces

The source and recipient use OS clipboard backends. The Sharing panel displays clipboard state.

## See

[src/engine/sharing/clip.rs:883](../../../src/engine/sharing/clip.rs#L883) · [Overlapping local copy](../../../src/clip_sync/tests.rs#L143) · [Delivery to permitted computers](../../../tests/engine_sharing.rs#L431)

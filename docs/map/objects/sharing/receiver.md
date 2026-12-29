---
type: object
cluster: sharing
universe: live
status: verified
verified_on: 2026-12-29
revision: b0002b8
entity: src/transfer_storage/receiver.rs
---

# Received files (Receiver)

`Receiver` owns the staged files for one incoming transfer.

## Why this shape

The receiver needs to resume an incomplete file and handle a final name conflict without losing entries already delivered.

## Shape

- [`position`](../../../../src/transfer_storage/receiver.rs#L207) identifies the next expected bytes. [`write_range`](../../../../src/transfer_storage/receiver.rs#L255) validates the position and [`write_validated`](../../../../src/transfer_storage/receiver.rs#L284) checks the completed file digest.
- [`publish_entries_with`](../../../../src/transfer_storage/receiver.rs#L381) applies decisions to top-level entries and records their outcomes.

## Connected to

The data channel feeds the receiver through [`accept_frame`](../../../../src/transfer_channel.rs#L143). The [transfer manager](../sharing/transfer-manager.md) schedules publication through a worker.

## If you change this

- **Hits** — For destination conflict handling, inspect [`start_publish`](../../../../src/engine/sharing/xfer/workers.rs#L428) and the [Windows](../../../../src/transfer_storage/windows.rs#L245) and [Unix](../../../../src/transfer_storage/unix.rs#L198) entry movers.
- **Does not hit** — Changing the publication of a finished entry leaves connection selection alone.

## Surfaces

Receive workers write staged bytes. Publication workers return entry outcomes that the desktop displays in Sharing.

## See

[src/transfer_storage/receiver.rs:57](../../../../src/transfer_storage/receiver.rs#L57) · [Conflict and retry](../../../../src/transfer_storage/tests.rs#L588)

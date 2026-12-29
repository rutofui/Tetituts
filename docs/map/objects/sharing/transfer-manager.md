---
type: object
cluster: sharing
universe: live
status: verified
verified_on: 2026-12-29
revision: b0002b8
entity: src/transfer_mgr.rs
---

# File offers (TransferMgr)

`TransferMgr` tracks file offers and the state of each transfer.

## Why this shape

Offers can overlap, disconnect and resume. Keeping decisions separate from disk and socket work lets the engine match worker results to the correct offer and attempt.

## Shape

- [`TransferMgr`](../../../../src/transfer_mgr.rs#L637) keeps peer environments, transfers by offer ID, clipboard slots and retained replies. [`Effect`](../../../../src/transfer_mgr.rs#L284) describes requested work.
- [`send_files`](../../../../src/transfer_mgr/outgoing.rs#L68) starts an outgoing transfer. [`admit_offer`](../../../../src/transfer_mgr/offers.rs#L116) decides how to handle an incoming offer.

## Connected to

The engine executes effects in [`exec`](../../../../src/engine/sharing/xfer.rs#L788). A [Receiver](../sharing/receiver.md) holds incoming bytes. A [session](../connections/live-session.md) can carry several offers.

## If you change this

- **Hits** — For a new transfer phase, inspect [`on_job`](../../../../src/engine/sharing/xfer/jobs.rs#L181), the [`TransferState`](../../../../src/engine/api.rs#L912) exposed to the desktop and [status rendering](../../../../desktop/ui/lib/transfer-status.js).
- **Does not hit** — An offer admission rule alone does not change how the native file picker selects paths.

## Surfaces

Commands, messages and worker results advance the state machine. The engine publishes transfer progress to Sharing.

## See

[src/transfer_mgr.rs:637](../../../../src/transfer_mgr.rs#L637) · [Overlapping offers](../../../../tests/engine_sharing.rs#L1597)

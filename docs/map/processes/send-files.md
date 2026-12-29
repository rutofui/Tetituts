---
type: process
universe: live
status: verified
verified_on: 2026-12-29
revision: b0002b8
consumes: [../objects/desktop/engine-command.md, ../objects/connections/live-session.md]
produces: [../objects/sharing/transfer-manager.md, ../objects/sharing/receiver.md, ../objects/desktop/app-state.md]
---

# Send reviewed files and publish the received entries

## Input → Movement → Output

Sharing sends a reviewed [command](../objects/desktop/engine-command.md) for a selected destination. The [transfer manager](../objects/sharing/transfer-manager.md) tracks the offer. The [receiver](../objects/sharing/receiver.md) stages the files and reports per-entry outcomes to the [desktop](../objects/desktop/app-state.md).

## Why this shape

The destination can change while the sender reviews it. Even after all bytes arrive, a conflicting filename can still require a decision.

## Steps

1. The [send panel](../../../desktop/ui/panels/transfer/send.js#L265) invokes [`files_send`](../../../desktop/src/cmd_sharing.rs#L127). The handler checks the selection and restores it on an engine error.
2. [`send_on_route`](../../../src/engine/hooks.rs#L145) checks the reviewed destination against the [current connection](../objects/connections/live-session.md) or relay. [`send_via`](../../../src/engine/sharing/xfer.rs#L692) records the session generation and calls [`send_files`](../../../src/transfer_mgr/outgoing.rs#L68).
3. The recipient checks the offer in [`check_offer`](../../../src/engine/sharing/xfer/offers.rs#L95) and [`admit_offer`](../../../src/transfer_mgr/offers.rs#L116). [`drive`](../../../src/engine/sharing/xfer/channel.rs#L67) waits for acceptance, the required connections and, on the receiving side, a prepared receiver.
4. [`on_received`](../../../src/engine/sharing/xfer/jobs.rs#L461) checks the worker result. [`receive_complete`](../../../src/transfer_mgr/incoming.rs#L264) starts publication after verification.
5. [`start_publish`](../../../src/engine/sharing/xfer/workers.rs#L428) runs the entry actions. [`publish_finished`](../../../src/transfer_mgr/incoming.rs#L334) handles the result, including unresolved conflicts.

## If you change this

- **Hits** — For a new conflict action, inspect the receiver, manager, [IPC argument](../../../tests/ipc_snapshot.rs#L811) and [conflict controls](../../../desktop/ui/panels/transfer/conflicts.js).
- **Does not hit** — Changing a conflict decision does not change which connection delivers the bytes.

## Surfaces

The sender reviews files and recipient. Both computers track the offer. The recipient resolves conflicts before final completion.

## See

[src/engine/hooks.rs:145](../../../src/engine/hooks.rs#L145) · [Rename after partial publication](../../../tests/engine_sharing.rs#L1897) · [Save status in Sharing](../../../desktop/ui-tests/transfer.test.mjs#L224)

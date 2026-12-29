---
type: process
universe: live
status: verified
verified_on: 2026-12-29
revision: b0002b8
consumes: [../objects/desktop/engine-command.md, ../objects/desktop/file-store.md]
produces: [../objects/connections/peer-record.md, ../objects/connections/route-book.md, ../objects/desktop/file-store.md]
---

# Pair two computers and save access

## Input → Movement → Output

The Connect dialog submits a [pairing request](../objects/desktop/engine-command.md). Both parties review the attempt. A successful local save creates or updates a [paired computer](../objects/connections/peer-record.md) in the [profile](../objects/desktop/file-store.md).

## Why this shape

The dialog can receive a result after a newer attempt has begun. The engine must associate consent and the result with the right attempt and report any local save failure.

## Steps

1. The [pairing client](../../../desktop/ui/lib/pairing.js#L777) invokes [`pair_with`](../../../desktop/src/cmd_pairing.rs#L38). [`cmd_pair_with`](../../../src/engine/pairing.rs#L35) starts an attempt for the selected endpoint.
2. The engine forwards prompts and reviews through [`apply_pairing`](../../../src/engine/pairing.rs#L178). The [dialog](../../../desktop/ui/panels/devices/dialog.js#L407) sends the user’s decision to [`pairing_confirm`](../../../desktop/src/cmd_pairing.rs#L53).
3. [`cmd_confirm_pairing`](../../../src/engine/pairing.rs#L100) checks the requested access and passes the decision to [`confirm`](../../../src/engine/net/pairing_flow.rs#L442).
4. [`store_paired`](../../../src/engine/pairing.rs#L255) updates the [address book](../objects/connections/route-book.md) for an outgoing target. If [`commit_peers`](../../../src/engine/peers.rs#L44) fails, the engine restores the previous routes and reports failure.

## If you change this

- **Hits** — A new access choice affects the dialog, the engine’s consistency checks and the saved grant.
- **Does not hit** — The dialog’s access choices do not determine the score of a standby route.

## Surfaces

Both computers display the comparison and access decisions. Each engine persists its own decision.

## See

[src/engine/pairing.rs:255](../../../src/engine/pairing.rs#L255) · [Success](../../../tests/engine_pairing.rs#L118) · [Failed local save](../../../tests/engine_pairing.rs#L77)

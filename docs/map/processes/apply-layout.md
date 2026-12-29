---
type: process
universe: live
status: verified
verified_on: 2026-12-29
revision: b0002b8
consumes: [../objects/control/layout-doc.md, ../objects/desktop/engine-command.md]
produces: [../objects/desktop/file-store.md, ../objects/control/layout-doc.md, ../objects/control/router.md]
---

# Apply a display arrangement

## Input → Movement → Output

The editor submits a draft [layout](../objects/control/layout-doc.md) and its base as an [engine command](../objects/desktop/engine-command.md). The engine saves the new arrangement to the [profile](../objects/desktop/file-store.md) and pushes fresh geometry to the [input router](../objects/control/router.md).

## Why this shape

A monitor can change while the editor is open. The editor needs to catch this even when the saved document itself has stayed the same.

## Steps

1. [`apply`](../../../desktop/ui/panels/layout.js#L1128) prepares the draft, base document and detected monitors. [`layout_apply`](../../../desktop/src/cmd_layout.rs#L51) selects the conditional command when the base is present.
2. [`ApplyLayoutIfCurrent`](../../../src/engine/commands.rs#L112) compares the base and any supplied detection list against the latest view. A conflict stops the save.
3. [`cmd_apply_layout`](../../../src/engine/layout.rs#L236) updates the revision and local profile history. It calls [`save_layout_state`](../../../desktop/src/store.rs#L384) before replacing the active document.
4. [`push_layout`](../../../src/engine/layout.rs#L75) updates the controller. [`broadcast_layout_sync`](../../../src/engine/layout.rs#L134) propagates changes to eligible peers. The reply includes the resulting routes and conflicts.

## If you change this

- **Hits** — For an edit to the concurrency check, verify the payload, the actor’s conflict response and how the editor retains a rejected draft.
- **Does not hit** — A local monitor history change alone leaves the live connection’s transport unchanged.

## Surfaces

The layout editor submits and validates the result. The controller and eligible remote computers receive the applied arrangement.

## See

[src/engine/layout.rs:236](../../../src/engine/layout.rs#L236) · [Monitor changes during editing](../../../tests/layout_sync.rs#L278) · [Two-way sync](../../../tests/layout_sync.rs#L139)

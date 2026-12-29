---
type: object
cluster: control
universe: live
status: verified
verified_on: 2026-12-29
revision: b0002b8
entity: src/layout_doc.rs
---

# Display arrangement (LayoutDoc)

`LayoutDoc` records how the user arranged computers and displays.

## Why this shape

A saved arrangement must still make sense after a display disappears or a computer goes offline. Geometry can be recomputed as the available displays change.

## Shape

- [`LayoutDoc`](../../../../src/layout_doc.rs#L275) holds the version, devices, unplaced computers and monitors, and optional synchronization metadata.
- [`to_geometry`](../../../../src/layout_doc.rs#L335) combines that document with online peers and detected monitors. It returns geometry and conflicts without editing the document.

## Connected to

[FileStore](../desktop/file-store.md) persists the active arrangement and local profiles. [`push_layout`](../../../../src/engine/layout.rs#L75) sends the computed geometry to the controller for the [router](../control/router.md).

## If you change this

- **Hits** — For a layout field, check [layout fixtures](../../../../fixtures/layout/), [`to_wire`](../../../../src/layout_sync.rs#L95), [`layout_view`](../../../../src/engine/layout.rs#L51) and [editor validation](../../../../desktop/ui/lib/layout-validation.js).
- **Does not hit** — Screen placement does not choose a network route to the destination computer.

## Surfaces

The desktop editor submits arrangements. The engine reconciles them with peer updates and returns a preview or applied layout.

## See

[src/layout_doc.rs:275](../../../../src/layout_doc.rs#L275) · [Expected routes and conflicts](../../../../src/layout_doc.rs#L861)

# Find the impact of a change

## Inputs

- Working input is the proposed edit and the matching row below.
- Reference files are `../AGENTS.md` for names and `../../../CONTRIBUTING.md` for test commands.

## Process

1. Open the closest card. Follow its source and **If you change this** links to check the first callers and the boundary of the edit.
2. Pick the corresponding test below. For an interface change, check the [contract](../../kontrak/README.md) as well.

| Proposed edit | Open first | Focused checks |
| --- | --- | --- |
| Pairing, access or saved peer options | [Pairing](../processes/pair-computers.md) and [PeerRecord](../objects/connections/peer-record.md) | [Pairing integration](../../../tests/engine_pairing.rs) and [dialog](../../../desktop/ui-tests/pairing.test.mjs) |
| Discovery, manual addresses or dial order | [RouteBook](../objects/connections/route-book.md) | [Address order](../../../src/routes.rs#L855) and [network fixtures](../../../fixtures/net/) |
| Automatic route switching or reconnect | [Transport selection](../processes/switch-route.md) and [LiveSession](../objects/connections/live-session.md) | [Simulated Bluetooth failover](../../../tests/ble_link.rs#L565) and [session recovery](../../../tests/engine_control.rs#L419) |
| Monitor arrangement, history or sync | [Apply a layout](../processes/apply-layout.md) and [LayoutDoc](../objects/control/layout-doc.md) | [Layout sync](../../../tests/layout_sync.rs) and [editor](../../../desktop/ui-tests/layout.test.mjs) |
| Edge crossing, focus or returning input | [Handoff](../processes/cross-screen.md) and [Router](../objects/control/router.md) | [Router transitions](../../../src/router/tests.rs) and [control](../../../tests/engine_control.rs) |
| Shared pointer or broadcast membership | [Router](../objects/control/router.md), [shared control](../../../src/shared.rs) and [broadcast routing](../../../src/router/broadcast.rs) | [Shared pointer](../../../tests/engine_shared.rs) and [broadcast](../../../tests/engine_broadcast.rs) |
| Capture, injection or OS capability | [Adapters](../objects/control/adapters.md) and [port compatibility](../../kontrak/kecocokan-port.md) | [Platform tests](../../../CONTRIBUTING.md#build-and-test) and [device gates](../../gerbang/README.md) |
| Clipboard access, pause or delivery | [Text sharing](../processes/share-text.md) and [ClipSync](../objects/sharing/clip-sync.md) | [Clipboard simulations](../../../src/clip_sync/tests.rs) and [sharing](../../../tests/engine_sharing.rs) |
| File offers, progress or retry | [File delivery](../processes/send-files.md) and [TransferMgr](../objects/sharing/transfer-manager.md) | [Sharing integration](../../../tests/engine_sharing.rs) and [Sharing panel](../../../desktop/ui-tests/transfer.test.mjs) |
| Staging, publication or filename conflicts | [Receiver](../objects/sharing/receiver.md) | [Storage tests](../../../src/transfer_storage/tests.rs) and [conflict outcomes](../../../tests/engine_sharing.rs#L1897) |
| Desktop command or reply | [EngineCommand](../objects/desktop/engine-command.md) | [Command tests](../../../desktop/src/main.rs) and [IPC snapshots](../../../tests/ipc_snapshot.rs) |
| Panel state, stale updates or event payloads | [Desktop refresh](../processes/refresh-desktop.md) and [AppState](../objects/desktop/app-state.md) | [UI event order](../../../desktop/ui-tests/shell.test.mjs) and [IPC fixtures](../../../fixtures/ipc/) |
| Profile format or restart recovery | [FileStore](../objects/desktop/file-store.md) | [Store tests](../../../desktop/src/store.rs#L820) and [startup](../../../desktop/src/runtime.rs#L1009) |

## Outputs

Use the selected source, callers and tests to scope the [change](../../../CONTEXT.md). When maintaining this table, keep explanations on the linked cards.

## Check

A reviewer can follow a row to the implementation, identify a direct dependency and find a test that would detect a regression. For work outside this table use the [repository guide](../../../AGENTS.md).

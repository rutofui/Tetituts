# Tetituts contracts frozen in G-0b

WS-04 in wave 0b validated contracts K-1 through K-6 with a thin implementation slice. The conductor then froze the contracts at the `kontrak-beku` tag. The Rust source and its documentation are authoritative. The documents here record decisions, evidence, and mappings that need more space than code comments provide.

| Contract | Source | Notes |
|---|---|---|
| K-1 input types and lease frames | `src/lease.rs`, `src/control_session.rs` | Unchanged in G-0b. |
| K-2 protocol messages | `src/proto.rs`, `src/pair_sas.rs` | `Message::validate`, `transfer_done_bounded`. |
| K-3 adapter ports and links | `src/ports.rs`, `src/link.rs`, `src/transport.rs` | Platform mapping in [K-3 port compatibility](kecocokan-port.md). |
| K-4 engine API and hooks | `src/engine/api.rs`, `src/engine/mod.rs` | |
| K-5 IPC | `src/engine/api.rs`, `fixtures/ipc/**`, `tests/ipc_snapshot.rs` | Snapshot fixtures. |
| K-6 v2 layout | `src/layout_doc.rs`, `fixtures/layout/**` | The freeze includes `layout_doc::hexid`. |
| K-LAPORAN | `desktop/packaging/selftest.sh` (reader) | [Self-test report format](laporan-uji-diri.md). |

## Documents

- Start with [G-0b contract changes](perubahan-g0b.md). It records every G-0b contract change and decision, plus the disposition of findings carried forward from the WS-00 and WS-03 reviews. The G2 to G3 section documents the additive IPC fields for G3 and the meaning of `PeerView.addresses`.
- [K-3 port compatibility](kecocokan-port.md) maps each K-3 method to macOS, Windows, X11, and Wayland and records proposed changes (U-n) and accepted limitations (T-n).
- [Open questions](ketidakpastian.md) lists the uncertainties that require testing (KT-n), the evidence that K-3 accommodates each possible result, and the workstream responsible for resolving each question.
- [rustls API for D-07](rustls-d07.md) records the rustls 0.23.46 API evidence for D-07 and D-08 (A-5).
- [Self-test report format](laporan-uji-diri.md) records the K-LAPORAN format from WS-03.

## Current desktop behavior

The [desktop session and action changes](perubahan-g0b.md#desktop-session-recovery-and-reviewed-actions-2026-12-21) record the input retry commands, per-session reviews, file preparation counters, NFC normalization and profile compatibility.

## Manual file selection

In Sharing, **Choose files…** calls `pick_send_files` with no arguments. **Choose folder…** passes `{ "folder": true }` to open the native single-folder picker. Both return an array of absolute paths. Cancel returns an empty array and keeps the current draft. The picker validates the whole selection before granting access to the exact paths for ten minutes. Only a separate `files_send` confirmation starts a transfer. A successful offer consumes the selection. If the engine rejects the command, the user can retry. Folder contents use the same manifest checks as dropped folders.

## Runnable evidence

The tests cover link multiplexing in `link::tests`, slow-link leases in `tests/lease_slow_link.rs`, and data channel binding in `transport::tests`.

```sh
cargo test --locked --lib link:: -- --test-threads=1
cargo test --locked --test lease_slow_link
cargo test --locked --lib transport:: -- --test-threads=1
```

For changes after the freeze, follow the contract change procedure in the [building plan](../../BUILDING_PLAN.md). Submit the request to the orchestrator, involve the contract owner at the wave boundary, and prefer additive changes.

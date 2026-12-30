# G-0b contract changes (WS-04)

This document records each change and decision affecting contracts K-1 through K-6, plus the data channel binding API in `src/transport.rs`, that WS-04 made before the freeze. After WS-04 passed review, the coordinator created the `kontrak-beku` tag. Subsequent edits to the contract files follow the plan's contract change procedure.

The changes are additive to the G-0 code, with three deliberate K-3 exceptions made before production implementors existed. `ClipMeta.kind` became an `Option`, `ClipboardBackend::caps()` became mandatory, and `ForceReason::Overflow` was added. The postcard wire format (K-2) and existing IPC fixtures (K-5) stayed the same.

## Summary by contract

| Contract | Files | Changes |
|---|---|---|
| K-1 | `src/lease.rs`, `src/control_session.rs` | Unchanged. |
| K-2 | `src/proto.rs` | Added `Message::validate()` and calls to it from `encode_msg_frame` and `PartWriter::with_chunk`. Added the `transfer_done_bounded` helper and documented `TransferDone`. |
| K-3 ports | `src/ports.rs` | Changed `ClipMeta.kind` to `Option<ClipKind>`. Added `ClipCaps`, `ClipboardBackend::caps()`, `ForceReason::Overflow`, `ChordMods`, `Chord::mods()`, and `Chord::matches()`. Added the `ChordAction` rules, `set_chord` and `set_watchdog` documentation, and U-3 comments to the contract. |
| K-3 links | `src/transport.rs`, `src/link.rs` | Added the data channel binding API: `exporter`, `control_binding`, `send_data_offer`, `read_data_offer`, `bind_data_with`, `peer_device` (`pub`), round 1's `set_io_timeout`, and `ControlBinding::lifetime()` (`pub(crate)`). See the caller's offer obligations (M-2) and the bind-before-parking model (M-1) below. |
| K-3 testkit | `src/testkit/source.rs`, `src/testkit/clipboard.rs` | `ScriptedSource` resets the chord at each `start` and records `Observe` after a chord in `Suppress` mode. `MemoryClipboard::peek` returns `kind: None` for an empty clipboard. |
| K-4 | `src/engine/api.rs` | Added `ResolveAction { entry, action }` and module comments about `attempt`, `req`, and `hexid`. Clarified that `HookCtx::data_dialer` indicates connection direction for each peer (round 2, B-1). See “Hooks (subtask 3)” for hook details. |
| K-5 | `fixtures/ipc/`, `tests/ipc_snapshot.rs` | Added `arg_resolve_action.json`. Existing fixtures retained their original content. |
| K-6 | `src/layout_doc.rs` | No code changes. `layout_doc::hexid` is part of the frozen contract. |

## Details

### K-2 sender-side validation (WS-00 review M-5)

- `Message::validate(&self) -> io::Result<()>` checks every field bound enforced by the decoder, including `bounded::*`, `MAX_*`, element counts, and nested fields. Anything accepted by `validate` must be accepted by the peer decoder. The error kind is `InvalidInput`.
- `encode_msg_frame` and `PartWriter::with_chunk` validate before sending. Call `validate` explicitly before using the generic `encode` on a `Message`, because `encode` also handles other types.
- `validate` lists unbounded variants explicitly. The match omits a wildcard (`_`), so each new variant requires a decision.
- `validate_matches_decoder_for_every_bounded_field` in `tests/proto_bounds.rs` checks 19 fields. Encoder validation and the decoder accept values at each bound and reject values one above it.

### K-2 `TransferDone` above 2 MiB (WS-00 report blocker)

- Keep the `Message::TransferDone` wire format.
- Senders must construct the message with `proto::transfer_done_bounded(offer, entries) -> Message`. If encoding would exceed `MAX_MSG_BYTES`, the helper clears `renamed` to `None` starting at the last entry and working backward until the message fits. Its cost is O(n) without repeated encodings.
- `renamed` is informational and optional. The file recipient knows the final name. The sender that receives `TransferDone` must accept missing values.
- Send a message that large via `PartWriter`. An inline frame is limited to 16 KiB.
- The worst-case test uses 10,000 entries with 255-byte `renamed` values. The result is at most 2 MiB and passes `validate`, `PartWriter` and `PartReader`, and decoding.
- A `TransferOffer` from a valid manifest fits within 2 MiB (WS-00 correction M-1).

### K-3 `ClipMeta.kind` can represent empty content

- `ClipMeta.kind: Option<ClipKind>` captures three cases. `None` means an empty clipboard or an unsupported content type. `Some(ClipKind::Text { bytes: 0 })` means text whose size is unknown until its contents are read.
- This is the only data shape change. The only existing caller was `testkit/clipboard.rs`, which was updated. `ClipboardBackend` implementors in WS-21, WS-70, WS-71, and WS-72 return `None` for an empty clipboard or an unsupported type.

### K-3 emergency chord (second WS-00 re-review, n-1, n-2, and n-5)

- `CaptureControl::set_chord(&self, &Chord) -> io::Result<()>` and `CaptureControl::set_watchdog(&self, Option<Duration>) -> io::Result<()>`, added in WS-00 round 2, are part of K-3.
  - Each `start` resets the chord to `Chord::default()` (Ctrl+Option+Shift+Escape). The engine calls `set_chord` after every `start` and on `UpdateSettings`. An invalid chord returns `InvalidInput` and retains the previous chord.
  - When detection occurs in `Suppress`, capture switches itself to `Observe` to fail open, consumes the chord key events, and sends `Captured::Chord(ReturnLocal)`.
  - `None` disables the watchdog and is the default at each `start`. Expiry switches to `Observe` and sends `ForceLocal(Watchdog)`. The configured value comes from `DevHooks.capture_max_secs`.
- **Matching (n-2).** Match when the configured `key` goes `Down` with exactly the configured modifier set (ctrl, alt, shift, and meta, regardless of side). Reject supersets and subsets. After a match, consume that key's `Down`, auto-repeat events, and `Up`. Modifiers already sent to the target are released by the session release rules (WS-13). An invalid chord never matches. All four adapters use the same pure function, `Chord::matches(&self, held: ChordMods, usage: u16) -> bool`, together with `pub struct ChordMods { ctrl, alt, shift, meta }` and `Chord::mods()`.
- **`ChordAction` (n-1).** Capture only sends `ChordAction::ReturnLocal`. The router ends any active Broadcast and returns control locally. `ChordAction::StopBroadcast` remains reserved to preserve the enum shape.

### K-3 testkit `ScriptedSource` (n-3)

- `start` resets the chord to `Chord::default()`. After restart, `SourceHandle::current_chord()` returns the default until the next `set_chord`.
- If a script emits `Captured::Chord(_)` while the last mode is `Suppress`, it records `Observe` in the `modes` history to model failing open.

### K-3 links and data channel binding (subtask 2)

Final signatures in `impl Connection` (`src/transport.rs`):

```rust
pub fn exporter(&self, label: &[u8], context: &[u8]) -> io::Result<[u8; 32]>;
pub fn control_binding(&self, lifetime: Weak<()>, generation: u64) -> io::Result<ControlBinding>;
pub fn send_data_offer(&mut self, offer: OfferId) -> io::Result<()>;
pub fn read_data_offer(&mut self) -> io::Result<OfferId>;
pub fn bind_data_with(&mut self, binding: &ControlBinding, offer: OfferId) -> Result<()>;
pub fn peer_device(&self) -> io::Result<DeviceId>;   // Peer certificate fingerprint (subtask 3 finding).
pub fn set_io_timeout(&mut self, timeout: Duration) -> io::Result<()>; // WS-04 review round 1 (D-13).
```

- `control_binding` requires a live control connection. The secret is the 32-byte `EXPORTER-Tetituts-Control-Bind-v2` exporter with no context, identical at both endpoints. The peer identity is the remote certificate fingerprint. `into_nonblocking` (WS-10) calls it before moving the TLS state to the mux. The caller holds the lifetime token as an `Arc<()>` and passes a `Weak` reference. `control_binding` accepts any `Weak`, so the data channel's lifetime depends on callers enforcing the association with the control connection (WS-04 review n-6). **Only `into_nonblocking` (WS-10) creates the lifetime `Arc<()>` and calls `control_binding` in production.** It hands the token to the session owner (the WS-12 mux), which must drop it whenever the control connection fails, closes, or is replaced.
- On data connections, the TLS client calls `send_data_offer` once, before binding, to send one 16-byte frame. The server calls `read_data_offer` once under the socket deadline. An opener with a length other than 16 bytes closes the connection. A second opener is rejected while the connection stays open.
- `bind_data_with` computes each side's proof as `HMAC-SHA256(secret, "tetituts-data-bind-v2" ‖ exporter_data ‖ role)`. `exporter_data` is the data connection's exporter with label `EXPORTER-Tetituts-Data-v1` and context `offer_id`. The data connection's TLS role is `client` or `server`. Proof comparison uses constant time. Binding rejects and closes a non-data connection, an absent opener or one that differs from `offer`, an expired binding, a data peer different from `binding.peer()`, or an invalid proof.
- Before binding, `read_frame` and `write_frame` return `PermissionDenied`. After binding, the connection holds only a `Weak`. When the lifetime token is dropped, I/O returns `BrokenPipe` and new binding attempts using that binding fail. That still applies if the same peer reconnects. It can bind to the new session's binding.
- WS-80 (G-6) removed the old `bind_data`, which took neither a `ControlBinding` nor an offer. `bind_data_with` keeps its name as the sole data channel binding method. `Credentials::{connect,accept}` remain for test infrastructure.
- `set_io_timeout` was an additive change in WS-04 review round 1. It sets the per-frame I/O deadline for subsequent reads and writes, recalculated at the start of each frame. A zero timeout returns `InvalidInput`. Since round 2 (B-2), an unbound data connection returns `InvalidInput` to enforce the D-06 setup budget, and a failed connection returns `BrokenPipe`. A control connection accepts the value and the hook path does not use it. As soon as `bind_data_with` succeeds, both sides set the timeout for the route class, 30 seconds for fast routes or 120 seconds for slow routes, before parking, sending, or receiving.
- **Data connection setup budget (round 2 decision B-2a).** Both sides use one 2-second D-06 setup deadline from `accept` or `connect` through completion of `bind_data_with`. It includes the engine thread's queue time before it schedules a binding worker. WS-10 meets this rule using one absolute deadline from `accept_any` or `connect_trusted`, when the I/O object is created, through `bind_data_with`. Deadlines start fresh per frame only after `set_io_timeout`. The tests delay each preparation step by less than 2 seconds while exceeding 2 seconds in total. Both sides return `TimedOut` (`transport::tests::{acceptor,dialer}_setup_budget_*`, `testkit::ws10::anggaran_penyiapan_absolut_*`). Erratum m-1 removed the WS-31 requirement to record when `accept` occurred, since the absolute deadline already includes queue time. The API signatures stayed the same.

#### Caller obligations for offers (WS-04 review M-2)

`bind_data_with` proves that the data connection and `ControlBinding` share the same peer and control session. The caller is responsible for offer ownership and direction. On the engine thread, WS-30's engine and WS-31's hook must perform the following checks before scheduling `bind_data_with` for an inbound connection and again before releasing a parked connection.

1. Confirm `offer` exists among active offers and its remote peer equals `conn.peer_device()`. The listener obtains the peer from the connection.
2. Check direction. Only accept inbound connections for offers waiting for an inbound connection on this side. Under D-13, this side can receive `data/1` when it is the TLS server on the control connection for that peer. With two controllers, use the connection retained under D-06. Use `cx.data_dialer(peer).is_none()` for the check, whether this side sends or receives the file. `!cx.is_controller()` does not express this rule (round 2, B-1).
3. Confirm the offer is `Offered`, `Accepted`, or `Suspended` and has not expired.
4. Mark the offer used atomically on the engine thread when accepting the connection. Reject a second connection for that offer.
5. Close the connection before parking or binding if the opener references an unknown, wrong-peer, wrong-direction, used, or expired offer.
6. On unparking, match the pair `(offer, peer)`.

These rules prevent one trusted peer from taking another peer's transfer slot. Transfer content remains hash-verified. In the `kait` module of `tests/contract_slice.rs`, tests verify that unknown offers are closed and peer B cannot take peer A's slot.

### K-4 `transfer_resolve` IPC argument

`ResolveAction { pub entry: String, pub action: EntryAction }` supports serde, `into_pair()`, and `From` in both directions with `(String, EntryAction)`. The JSON is `{ "entry": "...", "action": { "type": "rename", "name": "x" } }`. The desktop app (WS-40) uses it for `transfer_resolve`. The fixture is `fixtures/ipc/arg_resolve_action.json`.

### K-5 `attempt` and `req` remain numbers

`attempt` and `req` remain JSON u64 numbers. They are local counters below 2^53, tested in `tests/ipc_snapshot.rs`, and are exempt from K-5's rule that opaque IDs are strings. `OfferId` and `DeviceId` remain lowercase hexadecimal strings.

### K-5/K-6 `layout_doc::hexid` (n-4)

The frozen contract includes `layout_doc::hexid` and its `id32`, `id32_opt`, `id32_vec`, `id32_set`, and `id32_map` submodules. `proto.rs` and `engine/api.rs` use them. WS-13, the G-1 owner of `layout_doc.rs`, must follow the contract change procedure to change their names or shapes. The module stayed in place.

### Hooks (subtask 3)

Details for WS-10, WS-30, and WS-31 are in `docs/kontrak/kait.md`. The `kait` module in `tests/contract_slice.rs` demonstrated the design on macOS and Linux, where the actual `Receiver` was available. Two mock engines used `HookHost` and `SharingHooks` over a real loopback TLS control connection. One `ClipOffer` and one 1 KiB file used a bound data channel via `transfer_channel` and `Receiver`. Dialing, the opener, and binding ran in `cx.spawn` workers, with completion delivered through `on_job`. A 500 ms data handshake left other commands responsive (under 250 ms) and did not delay state events. A data connection arriving before processing `TransferAnswer` was bound and then parked. In the D-13 example, the non-controller sender parked the bound connection until it processed the answer. Jobs from expired sessions or old generations were rejected.

- `HookCtx`, `HookHost`, `DataDialer`, and `JobTx` kept their existing interfaces.
- `Connection::peer_device()` became public so the WS-30 listener can call `on_data_connection(peer, ..)`.
- WS-30 must increment the per-peer generation for each new control session. The hook compares `binding.generation()` in `on_job` because a reconnect from the same peer requires a generation check in addition to `is_alive()`. Incoming handshake workers are bounded under D-06.
- WS-31 hooks park connections with per-peer and global limits. Expire them in `tick`. On `on_peer_gone(peer)` or decline, discard only the corresponding peer's or offer's parked connections. The hook applies its own limit on concurrent binding. Determine the data channel direction with `cx.data_dialer(peer).is_some()`. Take a `shutdown_handle()` before moving the connection into a worker so `CancelTransfer` can interrupt its I/O. The offer checks follow M-2 under K-3 links.
- **Parking model (WS-04 review M-1).** Bind before parking, as specified by D-13 and D-06. The initial test slice parked the unbound connection and bound it only after the answer. That conflicted with D-13's requirement to park a bound connection and D-06's 2-second deadline, including binding. The dialer waited for peer proof in `bind_data_with`, so an answer delayed by more than 2 seconds could cause `TimedOut`.
  - The accepted model handles the incoming connection with a handshake worker and opener (≤ 2 seconds). On the engine thread, `on_data_connection` checks M-2 and immediately schedules `bind_data_with` on a worker. The absolute setup budget follows B-2a. The hook's own concurrent binding limit follows round 2.
  - `on_job(Bound)` rechecks the session and generation. If the answer was processed, start sending or receiving. Otherwise, apply the route-specific `set_io_timeout` and park the bound connection for at most 5 seconds. Read and write only once the answer is processed. Close the connection if the answer fails to arrive or declines, the session expires, or the peer disappears.
  - The reference test covers the actual D-13 direction. A non-controller target sends a file to the controller. The controller answers and dials, but the answer is held so the data connection arrives first. Parking can last over 2 seconds without `TimedOut`. The test no longer enforces `answer_sent < bind_start`.

### rustls API for D-07 and D-08 (subtask 6)

See [rustls and D-07](rustls-d07.md). rustls 0.23.46 meets A-5 with `server::Acceptor`, a custom verifier through `dangerous()`, and an `unknown_ca` alert for unknown certificates and an empty trust store. Disable resumption with `ClientConfig.resumption = Resumption::disabled()` on the client and `NoServerSessionStorage` with `send_tls13_tickets = 0` on the server. D-07 is feasible. WS-10, WS-11, and WS-12 received two proposed clarifications and one risk. The `pair/1` initiator needs a custom `ServerCertVerifier`, the certificate should be matched again after the handshake as a second check, and a TCP RST can prevent the alert from arriving. D-08 stayed the same.

Round 1 correction (WS-04 review m-3). rustls TLS returns `no_application_protocol` when a client offers incompatible ALPN protocols. A ClientHello without the ALPN extension can proceed with `alpn_protocol() == None`. The WS-10 `Acceptor` selector must reject it explicitly. After the handshake, `alpn_protocol()` must be `Some` and match the chosen configuration. The `d07::tanpa_alpn_ditolak` test demonstrated this. The WS-12 mux notes were recorded in `docs/kontrak/pola-mux.md`.

### Port compatibility by OS (subtasks 4 and 5)

[Port compatibility](kecocokan-port.md) maps each K-3 method and type to macOS, Windows, X11, and Wayland. [Uncertainties](ketidakpastian.md) (KT-1 through KT-12) shows how K-3 covers the possible outcomes and identifies the closing workstreams (WS-20, WS-21, WS-70, WS-71, WS-72, and WS-74). The `[K]`, `[D]`, and `[?]` labels describe API evidence pending hardware verification. Opus decided how to address the following gaps.

- **U-1 accepted.** `pub struct ClipCaps { pub text: bool, pub files: bool }` and the required `ClipboardBackend::caps(&self) -> ClipCaps` supply the `CLIP_TEXT` and `CLIP_FILES` bits in `Hello.caps`. `MemoryClipboard` implements it.
- **U-2 accepted.** K-3 adds `ForceReason::Overflow`. When the `SyncSender<Captured>` queue stalls past its threshold, the adapter falls back to `Observe`, sends `ForceLocal(Overflow)`, and leaves the source running.
- **U-3 accepted as documentation.** Items (a) through (o) in the `src/ports.rs` docs cover barriers, the guarantee that the source never emits `MoveTo`, error kind mappings, Wayland behavior for `Suppress`, `warp`, and `any_held`, the blocking behavior of `start` and its worker placement, queue saturation policy, and other details.
- **`ClipMeta.kind` correction.** `Some(Text { bytes: 0 })` means the text size is unknown without reading the contents, in line with `proto::ClipKind`. `None` means empty or unsupported content.
- The accepted limitations T-1 through T-18 and their owners are listed in section 5 of the port compatibility document. WS-13 and WS-30 received the engine requirements. Treat a `warp` failure as nonfatal, withhold a target lease from a host in `Suppress`, and on Wayland wait for capture activation when using manual focus or Broadcast. These are engine rules under the existing K-3 contract.

### K-LAPORAN (WS-03 report contract)

The [self-test report contract](laporan-uji-diri.md) records the format and CLI. The following clarifications reflect the behavior of the current reader, `desktop/packaging/selftest.sh`.

- Writers must set `mode` to the value supplied to `--self-test <mode>`, matching `[a-z-]+`. The reader does not validate it.
- Writers set `version` to `1`. The reader warns about other values.
- `actions` is a nonempty list. Each action requires a nonempty string `name` and a `status` of `pass`, `fail`, or `skip`. Prefer kebab-case names that are unique within a report. `detail` is optional free text. The reader ignores other fields.
- `selftest.sh` exits 0 when all actions pass, 1 for any `fail`, 3 for an absent or invalid report, and 4 for `skip` without `fail`, which is inconclusive. It exits 2 for either invalid arguments or failed prerequisites, with the message distinguishing those cases.

## Findings carried into WS-04

| Source | Item | Decision |
|---|---|---|
| review-WS-00 M-5 | Sender validation | Add `Message::validate` to the encoding path (K-2). |
| review-WS-00 note | Empty `ClipMeta.kind` | Use `Option<ClipKind>` (K-3). |
| review-WS-00 note | Numeric or string `attempt` and `req` | Confirm both remain u64 numbers (K-5). |
| review-WS-00 note | `transfer_resolve` argument | Use `ResolveAction` (K-4). |
| laporan-WS-00 | `TransferDone` above 2 MiB | Use `transfer_done_bounded` with the existing wire shape (K-2). |
| review-WS-00-ulang-2 n-1 | `StopBroadcast` | Capture sends only `ReturnLocal`. Reserve `StopBroadcast`. |
| review-WS-00-ulang-2 n-2 | Chord matching | Require an exact match and use `Chord::matches`. |
| review-WS-00-ulang-2 n-3 | `ScriptedSource` | Reset on each `start` and record `Observe`. |
| review-WS-00-ulang-2 n-4 | `hexid` | Keep it in place as part of the frozen contract. |
| review-WS-00-ulang-2 n-5 | `set_chord` and `set_watchdog` in docs | Record them in this document (K-3). |
| WS-03 | K-LAPORAN | Use `laporan-uji-diri.md` and the clarifications above. |

## Round 1 fixes (review-WS-04.md)

| Item | Decision |
|---|---|
| M-1 Parking model | Bind before parking per D-13 and D-06. Add `set_io_timeout`, test the actual D-13 direction, and remove the `answer_sent < bind_start` assertion. See “Hooks”. |
| M-2 Offer ownership | Record the caller obligations under “K-3 links” and in `kait.md`, covering owner equality with `peer_device()`, direction, state, atomic single use, expiry, and unknown offers. The reference hook was corrected and tested. |
| m-3 ClientHello without ALPN | The `Acceptor` selector rejects it explicitly. Check ALPN after the handshake. Corrected `rustls-d07.md` and added `d07::tanpa_alpn_ditolak`. |
| m-4 Busy polling test | Require `loop_iterations` and panic on `None`. WS-12 must expose the iteration count to tests (`pola-mux.md`). |
| m-5 Wire tests | In-module tests in `transport.rs` reject duplicate openers on the wire and a proof bound to another offer. |
| n-6 | The `kait` module tests session generation after reconnecting. Only `into_nonblocking` creates the lifetime token. See “K-3 links”. |

## Round 2 fixes (review-WS-04-ulang-1.md)

| Item | Decision |
|---|---|
| B-1 Data channel direction | Option (a) uses the existing API. K-4 documents that `HookCtx::data_dialer` returns `Some` if and only if this device is the TLS client of a live control connection for `peer` (D-13). With two controllers, use the client side of the connection retained by D-06. A route becoming unavailable is reported through an error from `DataDialer::open`. Use `cx.data_dialer(peer).is_some()` to test whether this side opens data for `peer`. `is_controller()` represents a separate role. Corrected `kait.md` and used `opens_data` in the reference hook. Tests are `kait::dua_pengendali_server_tls_menerima_koneksi_data` and `kait::koneksi_data_masuk_di_klien_tls_kendali_ditolak_reject_direction`. The first covers C→D and D→C while controller D remains the control TLS server. The old code failed with `no_dialer` and `reject_direction`. WS-30 must implement these semantics in `HookHost::data_dialer`. |
| B-2a 2-second budget | Use one 2-second setup deadline from `accept` or `connect` through `bind_data_with`. G-0 briefly restarted the deadline per frame, allowing up to ≈ 4 × 2 seconds per side. WS-10 closed that gap with an absolute deadline tested by `transport::tests::{acceptor,dialer}_setup_budget_*`. Removed the unsupported claim that binding was already counted in the 2 seconds. `set_io_timeout` returns `InvalidInput` for unbound data connections and `BrokenPipe` for failed ones, covered by `transport::tests::set_io_timeout_rejects_zero_and_replaces_the_deadline_per_frame`. |
| B-2b Binding worker limit | The WS-31 hook owns `MAX_BINDS = 8`. When the binding capacity is full, close the connection, log `bind_full`, and keep the offer valid. Removed the statement that binding counts toward the D-06 inbound handshake worker limit. WS-31 must test `bind_full`. |
| m-1 Parking fairness | The reference hook uses `MAX_PARKED_PER_PEER = 4` and `MAX_PARKED_TOTAL = 16`. `on_peer_gone(peer)` drops only that peer's parked connections. A decline drops the parked `(offer, peer)` connection and records `park_declined_dropped`. WS-31 must test the last two behaviors. |
| m-2 Untested obligations | Added `kait::dial_early_tenggat_io_penerima_diganti_setelah_terikat` (without `set_io_timeout` on the inbound side, the case fails with `WouldBlock`) and `kait::parkir_kedaluwarsa_ttl_menutup_koneksi_tanpa_berkas` (after the 5-second TTL, `park_expired` is recorded and no file is published). |
| n-1 | Set `IDLE_MAX_ROUNDS` to 5. Measured idle behavior took zero rounds. `pola-mux.md` matches. |
| n-2 | `start_bind` stamps the job with the active `binding.generation()`. Resuming a `Suspended` offer in a new session updates the entry's generation (`kait.md`, item 5). |
| n-3 | Documented `set_io_timeout` on control and failed connections. See B-2a. |

## G2 to G3 boundary (additive changes to K-4 and K-5, 2026-11-30)

The coordinator's 2026-11-30 contract decision covers the WS-52 (a), (b), and (c) and WS-16 (`TailscaleView.detail`) proposals, clarification of `PeerName`, and the WS-53 obligations erratum. Each new field uses `#[serde(default)]` and `skip_serializing_if` to omit defaults from JSON. The existing IPC fixtures remained byte-identical at this boundary, and old JSON deserializes to defaults. The G2 engine always supplies defaults. The UI must use reported values.

| Field (`src/engine/api.rs`) | Type or JSON | Default omitted from JSON | Filled by (G3) |
|---|---|---|---|
| `PeerName` (new struct) | `{ "device": <DeviceId hex 64>, "name": <string> }` | — | — |
| `TransferView.origin` | `Option<PeerName>` | `None` | WS-31 |
| `TransferView.relay` | `bool` | `false` | WS-31 |
| `ClipboardView.origin` | `Option<PeerName>` | `None` | WS-31 |
| `ClipboardView.recipient` | `Option<PeerName>` | `None` | WS-31 |
| `FocusState.evicted` | `Vec<DeviceId>`, array of 64-character hex IDs (`hexid::id32_vec`), only when `mode = broadcast` | Empty | WS-30 follow-up and WS-40 |
| `TailscaleView.detail` | `Option<String>`, for example `"NeedsLogin"` | `None` | WS-30 follow-up and WS-40 |
| `codes::MANUAL_FULL` | `EngineError` code `"alamat_manual_penuh"` | — | Engine, already used in WS-30 |

- `ClipboardView` includes a `String` and no longer implements `Copy`. Its existing JSON representation stayed the same.
- Compare `PeerName` by `device`. `TransferView.peer` remains the connection peer. `origin` is the device where the files came from, for instance B in B → hub → C.
- `evicted` lists members removed from an active Broadcast on failure or expiry while other members continue. A new Broadcast clears the list.
- K-5 added `fixtures/ipc/app_state_g3.json`, a version of `app_state` with all new fields populated, covered by `snapshot_app_state_g3`. `g3_fields_absent_by_default` demonstrates that defaults are not serialized and that the old `app_state.json` deserializes with defaults. The fixture is embedded in `desktop/src/dev_hooks.rs` (`FIXTURES`), and the UI harness reads it as `app_state_g3`.

### `PeerView.addresses` semantics (WS-53 erratum item 2)

`PeerView.addresses` equals `PeerRecord.addresses` and `RouteBook::persisted_addresses` (WS-16, `src/routes.rs`). Entries are in attempt order and use the canonical `RouteTarget` format.

- Canonical `host:port` examples are `1.2.3.4:24832`, `[::1]:24832`, `[fe80::1%4]:24832`, and `nama.host:24832`. A port is required, and hostnames use lowercase. An entry with no prefix is entered by the user (Manual). A peer can have up to eight manual entries (`MAX_MANUAL_TARGETS`). Reject the ninth with `alamat_manual_penuh` and retain the existing entries.
- `ble://<id>` identifies a Bluetooth route. The opaque BLE candidate ID matches `CandidateView.ble_id`.
- `last:<canonical>` records at most one remembered address, the latest successful route discovered from LAN, Tailscale, or BLE. It does not count toward the eight manual addresses. Filter entries beginning with `last:` out of `addresses` when displaying or counting manual addresses.

### K-2 erratum on `origin` and `explicit` violations (WS-80 Fix 1, C-9)

The K-2 authorization rules prohibit a non-controller from claiming an `origin` other than itself and from sending `ClipOffer { explicit: true }`. The plan called for closing the connection on a violation. The shipped behavior below governs until the `HookCtx` contract changes.

- Reject a violating `ClipOffer` from a peer outside `Role::Controller` at the message level, including a foreign `origin` or `explicit: true`. Return `ClipResult { applied: false }`, cancel file staging for the offer, and preserve the clipboard. See `handle_offer` in `src/clip_sync.rs` and the `ordinary_peer_cannot_forge_origin_or_explicit` test. `origin` remains excluded from trust decisions.
- A `TransferOffer` with `origin.id != peer` from a non-controller yields `Effect::CloseConnection { why: "transfer_origin_spoofed" }`. `src/engine/sharing/xfer.rs` translates this to `EngineEvent::Notice` (`transfer_protocol_violation`) and leaves the connection open.
- The frozen `HookCtx` contract (`src/engine/api.rs`) has no operation to close the connection, and WS-80 did not add features. Connection closure requires a new contract, such as `HookCtx::close(peer, why)`, decided by the coordinator outside G-6.
- A misbehaving trusted peer stays connected and cannot write the clipboard or start a transfer on another peer's behalf. See section 7 of the [final report](../laporan-akhir.md).

### K-2 clipboard without a hub (`Caps::CLIP_MESH`, bit 13)

This change supersedes the `explicit: true` rule in the erratum above for peers that negotiated `Caps::CLIP_MESH`. Peers that do not advertise the bit keep the hub-only behavior.

- A local text copy is announced (`ClipAnnounce`) to every mesh peer where this device grants `clip_read` and the peer grants `clip_write`, not only to controllers. File copies are still announced only by a target to its controller.
- A device that receives a text announcement from a mesh peer fetches and applies it at once, regardless of focus or lease. `ClipFetch`, `ClipData`, and `ClipResult` are accepted from mesh peers in any role.
- `ClipOffer { explicit: true }` is accepted from any trusted peer that holds `clip_write` here (plus the file permissions for files). A non-explicit offer still requires `Role::Controller` and an active `Focus` lease.
- `ClipboardSend` no longer requires the controller role.
- Announcement and offer versions share one sequence per device, so the per-source stale limit orders both.
- `origin` remains excluded from trust decisions. Only an offer from `Role::Controller` may display another device as its origin. Any other offer is shown as coming from the connection peer.
- Content already on the clipboard at startup, or copied while sync was paused, is sent only by `ClipboardSend` to the chosen peer. It is announced to no one, controllers included, and is not served to `ClipFetch`.
- Focus-following automatic offers are sent only by a device whose controller role is on. Without a controller, text travels by announcement and files by `ClipboardSend`.

See `record_local_change`, `evaluate`, and `handle_offer` in `src/clip_sync.rs`, and the `mesh_*` tests.

## Control handoff confirmation and file clipboard progress

- **K-3.** `CaptureControl::set_mode(Suppress)` confirms the backend suppressed local input and the pointer. `park_cursor` waits for the backend result when additional anchoring is needed. `suppress_started_at` marks the ownership handoff in the clock domain of `Captured::Input.at`. Implementations that return the default `None` use the actor's acknowledgment time as the boundary. The engine publishes focus and the entry position after confirmation. Failure ends the lease and restores local input.
- **K-2.** `Caps::CLIP_PREPARE_PROGRESS` uses bit 11. The Normal-priority message `ClipPrepareProgress { offer, entries_seen, bytes_hashed }` was added at index 25. The engine sends it only over connections that negotiated the bit. Progress must advance for the matching reservation, leg, and generation. Older legs retain the existing wire format and can reach the preparation deadline if the manifest is still missing.
- **Compatibility evidence.** `ws4_k2_wire_legacy_and_progress` pins existing message bytes and the progress priority. Sharing and Xfer tests cover relays with mixed old and new peer capabilities. `engine_sharing` covers all three topologies with retries, timeouts, and publication of verified cached files.

## Shared pointer (additive)

All additions are append-only. With `Settings.shared_pointer` off (the default), wire bytes, IPC JSON, and behavior match the previous release.

- **K-2.** `Caps::SHARED_POINTER` uses bit 12. A device advertises it only when `Settings.shared_pointer` is on, its source can observe the pointer, its sink supports absolute pointer placement, it is not running Linux, and its capture permission is not missing (`source_perm_lost`: a device that cannot capture can neither follow nor hand the pointer back). Caps are fixed per session, so toggling the setting reconnects open sessions through the existing caps-changed path.
- **K-2.** `LeasePurpose::Follow` was appended at index 2 and means “I forward my input to you, the pointer holder”. A target denies it with `DenyReason::Unsupported` (`grant_policy`) unless the requester is a shared peer; see the lease rules below.
- **K-2.** The High-priority, fixed-size message `Holder { holder: Option<DeviceId>, epoch: u64 }` was appended at index 26. The session pump routes it to the controller thread as `LeaseItem::Msg`, like `LeaseDenied` and `LeaseEnded`. The controller thread merges it into its holder belief when it comes from a shared peer and ignores it otherwise. It is only ever sent to shared peers.
- **K-3.** `InputSink::pointer() -> Option<(i32, i32)>` (default `None`) reports the OS pointer position in the coordinate space of `Captured::Pointer`. `CaptureControl::set_hide_cursor(bool)` (default no-op) asks the backend to hide the local cursor during `Suppress`. The controller thread calls it after every successful `start`, next to `set_chord`, and when the setting changes.
- **K-3 testkit.** `RecordingSink` models a pointer: it integrates `Motion`, applies `MoveTo` against the latest `set_monitors` list, and clamps to the monitor union (`SinkHandle::pointer`, `SinkHandle::set_pointer`). `ScriptedSource` records successful `park_cursor` arguments (`SourceHandle::parks`) and `set_hide_cursor` calls (`SourceHandle::hide_cursor_calls`).
- **K-4/K-7.** `Settings.shared_pointer: bool` defaults to `false` and is omitted from JSON while `false` (`skip_serializing_if`), so existing `settings.json` files and IPC fixtures stay byte-identical. The settings panel exposes it as “Shared pointer”. `PeerView.caps` lists `"shared_pointer"` for a peer that advertises the bit.
- **Engine rules.** Shared mode is `settings.shared_pointer` on a host that is not Linux (`shared_mode`); on Linux the setting changes nothing. The capture source runs when `settings.controller` is on or shared mode is on. `Hello.controller` and the controller-only commands are unchanged, except that `Focus(Local)` is accepted in shared mode. A peer is *shared* when both sides sent `SHARED_POINTER` in this session's `Hello` and each side grants the other `perms.control`. The engine passes that boolean to the controller thread as `PeerUp.shared` and `CtlCmd::PeerParams.shared` and recomputes it on `SetPerms` and `PermsChanged`. Turning the setting off sends `CtlCmd::ReturnLocal` at once. `SetPerms`, `PermsChanged`, and re-pairing or trust changes of a live peer push the peer parameters again so the boolean stays current. A device with `settings.controller` off crosses edges and accepts manual focus only toward shared peers (`CtlCmd::SharedOnly`, `RouterIn::SharedOnly`).
- **Evidence.** `proto::tests::{samples_cover_all_variants, priority_per_variant}`, `session::tests` (Holder classification), `control::tests::{grant_policy_order_and_reasons, set_shared_reaches_the_source_and_holder_is_ignored}`, `api::tests::secure_defaults_match_k7_table`, `engine_control::{shared_pointer_setting_runs_the_source_without_the_controller_role, shared_pointer_cap_is_advertised_only_while_the_setting_is_on}`, and `desktop/ui-tests/settings.test.mjs`.

### Lease and holder semantics between shared peers

These rules apply only between two shared peers. Every other lease keeps the classic rules.

- **Holder belief.** Each device keeps `(epoch, holder)`, ordered by epoch, then `None < Some`, then device id. A device writes it only to claim the pointer for itself (`epoch + 1`) or, as the old holder, after a completed edge hand-off (`epoch + 1`, new holder). It adopts a strictly higher belief from a shared peer and answers a lower one with its own. It sends `Holder` to a shared peer when that peer comes online, after every change, on each follow retry, after denying that peer's `LeaseRequest`, and, as holder with the epoch unchanged, when a follower's lease expires or when the holder unlocks or wakes. Unlocking or waking is not a claim.
- **`LeaseRequest { Follow }`.** The actor checks static policy only (session ready, `perms.control`, usable sink, not locked or asleep) and forwards the request as `CtlCmd::SharedGrant`. The controller thread grants it only while its router is `Local`; otherwise it sends `LeaseDenied { Busy }` followed by `Holder`. Every request is answered exactly once.
- **`LeaseRequest { Focus }` from a shared peer** means “the pointer is moving onto you”, and the entry `MoveTo` follows. The same static policy applies; the takeover pause and the `controlling_others` check do not. The controller thread grants while `Local`. A device that is following, or switching toward, the requester it believes to be the holder first returns local and releases capture synchronously, then grants. Any other state gets `LeaseDenied { Busy }` followed by `Holder`.
- **Target side.** A target holds one shared lease per shared peer, concurrently, next to the single classic lease (`TgtCmd::Grant { shared }`). `TargetEvent::LeaseStarted` and `LeaseEnded` carry `shared`. Shared leases do not set `controlled_by` and raise no notices, and they count for the power guard. `on_target_lease_changed` reports a shared lease only when its purpose is `Focus` and no classic lease is active. A device that stops being the holder ends all of its shared leases with `Released` and waits for the target thread before it suppresses local input (`TgtCmd::EndShared`). It refuses to stop being the holder while a classic incoming lease is active. `TgtCmd::EndSlot` ends one peer's shared lease only.
- **Injected motion.** After the target dispatches `Motion` or `MoveTo` of a shared lease, it reports `InputSink::pointer()` and the wire delta to the controller thread (`CtlIn::Injected`, `RouterIn::Injected`). The idle holder evaluates edge crossing from the wire delta alone and only toward shared peers. A zero delta (the entry `MoveTo`) only places the pointer. Leaving the edge or pushing outward by eight raw motion units after shared entry re-arms it. A physical position echo never counts as another push.
- **Lock and sleep in all modes.** The actor tracks screen lock and sleep independently. The first active condition sends `CtlCmd::SetLocked(true)`, ends incoming leases and returns the controller to local input. Both conditions must clear before `SetLocked(false)`. Duplicate events are harmless. A wake at the lock screen or an unlock during sleep still denies classic, Broadcast and shared requests with `Locked`. New requests can resume once both conditions clear. Input captured during the block is never replayed.
- **Capture recovery.** Local focus alone does not confirm capture release. A failed release pauses forwarding and lifecycle admission, displays a recovery notice and retries up to three times at 100 ms intervals. After repeated errors the controller retires the old source and starts a new one. Admission resumes after a successful release, a fresh Observe acknowledgement, or a complete stop of the disabled source and its bridge. A barrier activation received during a lock or recovery is released immediately so it cannot initiate a handoff later.
- **Broadcast completion.** The controller assigns an attempt id and explicitly reports completion, including cancellation, timeout or denial before the first grant. A late grant to a cancelled request receives End. Remaining members keep their leases when another member leaves.
- **Lease outcomes.** `CtlEvent::LeaseOutcome.quiet` marks shared-pointer outcomes (`Follow` leases, and running leases to a shared peer). The actor raises no notice for them and the controller thread retries by itself. `Broadcast` leases to a shared peer are never quiet and never touch the belief.
- **Held controls (also classic).** The target thread calls `InputSink::finish_cleanup` only while no lease, classic or shared, is active. The macOS and Windows sinks report `cleanup_pending()` whenever a control is held, so the earlier unconditional sweep released every held key or button `RELEASE_RETRY` (100 ms) after it was pressed.
- **Evidence.** `shared::tests` (unit tests and `simulation_converges_to_one_holder`), `router::tests::{follow_*, injected_*, shared_only_blocks_non_shared_peers_and_allows_shared_ones}`, the shared-pointer rig in `control::tests` (from `follower_follows_after_a_holder_message` to `broadcast_outcomes_to_a_shared_peer_stay_classic`), `tests/engine_shared.rs`, and `engine_control::shared_pointer_setting_changes_nothing_on_linux`.

- **Edge failures.** An explicit crossing that fails, or an outward push blocked for the route's grant timeout (500 ms by default, 1500 ms on slow routes), emits the existing `Notice` with code `edge_failed` and a fixed, privacy-safe message. Suppress repeats on the same directed segment for four seconds or until successful entry. Background Follow retries stay quiet. Hidden desktop windows forward these notices and control failures to system notifications.

- **Edge diagnostics.** The local engine command `GetEdgeAttempts` returns `Reply::EdgeAttempts { attempts }` (type `edge_attempts`), oldest first, including a pending attempt. The controller holds at most 64 entries in memory. Each records milliseconds from the first attempt, physical or injected origin, negotiated mode and session generation when available, holder role, router state immediately after the push, armed and segment flags, outward motion, tracked count before reconciliation, physical probe result, outcome and elapsed milliseconds. `entered` means the entry was queued, without a native sink acknowledgement. Unmatched and disarmed pushes are diagnostic only and repeated samples are coalesced. No device identifiers, display names or coordinates, wall-clock timestamps, input values, clipboard contents or file data are included. No desktop command or wire message is added.

### State, defaults, and UI

- **K-4.** `AppState.pointer_on: Option<DeviceId>` names the device whose screen shows the shared pointer. It is omitted from JSON while `None` (`skip_serializing_if`), so the IPC fixtures stay byte-identical and no fixture was added. The actor derives it from `CtlEvent::Holder` and reports only what holds on this device: its own id while focus is local and at least one shared peer is online, or a peer's id while this device follows that peer. It is `None` in every other case, including shared mode off, no holder yet, broadcast, and a follower that failed open to local input.
- **Desktop.** The tray status reads “Pointer is on this computer” or “Pointer is on <name>” in place of “Controlling <name>”, and the tray item that sends `Focus(Local)` is labelled “Bring pointer here” on a follower (“Return control here” otherwise). A classic incoming lease still reads “Controlled by <name>”. The Devices panel shows the same sentence in `[data-role="pointer-note"]` (a polite live region, so a hand-off is announced), marks the holder's row “Pointer is on this device”, and labels the return button “Bring pointer here”. Nothing is shown while `pointer_on` is absent. The updater checks engine admission before downloading and again before installing. A holder with active followers and a follower both see instructions to turn off “Shared pointer” in Settings. Returning the pointer alone does not end sharing.
- **New peer default.** A peer record created by pairing gets `swap_ctrl_cmd = (this device is macOS) != (peer is macOS)`. The peer OS is known only from `Hello`, so the default is applied on the first `Hello` after pairing and saved with the peer list. Records that already existed, re-pairing, and any `SetPeerOptions` call made before that `Hello` are left alone. The pending default lives in memory: a restart between pairing and the first `Hello` keeps `false`. `TrustedPeer::new` and `peers.json` are unchanged.
- **Test hook.** `EngineEnv.os: Option<Os>` (`#[doc(hidden)]`, default `None` = the build's OS) sets the OS a test engine announces in `Hello`.
- **Settings.** The hint under the toggle states that every device needs the setting, pairing with every other device, and control allowed in both directions. On Linux the toggle is disabled with “Not supported on Linux yet.” unless the setting is already on.
- **Evidence.** `engine::tests::swap_default_only_when_exactly_one_side_is_macos`, `engine_pairing::new_peer_swap_ctrl_cmd_default_follows_the_os_pair_and_user_choice_sticks`, `engine_shared::app_state_reports_which_device_shows_the_pointer`, `tray::tests::shared_pointer_status_and_return_label`, `cmd_update::tests::installation_waits_for_device_control_and_unfinished_transfers`, and `desktop/ui-tests/{devices,settings}.test.mjs`. [Platform status and known limits](../matriks-kemampuan.md#shared-pointer-mode)

## Desktop status and recovery changes, 2026-12-12

The desktop and engine ship together. These changes extend K-4 and K-5. The K-2 wire format and existing saved profiles keep their current format.

- `ClipboardView.status` can be `unconfirmed`. A rejected queue write fails immediately. Once queued, the latest text offer has 60 seconds for a matching result. The engine uses the destination ID, the live session and an offer version that increases across reconnects. Missing confirmation does not trigger a retry. A newer copy or explicit send takes ownership of the displayed status, even if reading the new clipboard fails.
- Outgoing `TransferState.type` distinguishes `queued` (waiting for a slot), `preparing` (building the manifest) and `offered` (waiting for an answer). If the control queue refuses the offer the transfer fails with `offer_not_sent`.
- `TransferView.counterparty` is an optional lowercase hex device ID. It identifies the original sender on receipt and the final recipient on send or forward. `peer` remains the adjacent connection. Older snapshots can omit the endpoint. Do not infer direct delivery from a missing origin.
- Incoming `TransferView.partial`, when present, contains `total` top-level entries in the original offer and an `entries` array of final per-entry outcomes. Existing clients' snapshots can omit this field. The receiver can report saved entries during conflicts and after interruption. A sender cannot infer publication from transferred bytes. Only the desktop resolves a stored path for `transfer_reveal` when at least one entry was published. No destination path is serialized.
- `transfer_resolve` accepts a valid subset of conflict decisions. An invalid rename produces feedback identifying the original entry. An omitted conflict stays staged even if its original name subsequently becomes available. An explicit retry is required to use that name.
- `answer_in_ms` also applies to conflicts. The receiver's 300-second deadline starts at the first conflict. An unsuccessful retry keeps that deadline. An unanswered conflict expires with `conflict_timeout`. The sender's wait after verification allows 600 seconds for two publication attempts of up to 120 seconds, the decision window and 60 seconds of slack.
- A Broadcast attempt can finish before its first grant. The controller signals completion by attempt ID. Late lease acknowledgements retire the matching request without evicting a participant of a newer attempt.
- The desktop marks BLE cells as `not-in-build` when BLE is omitted. Non-BLE `linux_wayland` cells use that same status when the Linux Wayland backend is omitted. This is a local build decision. Physical validation remains tracked in the support matrix.

## Connection diagnostics and manual addresses, 2026-12-13

Failed K-4 diagnosis steps include an optional snake_case `code`, a technical `message` and user-facing `advice`. The complete `detail` remains available to older clients. Successful and skipped steps omit the new fields. The desktop displays `detail` intact when it receives a legacy result. The K-5 fixtures `event_diagnosis.json` and `diagnosis_failed.json` cover both formats.

Desktop `diagnose` and IP `pair_with` validate addresses with `RouteTarget::parse_input` and preserve the submitted spelling for matching responses. The 253-byte hostname limit excludes the optional trailing dot and port. BLE pairing accepts identifiers of 1–64 UTF-8 bytes without whitespace or control characters. Rust and JavaScript tests share the examples in `fixtures/net/`.

## Matching connection checks, 2026-12-23

Desktop `diagnose` accepts an optional `request_id` between 1 and 9,007,199,254,740,991. The engine echoes this value in the `diagnosis` event for that check. Calls that omit it retain the previous event shape. The address stays a string, including any explicit port.

Network waits for its event subscription before dispatch and accepts the first response matching both the active ID and the submitted endpoint. A timeout, another check, editing the address or retrying pairing for the same address retires the previous request. Late replies cannot replace the current verdict or bring back a dismissed warning.

A paired verdict requires exactly four successful steps in order, `resolve`, `tcp`, `tls` and `trust`. Each step has a string `detail`, a nonnegative safe integer `elapsed_ms` and no error information. A partial reachability report cannot confirm pairing.

## Display editor requests, 2026-12-23

The editor subscribes before sending `layout_preview`. Each preview uses a fresh `req` even when the panel remounts. Only a complete response for the active request can replace the displayed routes. Retrying a preview does not submit a layout. Both endpoints must reference distinct computers and known screens. A segment must lie on their shared edge. The editor uses the engine’s placement for newly detected displays and the current size in a `monitor_resized` conflict.

A successful `layout_apply` returns the submitted geometry with engine revision metadata. On a missing, malformed or mismatched receipt, the editor reads `layout_get` once. It never automatically repeats a write. If the geometry cannot be confirmed or a newer layout arrives while a save is in progress, the editor keeps the draft for review. The editor validates revision metadata, detected monitor scale and primary flags before using them in the next save. A complete read or state update includes `detected`. A save receipt can omit it. Changes to a display’s geometry, scale or primary flag during a save preserve the draft and disable replacement until the user reloads.

## Saving settings across concurrent changes, 2026-12-13

The desktop command `settings_set` accepts either the existing `settings` object or a `patch`. The panel sends only changed fields, each with its `before` and `after` values. The shortcut is one `chord` edit. Device integration switches use separate `exp_ble`, `exp_wayland` and `exp_drag_native` edits. The actor merges these edits with the current settings. If a field differs from both supplied values, the entire operation fails with `settings_conflict`. Repeating an applied edit is safe.

A successful patch returns `settings_rev` and the effective `settings` together. The legacy full-object response remains unchanged. A patch cannot set `version` or `clipboard_paused`. A legacy full-object save that would resume a paused clipboard returns `settings_conflict`. Use `clipboard_pause` to resume sharing explicitly. The persisted settings schema and peer wire protocol are unchanged.

## Shared pointer shutdown and clipboard retries, 2026-12-13

During a handoff, `EndShared` still requires that no classic incoming lease is active. When the user disables shared pointer, the controller queues `DisableShared` after previously granted requests. The target ends all shared leases, retries any pending key releases and emits each shared `LeaseEnded` after cleanup. The classic lease can continue and the actor stays responsive.

The local clipboard keeps at most one retry after an OS busy result. A newly accepted offer supersedes that retry and prevents late busy results from older writes from scheduling work. A rejected offer leaves the existing retry intact. Each retry rechecks clipboard ownership, the session, permissions and focus.

## Permission changes and desktop session feedback, 2026-12-13

Re-pairing a connected device applies its saved permissions to the live session through the same path as `peer_set_perms`. Revoking control ends the affected lease. A failed save leaves the existing permissions in effect. The desktop reads the post-pairing summary from the paired device’s confirmed permissions.

The target tracks each key and mouse button across classic and shared leases. Only the first press and the final release reach the OS. When a shared Focus lease expires, automatic clipboard access ends immediately and pending implicit file staging is cancelled. The target keeps retrying failed releases before acknowledging `LeaseEnded`. A local clipboard retry takes ownership of the visible status, so a late result or timeout from a forwarded copy cannot replace that status.

While waiting for the first Broadcast grant, the desktop snapshot reports `focus.mode = "broadcast"` and an empty `members` list. No device receives Broadcast input yet. The shell and tray can stop the attempt, and the panel can cancel it before the first snapshot arrives. The `broadcast_finished` counter records completed attempts, even when a rejection arrives between two snapshots. A late `broadcast_stop` leaves unrelated remote control intact.

For a peer target, `focus_set` accepts an optional positive JavaScript safe integer `request_id`. When the latest tagged request completes, including denial or cancellation, the snapshot echoes its ID in `focus_request_finished`. An older completion cannot overwrite that result. The current focus identifies the actual recipient. Untagged requests remain supported. Shortcut registration warnings apply to the incoming controller and configured chord. A successful retry emits `shortcut_restored`.

## Desktop adapters and two-step file copies, 2026-12-13

The three saved `experimental` switches retain their original names and default to false. Saving `ble` attaches or detaches the radio independently of the IP listener. Saving `drag_native` changes local drop targeting and drag handles. A Wayland backend change takes effect on restart. The wire protocol and pairing permissions are unchanged.

- Optional `AppState.backends` reports the running desktop `session` (`macos`, `windows`, `x11`, `wayland`, `headless`), `ble`, `wayland`, local `caps` and nullable `radio`. The saved preference can differ from the running backend. `support` records build and gate status separately. Clients reading earlier snapshots may omit the runtime indicators.
- `radio.scan` and `radio.advertising` report the two roles independently. Each can be `idle`, `starting`, `active`, `unsupported`, `permission_denied`, `unavailable`, `interrupted` or `failed`. `scan_id` distinguishes successive scans. A Bluetooth candidate can include `rssi` in dBm. Neither the name nor signal strength proves identity. Pairing still requires the matching six-digit code.
- `files_send` accepts an optional `relayed` boolean. When supplied, the engine verifies the reviewed route type and permissions at dispatch. Omitting it preserves automatic route selection for older clients.
- On a completed incoming transfer, optional `can_drag` lets the UI display handles for published entries. The local command `transfer_drag` takes `offer`, `peer` and the exact published `entry` name (including any rename). It accepts no path. The desktop checks the current receipt, the saved item, the focused main window and a held mouse button. It only offers a copy to the local file manager. An interrupted or rejected drag leaves the received item in place.
- A completed `WindowEvent::DragDrop` on the main window grants a validated native selection for one send. A hover, auxiliary window, or JS event on its own grants nothing. The UI converts physical pixels on Windows and logical window units on WebKit to CSS coordinates at release. A local drag of a saved result back onto the source window is rejected.
- `transfer_reveal` takes `offer` and an optional `entry`. Omit it to locate the first saved item. A supplied name must match an actual published name in the incoming results, including a rename. The desktop checks the original receiving folder and rejects missing items and symbolic links. Skipped and failed names cannot select an existing file.
- Device targeting uses the existing file transfer protocol. The receiver can review the offer independently. This workflow does not negotiate continuous-drag capabilities or change handling of `Purpose::Drag`.

## File routes and desktop settings, 2026-12-14

### File destinations and controller sessions

A target keeps each controller’s roster with the live session that supplied it. A destination can appear through several controllers. The target prefers a usable route and breaks ties by controller ID. The list stays bounded by `MAX_ROSTER`. Revoking control or closing a session removes its routes. Restoring control triggers a fresh roster even when no destination changed. Relay availability requires the sender to be allowed to send to the controller, the controller to accept from the sender and send to the destination, and the destination to accept from the controller.

The desktop snapshot adds an optional `via` object on a roster entry. Its `controller` is a hex device ID and its `session` is an opaque decimal string. A direct connection takes precedence. For a relayed offer, `files_send` sends `relayed: true` together with the reviewed `via`. Selection by button and selection by drop use the same checks. A changed route or receive label clears the selection but keeps the files. The actor validates the controller and generation again before submitting the offer. A sender must start a fresh relayed transfer after a disconnect. Direct transfer resume remains available. Older callers may omit `via` and use the currently advertised route.

### Live display metadata

`Caps::PEER_METADATA` (bit 14) negotiates `Message::PeerMetadata` (postcard discriminant 27, normal priority, one frame). Its fields are `name` and `receive_label` in that order, with the same byte limits as `Hello`. The message is sent only when both ends advertise support. It refreshes display metadata and the controller’s outgoing roster without restarting the transport. The folder label is the final path component. Pairing identity, permissions and already published files are unchanged. Older peers retain their previous metadata until the next handshake.

### Live input and clipboard availability

`Caps::LIVE_AVAILABILITY` (bit 16) negotiates `Message::AvailabilityChanged` (postcard discriminant 29, normal priority, one inline frame). Both sides must include the bit in `Hello`. The `caps` field is a full replacement for the current `CONTROL_SOURCE`, `CONTROL_TARGET`, `POINTER_ABSOLUTE`, `BROADCAST_TARGET`, `LAYOUT_SYNC`, `CLIP_TEXT` and `CLIP_FILES` bits. A missing bit in this set means that capability is unavailable. Reject the entire update if it includes other bits or an inconsistent combination. Preserve every other bit from the handshake, including unknown bits.

The update changes neither the controller role nor either side’s permissions. A target losing input access releases the active lease. The controller removes affected screen edges and pending requests. Other Broadcast members can continue. Restoring access allows a new crossing. Clipboard version limits survive the change and each returning clipboard kind starts with the current copy held for explicit sending. Unrelated file transfers keep their session. Older peers, changes outside this field set and a failed attempt to queue the update use a fresh handshake.

### Return shortcuts and launch at sign-in

The desktop IPC snapshot can include `backends.unsupported_return_keys` and `backends.named_profile`. The active capture session determines the key restrictions. Startup falls back to the default return shortcut and queues a notice when a saved shortcut is unsupported. A save containing an unsupported chord fails validation.

The OS login entry belongs to the default profile. Named desktop profiles ignore legacy autostart values, reject enabling autostart and leave the OS login entry alone. The test bundle has its own login entry. Failed changes can retry on later state updates following a 30-second delay or when the requested value changes. On `autostart_failed`, the main window can invoke `retry_autostart` without arguments. Only a pending change for the current saved value can be retried. The desktop emits `autostart_restored` on recovery and does not expose the launcher command or path to the WebView.

## Desktop control and transfer confirmations

- A snapshot can include `session_blocked` and `shared_controllers`. An omitted value means false or an empty list. Each controller is a `PeerName`. The tray and session bar also account for the existing `controlled_by` field. Taking back control ends all incoming leases.
- A receiving transfer awaiting a manual answer includes `review`. Its `entries` array contains relative paths and byte counts. The opaque `token` identifies that local offer instance. Send it back with `offer` and `accept` in `transfer_answer`. A stale reply has no effect. Wait for the engine to confirm the transition. This changes the desktop command contract and leaves the peer wire format unchanged.
- The native picker and main-window drop handler record selections in the active runtime. The send command consumes the selected paths as one set. Unselected paths and expired grants fail before dispatch. The destination picker uses a separate grant. Settings can retain the current directory.
- A peer needs the local control grant to apply a layout. A bidirectional setup needs both grants. Restoring the original layout after a late edit still uses the original revision and detected monitor set. Replacing a newly arrived revision requires a second review.
- `app_update_info` includes the normalized profile name. The unnamed profile uses `default`. Each profile has its own launch-update preference. Regular manual-update bundles include `download_page` so the address stays readable even when the default browser is unavailable. The main window can call `app_open_downloads` without arguments after a click. The desktop checks the bundle and opens only the built-in release page. QA and in-app update builds refuse this command.

## Cross-screen file copies

- `peer_set_options` accepts either the existing pair of connection and keyboard options or a `files` object. File options default to false. A sender with file permission can select either `edge_send` or `cross_screen`. A receiver with file permission can enable `allow_drop` and independently opt into `accept_direct` for direct offers from this peer. Revoking a file permission clears the corresponding options.
- Both peers must advertise `Caps::FOLDER_DRAG` (bit 15) to use `Message::FolderDrag` (postcard discriminant 28, normal priority). Each message carries an offer ID and a `FolderGesture`. The sender identifies the destination monitor and item count on `Enter`. Coordinates in `Enter`, `Move` and `Release` range from 0 to 65535 on each axis of that monitor. The sender can abort with `Cancel`. It also releases the folder with `Cancel` if preparation fails or is cancelled before the first offer is sent on that session.
- On release the receiver resolves the folder locally and replies with `Placed` or `Rejected`. Only `Placed` permits a direct `Purpose::Drag` offer. The destination path stays on the receiver and can be used once by the matching peer, session and offer within ten minutes. A failed drop never redirects the transfer to the default folder. The normal transfer review still applies unless automatic acceptance is enabled.

## Optional access requests during pairing

- The pairing client offers `tetituts/pair/2` and `tetituts/pair/1` in the same TLS handshake. Both use the same certificate checks, exporter, six-digit comparison and confirmation state machine. The negotiated protocol applies to that connection alone. A legacy connection keeps its original frames, deadlines and independent permission choices.
- Both versions close admission after 60 seconds. On `pair/2` only the active candidate with a displayed code can continue after that point. The initiator has 120 seconds to decide. Receipt of the initiator's first Confirm starts a separate 120-second review period, including for manual setup. In each phase the computer waiting for the other user allows an additional 30 seconds for delivery. The final acknowledgment keeps its 30-second timeout. A click at or after the local deadline cannot renew it. Explicitly closing admission, declining or disconnecting still ends an unconfirmed attempt.
- `pairing.awaiting_decision` is present and true while a local code dialog needs a response, even when `open_until` is null. The desktop suppresses the option to reopen pairing during review. The receiver reports `closed_reason: paired` only after the protocol finishes and storage succeeds.
- The optional `pairing.incoming_attempt` is a positive local attempt number. It identifies an unanswered incoming request before the sender chooses access and while the receiver reviews the request. During review it matches `incoming_review.attempt`. It is omitted once no incoming decision is needed. The snapshot omits the code, fingerprint and access proposal for the pending request.
- The optional `pairing.outgoing_status` identifies an accepted dial through local confirmation and its final outcome. The optional `pairing.incoming_result` keeps the last incoming outcome separately. Each contains only a local `attempt` and `status`. Only the outgoing slot can be `active`. Final values are `paired`, `rejected`, `expired`, `access_changed`, `gagal_simpan`, `target_window_closed`, `connection_timeout` or `failed`. The engine records a successful result after the local save. These fields contain no comparison code, peer identifier, permissions, address or error text.
- When two comparisons with the same peer are awaiting decisions, `pairing.preferred_attempt` identifies which local attempt to show first. Both computers prefer the connection started by the device with the lower bytewise fingerprint. A received access request takes priority, including a request for manual setup. This field is absent for unrelated peers and single comparisons. Both remain subject to the original deadlines and explicit confirmation rules.
- A saved permission change, forgetting a peer or approving a replacement request invalidates superseded attempts for the same full fingerprint. The local result is `ok: false` with `why: access_changed`. A late acknowledgment cannot recreate pending trust. A saved controller opt-out overrides a pending opt-in. Revoking a file direction clears the corresponding file options during pairing and ordinary permission edits. Loading a saved peer also clears obsolete options.
- On `pair/2`, the initiator may encode its Confirm frame as the postcard tuple `(PairMsg::Confirm, PairingRequest)`. The six booleans, in order, are `control`, `clipboard`, `files`, `shared_pointer`, `clipboard_return` and `files_return`. The two control modes are mutually exclusive. Clipboard text and file offers flow from initiator to receiver. A `_return` field asks for the opposite direction too. It is set only when the initiator allows both directions here, and it is invalid without its feature. No release has used `pair/2` with the earlier four booleans. Development builds from before this change cannot complete a request with later ones. The receiver can decline or choose a subset. A bare Confirm still works and means manual setup. Frame size and exact decoding rules still apply.
- A `pairing_prompt` may include `supports_requests: true`. The initiator passes an optional `request` to `pairing_confirm` alongside the local decision. While the receiver is waiting, the first queued Confirm emits `pairing_review` on the same IPC event channel with the receiver’s local `attempt` and the request or null. A review never advances the confirmation state machine. Only the local user's explicit confirmation supplies that computer’s `perms` and `make_controller`. For a known fingerprint, the desktop displays requested features alongside the saved permissions and keeps the local selections unchanged. Other attempts and duplicate reviews are ignored.
- After a WebView reload, the main window may invoke `pairing_refresh` once its listener is ready and `awaiting_decision` is true. The engine expires overdue requests first. It can re-emit the preferred active `pairing_prompt` (the newest active attempt if no preference is given) and its first `pairing_review`, including an explicit null request. The prompt carries six ASCII digits and a 64-character lowercase hexadecimal fingerprint. Neither value is reconstructed from the snapshot. This command never opens admission, changes the deadlines or submits a decision. If the comparison is unavailable, the receiving computer can still close the request.
- The desktop checks each pending attempt once and checks again when an incoming review becomes available without its event. A prompt in the opposite direction never declines an unanswered comparison. When the selected comparison ends, the other can still be active. An observed, unanswered attempt that disappears from the snapshot can release its dialog even if its result event was lost. The desktop can recover a missed result for the matching direction and attempt after a submitted approval, including when a second dialog replaces the first. Replaying a snapshot never sends a decision. After three minutes without a result, an idle snapshot can release a submitted comparison with an unconfirmed message. A live engine attempt retains its slot. A failed or unanswered decline allows explicit recovery. A manual reload asks only for the current comparison. A terminal result associated with an outgoing prompt takes precedence over a late `pair_with` reply. Five seconds without acknowledgement or evidence of a live attempt allows the user to retry a dial or window change. A timer never resends the command.

## Desktop session recovery and reviewed actions, 2026-12-21

### K-2 and K-3. Clipboard, capture and desktop access

- The serialized protocol messages and capability bits stay unchanged. A `ClipFetch` is valid only for the text version announced to that session. Before returning data, the source checks current permissions, the local change token, sensitivity and ownership again.
- When two directly linked `CLIP_MESH` peers send their first fetches before either receives the other’s data, both have made a local copy. For that pair, the higher device ID retains the local text and answers the fetch normally. The other peer applies that text. This rule applies only while the local token still matches, with no explicit send to another destination. It does not order copies throughout an arbitrary mesh or compare clocks.
- `InputSource::start_cancellable` lets an adapter end startup after the operation is canceled. A late control is retired before use. The Wayland adapter cancels pending requests, closes the portal connection and joins the workers. A decline remains in effect until a new user action.
- `InputSink::remote_input_status` and `retry_remote_input` have defaults for adapters without a session prompt. A Wayland user can request a new RemoteDesktop session while unlocked and without an active input lease. A session change does not grant a peer any permission.

### K-4 and K-5. Actions on the main window

- `AppState.capture` and `remote_input` report the active adapters separately from build support. `session_blocked` suspends clipboard sharing during lock, sleep and initial session checks. The saved pause choice remains independent. `retry_capture` and `retry_remote_input` are restricted to the main window.
- `lan_browse` accepts an optional `refresh` flag. Discovery status includes LAN interruptions and an in-progress flag and completion revision for Tailscale checks. A completed check advances the revision even when the result is unchanged.
- `PairingView.incoming_review` and `outgoing_review` bind the review deadline to the local attempt. The admission deadline only limits new requests.
- `PeerView.session` is an optional opaque decimal string. It identifies a local connection generation. It never authorizes an action. `broadcast_start` can supply the session and selected monitor ID for each recipient. The actor validates the whole selection before starting. Manual `clipboard_send` can supply the reviewed session.
- `files_send` accepts an optional `review` with `session` and `receive_label`. The receiver label is display metadata. A relayed review binds to the selected controller session and the advertised destination. The sender cannot see a separate downstream connection generation. A stale review fails before starting a file offer.
- `TransferView.preparation` counts entries and bytes checked locally. The total may be absent while walking directories. These counters exclude transferred bytes. Cancel applies during both phases.

### Profiles, rollback and dependencies

- Rust uses `Settings.integrations`. The saved settings and IPC object retain the key `experimental` for older installations, and deserialization also accepts `integrations`. Existing `exp_*` patch names remain valid. The three switches default to off.
- `PeerRecord.awaiting_peer_os` lets the first Hello finish choosing the Ctrl/Cmd default after a restart. An explicit user choice takes precedence. For a Windows edge that sends on release, the record uses `release_at_edge` and leaves the older immediate-send flag off. A downgrade cannot silently change a release gesture to immediate sending.
- The `net` feature now uses `if-addrs` directly at the version already present through `mdns-sd`. A wildcard TCP listener tracks usable addresses on active interfaces, including local links without a default route. The displayed port is the bound port. Omit loopback, multicast, unspecified, limited broadcast, Tailscale and scope-dependent IPv6 addresses. A new interface can end the wait for a scheduled LAN retry. A manual disconnect stays in effect. Listener updates and failures carry a local generation token. No wire field or stored address changes.
- The networking feature adds `unicode-normalization` for NFC file names. Normalize each outgoing component before validation and collision checks. Local reads still use the original path. No manifest field or file bytes change. The no-network core does not need this dependency.
- A second normal launch of the same profile signals the existing window through a session-local event on Windows or a datagram socket in the private profile directory on Unix. Only the profile lock owner listens. No arguments are forwarded and no network listener is added. A launch with an explicit port override retains the lock conflict instead of silently ignoring the override.

See the clipboard simulator, `tests/engine_control.rs`, `tests/engine_pairing.rs`, `tests/engine_sharing.rs`, `tests/ipc_snapshot.rs`, the desktop profile tests and the native WebView checks. Physical-device gates are tracked separately in the [capability matrix](../matriks-kemampuan.md).

### Route changes and incoming clipboard progress

- The authenticated socket address determines the active Tailscale node and data route, including a short host name. The saved name remains available for reconnect. Only a confirmed direct path qualifies for the fast per-file limit. Preparation checks sizes before hashing and verifies the final manifest again. Control lease timing is independent of the data limit.
- `HookHost::last_clip_part` defaults to `None`. A live host can return a monotonic arrival time for a validated in-order fragment matching the requested `ClipData` version on that peer's current session. The temporary progress record holds only the version and time. K-2 tags, final decoding, field limits and the local change-token check are unchanged.
- A remote text fetch expires after five seconds without progress or ten minutes in total. `ClipboardView.status` then reports `timed_out`. The five-second local read deadline and `unconfirmed` for a missing reply to an outgoing text offer are independent.

### Bluetooth packet sizes and flow control

- Each GATT message uses a consistent fragment size. The first fragment determines the incoming size independently from the local write limit. The sender reads the current limit at each new message. Existing channel headers, sequence checks, maximum lengths and credit windows are unchanged.
- K-1 adds `Caps::BLE_CREDIT_PACING` at bit 20 for BLE control sessions only. This bit stays fixed across OS availability updates. A peer starts returning credit early before sending its Hello so the dialer can finish sending a large Hello. If the remote Hello omits the bit, the original grant thresholds and send windows apply. No new message, channel header, setting or stored value is required.
- With both Hellos validated, each side counts bytes sent and still awaiting read credit, including bytes from the TLS handshake. The sender allows up to 1,024 outstanding bytes on channel 0 and 960 per file channel, capped by the original window. The receiver returns credit after reading at least 64 control bytes or 480 data bytes, or the original quarter-window threshold if smaller. The original windows still govern inbound validation. The platform buffer bound includes the extra five-byte credit frames.
- BLE sends large control messages in 384-byte `Part` chunks. Before sealing another TLS record the mux leaves input available for batching while a control grant is outstanding. Writes already in progress continue. Lease, input and keepalive frames retain priority. File setup and completion messages at the head of the normal queue may interrupt multipart clipboard text. A multipart file manifest uses a separate stream ID. Other normal messages keep their order. The original four-stream receive limit, file offer deadlines and lease timings remain unchanged.
- During simultaneous dials, releasing a superseded live session preserves the pending outbound BLE link. The winning session uses that link for both credit negotiation and data channels.
- On macOS, a central connecting to the same peripheral waits up to 4 s for the previous pipe to drain and CoreBluetooth to report disconnection. This uses part of the existing 15 s connection budget. Before cancelling a closed pipe, the central disables notifications and waits up to 750 ms for confirmation. This timer checks the original pipe identity. A missing disconnect callback reserves the identifier for at most 4 s after cancellation. Adapter shutdown clears all reservations. A duplicate notification state callback cannot replace a live pipe.
- The macOS central retries one connection reset during initial GATT setup if the adapter remains powered on and the original deadline has time left. The retry ends at the first successful pipe and never repeats TLS or pairing messages.
- On Linux, `platform/ble` uses the already locked `async-channel` and `futures-lite` crates directly to cancel per-subscription BlueZ signal streams. A lost adapter or service ends the corresponding subscription and closes its pipe. No new runtime daemon is required.
- `ControllerLease` waits at most 1100 ms for a challenge after a grant or the last response. A shorter configured lifetime still wins. The target lease, grant deadline, heartbeat negotiation and wire format are unchanged.

### Local cursor and screen saver recovery

- The Windows desktop starts a hidden copy of its own executable with `--tetituts-cursor-recovery` before capture. The child accepts only a fixed greeting and a shutdown byte over anonymous pipes. It opens no profile, credential store or network connection. A marked cursor change can be restored after an unexpected exit once the session reservation becomes available. Hiding stays disabled without a ready child.
- On X11 the existing `x11rb` dependency enables the Screen Saver extension. If the extension is present, activation or cycling releases an active grab and new grabs are rejected while the saver is active. Input processing yields after a bounded batch. The login session monitor continues to handle lock and inactivity independently.

### Transfer failures after acceptance

- K-2 adds `Caps::TRANSFER_ERRORS` (bit 17) to `Hello`. It grants no file permissions. A session can use the extra reasons only if both peers advertise the bit. The existing offer rejection `RejectReason::NoSpace` remains available before acceptance.
- `TransferCancel` keeps tag 19, the 16-byte offer ID and its reason. `CancelReason` keeps indices 0 through 5 and appends `NoSpace` (6) and `SourceChanged` (7). No file name, system error or free space value travels with a cancellation.
- Only the receiver can report a full destination, and only the sender can report a changed source. Unsupported reasons and reasons from the wrong endpoint become `Error` (5). A controller checks each leg independently. Queued replies use the current session's negotiation when sent.
- Failures during final exclusive moves retain the receiver's completed results. The receiver reports a space or quota error before cleaning up unfinished entries. K-5 uses the existing `no_space` and `source_changed` codes. After interruption, the optional local `partial.unfinished` list names the remaining top-level items. It is omitted while the conflict editor is open and when empty. Only `partial.entries` may supply saved-file receipts.

### Preparing a file destination

- K-2 appends `TransferPreparing { offer: OfferId, prepared: u32 }` at postcard index 30, normal priority and inline only. It requires `Caps::TRANSFER_PREPARATION` (bit 19) in both Hellos on the current leg. The capability is fixed for that session and grants no permissions. A controller checks both legs separately. A peer without the bit keeps the existing offer and answer exchange.
- For an approved Drop or Drag, the receiver sends zero before creating the temporary files. Further reports count prepared manifest entries, including explicit directories and synchronized empty files. Implicit parent directories do not count. The count cannot exceed 10,000 or the offer's entry count. Only the destination leg can report progress. Duplicate, decreasing and late counts cannot renew a deadline. The clipboard uses its existing deadlines.
- The initial report must reach the sender before its 60-second offer deadline. Setup allows 60 seconds without progress and at most four minutes from the first report. Each controller forwards at most four updates per second. Only a valid positive `TransferAnswer` allows data to flow. The receiver's 30-second connection timer starts at readiness. Replaying verification or a receipt after reconnect requires an earlier accepted data phase for the same transfer.
- K-5 adds optional `TransferView.destination_progress` with `prepared` and `total` entry counts during setup. Counts disappear on readiness, failure, cancellation or suspension. Only final outcomes confirm which files were saved. A stalled setup reports `setup_timeout`.

### Progress on a file data connection

- K-2 adds `Caps::TRANSFER_CHECKPOINTS` (bit 18) to `Hello`. Both ends of a data connection must have advertised the bit in the bound control session. The bit grants no permissions and stays fixed across availability updates. Without it, the wire format and terminal exchange are unchanged.
- Each new data connection starts with a count of zero. Count the last CHUNK of each non-empty file, including the suffix of a partially received file. Directories, empty files and previously verified files do not count. After every 64 such files the sender waits for a five-byte reply before sending another CHUNK or END. The reply contains tag 4 and the zero-based manifest index of the last file as a big-endian u32. The receiving endpoint replies after the file passes its digest check and disk sync. Existing I/O deadlines and cancellation still apply.
- A controller negotiates each leg independently. It forwards the last CHUNK of the group, waits for the downstream checkpoint when supported and then replies upstream when requested. It never forwards a checkpoint to a legacy peer. An unexpected frame or mismatched index fails the exchange. The checkpoint carries no publication result and cannot replace END, the verification ACK or `TransferDone`.

## Desktop receipts and reviewed device settings

The bundled desktop sends the complete reviewed group in `before` with each `peer_set_perms` or `peer_set_options` write. For permissions this is the six permission flags. For options it is either both connection and keyboard flags or the object containing `files`. The desired fields keep their existing names. Missing or mismatched groups are rejected at the desktop boundary.

The actor handles `EditPeer` in one turn. If the reviewed group differs from the saved group it returns `settings_conflict` before writing, changing access or notifying a peer. Other groups remain independent. The panel checks the latest state and waits for a new user decision.

`ClipboardPause` returns `SettingsPatched` with the saved revision and effective settings. The desktop keeps the latest settings across older queued snapshots, honors a live session lock and returns only `settings_rev` from `clipboard_pause`. A previous desktop may return `null`. An unrelated settings revision cannot confirm a conflicting clipboard state. These changes leave the network protocol and saved profile format intact.

## Reviewing desktop changes during recovery

The desktop calls `settings_get` with `with_revision: true` to obtain `settings` and `settings_rev` from one snapshot. Omitting the option preserves the original settings response. With a revision, an event must be newer than the save baseline and match every submitted value. Without an initial revision, a separate status read may report that all saved values match. Leaving a pending save retires its local confirmation handler. It cannot cancel or repeat the write.

For an accepted `pairing_confirm`, `before` carries the six saved permission flags reviewed for this peer, or is absent for a new peer. The engine checks the current values for the peer attached to the attempt. If they differ it cancels that attempt and returns `settings_conflict`. Declining remains available even when access has changed.

`retry_listening` accepts a `target` of `{"port": 25101}` for a reviewed port or `"bluetooth"` for incoming Bluetooth. The engine checks the current saved configuration before retrying. Bluetooth requires a live network listener and leaves its port unchanged. The existing `set_listening` command remains available for explicit changes.

## Appearance and in-app help, 2026-12-25

- **K-4.** `Settings.theme` is `"system"`, `"light"` or `"dark"`. It defaults to `"system"` and is omitted from JSON while it has that value, so existing `settings.json` files and IPC fixtures stay byte-identical. An earlier version ignores the field and follows the system.
- **K-5.** `settings_set` accepts `theme` with the reviewed `before` value, like the other fields. A stale value returns `settings_conflict` without saving. The desktop applies the saved value to its windows, title bars and menus. It never leaves this computer.
- **Desktop.** `help_text` takes no arguments and returns the troubleshooting guide that was built into the app. It reads no file, profile or network and is available to the main window only.

## Idle sleep, 2026-12-30

- **K-3.** `PowerHint` adds `hold_awake`, with a default that holds nothing. `hold_active` no longer blocks idle sleep on Windows and Linux. macOS never did, so all three platforms now follow the same rule for a connected computer that nobody uses.
- The engine holds `hold_awake` while a session is open and at least one of two things is true. A transfer is being prepared, moved or saved, or input crossed any session within the last ten minutes. Both directions count, because the controlling computer captures its own mouse and keyboard. Offers, conflicts and suspended transfers do not count.
- A lease alone does not count. With a shared pointer every follower holds one for as long as the computers are connected.
- `PeerView.last_error` reports an unanswered control request as such. It used to read “protocol violation”. The wire format and IPC payloads are unchanged.

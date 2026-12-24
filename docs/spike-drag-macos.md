# macOS native drag-and-drop spike (WS-75)

This historical decision concerns holding one mouse button across a display boundary. The current [two-step copy](gerbang/GF-DRAG.md#two-step-copy) starts a new local drag with a saved file URL on a physical press in Tetituts. It uses no posted mouse event, promised file or remote start. H-4 remains open for the original continuous gesture.

This record covers the WS-75 spike for L-18. Passing results below come from commands that ran without special permissions. All real drag behavior still requires manual testing. The spike is a test probe. Section 6 contains the proposed product interface.

## 1. Summary and decision

**Recorded decision: stop by default while H-4 is pending.** WS-75 subtask 6 defaults to stopping without H-4 evidence.

| Item | Status |
|---|---|
| L-18, drag-and-drop spike decision | Awaiting H-4, which also requires H-1a and H-1b |
| H-1a signing identity and H-1b Accessibility and Input Monitoring permissions | Pending |
| H-4, 10 trials per step | Pending |
| GUI probe execution | Pending |

Proceed only if H-4 meets all five criteria in section 8. The file list must be readable at least 9 times out of 10, the native drag must deliver the file to the chosen subfolder, the fully injected gesture must pass at least 9 times out of 10, Escape must cancel without remnants, and source files must remain intact.

Under the current decision and [GF-DRAG](gerbang/GF-DRAG.md):

- WS-76, which implements Mac-to-Mac drag, remains conditional on WS-75. The contract maintainer does not add a drag port at the G-4/G-5 boundary.
- `X-DRAG-macos-macos` remains `not-implemented`. The skeleton in `platform/macos/src/drag.rs` still returns `Unsupported`.
- Q-9(a), writing Windows and X11 drag code in G-5, follows Q-9(b) instead. WS-79 is deferred and will start with its own spike and port proposal.
- Q-10(b), which requires at least one passing cross-OS drag direction, cannot be reached before WS-79 produces code. The record therefore shows an unmet prerequisite rather than a completed gate result.
- The one-Mac WS-75 L-18 spike does not satisfy GF-DRAG. The drop zone remains the interim way to send files.

## 2. Environment

| Item | Value |
|---|---|
| macOS host for build and tests | 27.3 (build 26C5047e) |
| H-4 device and macOS version | Pending. Record the OS version, build, and Finder version when testing. |
| Signing identity | H-1a pending. The scripts use “Tetituts Local Dev”. |
| Bundle | `~/Applications/Tetituts-dev/Tetituts.app` or `$TETITUTS_DEV_HOME`, bundle ID `local.tetituts.desktop`. The probe executable is installed as `Contents/MacOS/tetituts-desktop`. |
| Launch | Use `open -n -W`. Direct execution from Terminal attributes permissions to Terminal. |

In `platform/macos/Cargo.toml`, the spike adds features to existing crates: `NSGeometry` in `objc2-foundation`, and `NSDragging`, `NSDraggingItem`, `NSDraggingSession`, `NSFilePromiseProvider`, and `NSFilePromiseReceiver` in `objc2-app-kit`. The dependency graph and `platform/macos/Cargo.lock` stayed the same. The spike left `desktop/Cargo.lock` alone, with the integration owner to check whether it needed to be regenerated.

## 3. Status by capability

| Capability | Implementation | Test status |
|---|---|---|
| K-LAPORAN JSON and exit codes, atomic write, `names_match`, `verify_delivery` (file exists, contents match, and it is under a subfolder of the root), `source_intact`, `quartz_to_norm` (≤1 px error), `cocoa_to_quartz`, `motion_steps`, `judge_cancel` (held left button and recorded Escape, with the worker timestamp also used for injected Escape), and mode-specific `judge_trial` | Implemented and unit tested | Passed `drag::tests` and example tests without special permissions. Synthetic inputs establish the pure logic. GUI behavior, physical Escape, and AppKit callbacks are outside that evidence. |
| Probe parser for `--timeout`, `--watchdog`, and `--name-prefix`, including rejecting `abort-mid` when `--timeout` is less than `--watchdog` plus 10 s | Implemented | Passed `drag_probe` example tests without special permissions. |
| Read a unique named pasteboard for `public.file-url`, leave `changeCount` unchanged on read, and report no files for an empty pasteboard | Implemented | Passed with a test-created named pasteboard. |
| Step 1 reads `NSPasteboardNameDrag` during a Finder drag, without disrupting it | `read` compiles | Awaiting H-4 |
| Step 2 delivers a file promise from the helper window to a Finder subfolder | `promise` compiles | Awaiting H-4 |
| Step 3 starts, moves, and drops a drag entirely through the WS-20 injector, first into its own drop zone, then into Finder | `inject` compiles (`inject-finder` is the script label for Finder) | Awaiting H-1a, H-1b, and H-4 |
| Physical Escape cancels | `cancel` compiles | Awaiting H-4 |
| Injected Escape cancels | `inject-cancel` compiles | Awaiting H-1a, H-1b, and H-4 |
| The injector stops mid-gesture and the watchdog releases the button | `abort-mid` compiles | Awaiting H-1a, H-1b, and H-4 |
| The source stays unmodified, in place, and undeleted | `source_intact` is tested. Its use during a live drag is unverified. | Verifier passed. Live behavior awaits H-4. |
| Product drag port | `Drag::new()` remains `Unsupported` and `skeleton_is_unsupported` still applies | Not implemented |

Opus ran the following checks through `jalankan-aman.sh` on macOS 27.3 without special permissions.

- `cargo build --locked --manifest-path platform/macos/Cargo.toml --example drag_probe` passed.
- `cargo test --locked --manifest-path platform/macos/Cargo.toml --lib drag -- --test-threads=1` passed 15 tests initially, 12 in `drag::tests` and 3 input tests with “drag” in the name. The first fix round added `judge_cancel` and per-mode `judge_trial` coverage. After that round, `--lib drag` passed 15 and `--example drag_probe` passed 14, including eight `judge_trial_*` tests, a simulated signal path, and signal masking. Mutation testing on a copy caught 13 of 13 mutations (WS-75 report). The named pasteboard test logged `sandbox_extension_consume failed: 1 (Operation not permitted)` on stderr and passed.
- The initial `cargo test --locked ... --example drag_probe` passed four parser tests (Opus). The full `--lib` run passed 141 of 141 (Sonnet-A). Clippy with `-D warnings` and `cargo fmt --check` passed. The manifest and lock file had no further changes after the first fix round.
- This evidence covers pure logic and reading test data from a named pasteboard. Actual drag behavior still awaits H-4.

## 4. Probe design

The executable is [drag_probe.rs](../platform/macos/examples/drag_probe.rs). [drag.rs](../platform/macos/src/drag.rs) contains `DragSourceView`, `DropZoneView`, `Report`, and the pure helpers. [drag_probe_h4.sh](../platform/macos/examples/drag_probe_h4.sh) runs the manual sequence.

### CLI

```
drag_probe [--self-test] <mode> [--trials N=10] [--report f] [--timeout s] [--expect a,b]
           [--dest-root d] [--drop self|cursor|x,y] [--watchdog s=3] [--workdir d]
           [--name-prefix p] | --help
```

Use 1–100 trials, a timeout of 1–600 seconds, and a watchdog of 0.5–30 seconds. The default timeout is 60 seconds for manual modes and 20 for `inject` and `inject-cancel`. The default report is `<workdir>/<mode>.json`. `--name-prefix` overrides the mode name in action names. For `abort-mid`, an explicit timeout must be at least watchdog + 10 seconds or parsing exits with 2. With no explicit timeout, use max(20, watchdog + 20) seconds (23 seconds at watchdog 3, or 50 at watchdog 30).

| Mode | Plan step | Trial and passing criteria |
|---|---|---|
| `read` | 1 | Drag files from Finder with the left button held. Pass if the drag pasteboard's `changeCount` changes while `NSEvent.pressedMouseButtons` shows the button down, the probe reads the file URLs, they match `--expect` if supplied, and each is on disk. On timeout, the report includes the final pasteboard types. |
| `promise` | 2 | Drag the blue window to a Finder folder. Pass if the session ends with a nonzero operation, the promise is written, its contents match, the source remains intact, and the file is in a subfolder of `--dest-root` if specified. |
| `inject` | 3 | The worker uses WS-20 `inject::Sink` to `MoveTo` the source center, send `Down(Button 1)`, move ≤10 px every 12 ms toward the destination, oscillate by 1 px eight times, and send `Up`. The default `--drop self` uses the green in-process drop zone, where `NSFilePromiseReceiver` writes under `tNN/dest/sub-pilihan`. For Finder, `--drop cursor` captures the point after an eight-second countdown. `--drop x,y` takes Quartz coordinates. Pass if the `promise` criteria, delivery without drop-zone error, and no stuck button are all satisfied. |
| `cancel` | 5 | Drag manually, hold the left button while pressing Escape, let cancellation and slide-back finish, then release. Pass requires the Escape criteria below, operation 0, no promise requested or written, and an intact source. |
| `inject-cancel` | 5 | Move to the midpoint as in `inject`, still within the source window, and wait for the session to start. Inject Escape (HID 0x29) for 120 ms. Keep the button down until the session ends (up to 1.5 s) plus 300 ms, then release. Check the worker timestamp and the same held-button criteria below. |
| `abort-mid` | 5 | Move to the midpoint, wait for the session, and pause the injector for `--watchdog` seconds with no events. Then call `release_all`. Pass if the session ends without file delivery or a stuck button. The report records whether the session ended during the hold and the `moved` count. |

**Escape checks.** `SourceLog` samples `NSEvent.pressedMouseButtons` and Escape state inside `draggingSession:endedAtPoint:operation:`, in addition to the 20 ms timer sample. The ordering of the callback and the slide-back animation is unverified. The check relies on AppKit calling back before mouse-up. If AppKit delays until mouse-up, apply the inconclusive rule in section 7.8.

- In manual `cancel`, the left button must still be held during the callback, and Escape must appear in a 20 ms sample no later than session end or in the callback's key state. The operation must be 0, no promise may be written, and the source must remain intact. If the button was already released, the trial fails even when the operation is 0.
- In `inject-cancel`, the timestamp taken immediately before Escape Down must be at or before session end. The button must still be held in the callback, the operation must be 0, no promise may be written, and the source must remain intact. Both modes call `drag::judge_cancel(esc, esc_at_end, buttons_at_end, ended)`. The button-release timestamp is no longer an input to this decision.
- The report includes state such as `buttons_at_end=Some(1), escape_at_end=Some(true), escape_sampled=before or at session end`.
- The pure `judge_trial` checks the operation, written files, `verify_delivery`, source integrity, held buttons, and gesture errors. Tests cover each mode with synthetic input. They do not verify how GUI callbacks arrive.
- A 20 ms sample can miss a very short Escape tap. Sampling in the callback partly compensates. Hold Escape for about 0.5 s in the manual trial. It is unverified whether `CGEventSourceKeyState` reflects injected HID Escape (the injected test uses the worker timestamp) or whether the callback's `pressedMouseButtons` reflects actual button state in all macOS versions.

**Coordinates.** Cocoa-to-Quartz conversion uses the height of the primary display (`NSScreen.screens[0]`). The key window's `mainScreen` may have a different origin.

**Interrupted gestures.** If timeout, an error, or a panic caught with `catch_unwind` stops `inject` before the destination, the injector cancels with Escape or returns to the source window before releasing. This prevents a promise from landing on the desktop or in another window, and the trial fails. On SIGTERM, SIGINT, or SIGHUP, the signal thread instead calls `release_all` at the current location with no Escape, rejects further injection after `SHUTDOWN`, and exits immediately. The source can no longer write the promise once the process exits. These paths are documented from the code.

`inject-finder` is the H-4 script's name for `inject --name-prefix inject-finder --drop cursor --dest-root <folder>`. The report is `inject-finder.json` and its `mode` is `inject`. Its actions are `inject-finder-NN`. The `--drop self` run uses `inject-NN`.

### K-LAPORAN report

The probe writes `{"version":1,"mode":"<mode>","actions":[{"name","status","detail"}]}` to `<file>.tmp` and renames it atomically. Trial names are `<prefix>-NN`, starting at 01, where the prefix is the mode or `--name-prefix`. Injection preflight runs before opening a window. A false `can_post()`, failed `Sink::arm`, or lack of a monitor is reported in `preflight`. Missing permission yields `skip`, or `fail` when `TETITUTS_REQUIRE_TCC=1` (always set by H-4). An unsuccessful preflight runs no trials. If a button remains held at the end, the probe emits a failing `release-final` action.

| Probe exit code | Meaning |
|---|---|
| 0 | All actions pass |
| 1 | A failing action |
| 2 | Invalid arguments or prerequisites |
| 3 | Report could not be written |
| 4 | Inconclusive, with skips or no actions |

### Calculating 9 out of 10

The probe reports individual trials. The H-4 script verifies a complete, unique sequence for `--trials` and counts passes among trial actions. The threshold is ceil(0.9 × N), with zero skips, for `read`, `promise`, `inject`, and `inject-finder`. At N=10, that means 9. Every `cancel` or `inject-cancel` trial must pass. `abort-mid` is informational and otherwise does not affect the exit code. A failing `release-final` fails the summary in **every** mode. Any `preflight` action keeps that mode from passing.

### Injector button cleanup

- The gesture worker calls `release_all` on success, error, caught panic, or timeout.
- `install_panic_hook` attempts cleanup even if the `Sink` mutex is poisoned. If another thread owns the lock, it retries `try_lock` every 1 ms up to 50 times. The lock is normally held for one event. There is no atomic fallback when the panicking thread itself holds the lock inside dispatch. The worker can still clean up through `catch_unwind` and `release_all`. Cleanup is not guaranteed on every thread, for example on an abort inside an Objective-C callback block.
- A dedicated thread handles SIGTERM, SIGINT, and SIGHUP, which other threads block. It stops the worker, releases all buttons, and exits. `NSApplicationWillTerminateNotification` also calls `release_all`. SIGKILL cannot be handled.
- Trial timeout sets the stop flag. The worker then stops and releases the button. `finish` verifies that `cleanup_pending()` is clear and records a failing `release-final` otherwise.
- The injection modes `inject`, `inject-cancel`, and `abort-mid` wait before each trial while `pressed_left` is true. Holding it for over 15 seconds fails that trial. A held button after the trial also fails it. The manual modes `read`, `promise`, and `cancel` skip this check. The check applies per trial.
- A 20 ms timer in `NSRunLoopCommonModes` advances the state machine during drag sessions.

### Known limitation when the button stays held

If SIGKILL, including `pkill -9` or `kill -9`, ends the probe while an injected button is held, macOS can retain that logical state until a manual click. The source code releases buttons on SIGTERM, SIGINT, SIGHUP, or application Quit, pending GUI verification. Recover with one physical left click. If the probe is still running, issue `pkill -f "$HOME/Applications/Tetituts-dev/Tetituts.app/Contents/MacOS/tetituts-desktop"` from another terminal without `-9` (adjust for `TETITUTS_DEV_HOME`), and click once if needed. A product implementation needs button cleanup that survives a session crash (WS-20 `finish_cleanup` and the lease).

## 5. Technical limits and risks

These observations come from AppKit documentation and headers or reading the source. The GUI probe had not run.

1. AppKit's `beginDraggingSessionWithItems:event:source:` requires a mouse `NSEvent` from event handling. Step 3 depends on injected events reaching the source window's `mouseDragged:` with the window under the pointer, `acceptsFirstMouse` true, and a floating level. The probe avoids a synthetic NSEvent because a session without actual button state is expected to cancel immediately.
2. The window server tracks button state. HID-level CGEvents (tap 0) are expected to update it, but a destination such as Finder may require more movement. The probe supplies 1 px motion and a pause before `Up`. Whether the delta fields `kCGMouseEventDeltaX/Y` and `*MouseDragged` event type suffice is unknown.
3. It is unclear whether macOS 15+ background pasteboard privacy affects the drag pasteboard. The probe does not call `accessBehavior`, which is available only on newer macOS.
4. Finder may rename a file promise on conflict (for example `name 2.txt`). `verify_delivery` checks contents and subfolder placement. The code provides a private `operationQueueForFilePromiseProvider`, but whether callbacks occur off the main thread is unverified. The log uses a mutex.
5. `endedAtPoint:operation:` with operation 0 means cancellation or no drop. The callback button and Escape state and the timestamps distinguish an Escape from release over an invalid destination (`judge_cancel`, `judge_trial`). Injected Escape is sent at the midpoint inside the source window.
6. `--drop cursor` samples once. Keep the Finder window in place for all ten trials. `inject` rejects a drop point inside the source window.
7. The probe posts events and reads the global mouse and pasteboard without installing a capture tap. Accessibility/Post Event should be sufficient for injection, but H-1b still grants Input Monitoring as planned. Global `pressedMouseButtons` requires no permission.
8. SIGKILL can leave the button stuck as described in section 4.

## 6. Proposed drag port

Submit this proposal through the contract change procedure before WS-76 only if the decision is to proceed. The contract maintainer chooses the final interface at the G-4/G-5 boundary. This sketch follows `src/ports.rs` and uses a `Send` trait, `io::Result`, common error conventions, and static capabilities for `Hello.caps`. It is behind `experimental.drag_native`, disabled by default in `src/engine/api.rs`.

Reuse `Caps::DRAG_SOURCE`, `Caps::DRAG_TARGET` (`src/proto.rs`), `Purpose::Drag`, `Message::DragBegin { offer }`, `Message::DragEnd { offer, dropped }` (K-2), and `Experimental.drag_native`. The additions are the adapter trait and an `Adapters` field.

```rust
/// Proposed native drag port. Add `Adapters.drag: Option<Box<dyn DragBackend>>`.
/// `None` means native drag is unavailable. Existing fields are unchanged.
pub trait DragBackend: Send {
    /// Static capabilities for `Hello.caps`. DRAG_SOURCE can read a local drag
    /// payload and DRAG_TARGET can start a native drag. Set at initialization.
    fn caps(&self) -> DragCaps;

    /// Source: observe a local drag. As a file drag crosses an edge, send
    /// `DragEvent::Begin` with the files without disrupting the drag.
    /// Emit `DragEvent::End` at the end of the gesture.
    fn watch(&mut self, events: SyncSender<DragEvent>) -> io::Result<()>;

    /// Target: start a native drag with synthesized events in one gesture
    /// while the source's physical button stays held. Items are file promises.
    fn begin(&mut self, gesture: u64, items: &[PromiseItem]) -> io::Result<()>;

    /// Target: the OS provides a path in `DragEvent::PromiseDest`, at which
    /// point the engine starts the transfer and reports the result here.
    /// The adapter holds the OS promise write open until this call.
    fn finish_promise(&mut self, promise: PromiseId, result: io::Result<()>) -> io::Result<()>;

    /// Handle Escape, mid-gesture release, disconnect, or permission revocation.
    /// Idempotently release drag and button state and leave no partial files.
    fn cancel(&mut self, gesture: u64, why: CancelReason) -> io::Result<()>;
}

pub struct DragCaps { pub source: bool, pub target: bool }
pub struct PromiseItem { pub id: PromiseId, pub name: String, pub size: u64 }
pub struct PromiseId(pub u32);

pub enum DragEvent {
    /// Source: a gesture crossed the edge and the file data was read.
    Begin { gesture: u64, paths: Vec<PathBuf> },
    /// Source or target: the gesture ended. `dropped` indicates a valid drop.
    End { gesture: u64, dropped: bool },
    /// Target: the OS requests a promise at `dest` in the selected subfolder.
    PromiseDest { gesture: u64, promise: PromiseId, dest: PathBuf },
    /// The OS canceled the gesture, for example after a physical Escape at the target.
    Cancelled { gesture: u64, why: CancelReason },
}

pub enum CancelReason { Escape, ReleasedOutside, Disconnected, PermissionRevoked, Superseded }
```

- `DragEvent::Begin` corresponds to the drag pasteboard reader in step 1. `begin`, `PromiseDest`, and `finish_promise` correspond to `NSFilePromiseProvider` and `writePromiseToURL` in step 2. The spike copies a local file. The product would await verified transfer. `End` and `Cancelled` map to `endedAtPoint:operation:`. `cancel` maps to button release and Escape.
- GF-DRAG.7 requires one gesture, one target, and one approval. `gesture` binds `DragBegin` to `DragEnd` and prevents duplicate transfers. The engine owns the permission and binding checks.
- On Mac, the spike sets a private `operationQueueForFilePromiseProvider` (section 5.4, GUI validation pending). `finish_promise` must be safe to call from another thread.
- Sanitize `PromiseItem.name` from a remote peer before sending it to the OS. Accept one basename, reject `/`, `\\`, `..`, `.`, NUL, empty names, and control characters, and apply a length limit such as 255 UTF-8 bytes. Before writing to `PromiseDest.dest`, verify that it is inside the selected destination using `verify_delivery`'s canonicalization and `strip_prefix` pattern.
- Use `Unsupported` without a backend, `PermissionDenied` for posting or Accessibility permissions, and the standard `InvalidInput` and `Other` categories.
- WS-76 covers the held-input exception in the router and the `DragBegin`/`DragEnd` flow in `engine/sharing.rs`.

## 7. H-4 manual procedure

Run from the repository root in Terminal. Keep hands off the mouse and trackpad during injection modes.

### 7.1 H-1a signing identity

Follow the [packaging guide](../desktop/packaging/README.md).

```sh
desktop/packaging/create-dev-identity.sh --dry-run   # Review the operations first
desktop/packaging/create-dev-identity.sh             # Enter your Mac login password and approve trust. Choose Always Allow in Keychain.
desktop/packaging/create-dev-identity.sh --check && echo ready
security find-identity -v -p codesigning             # Expect "Tetituts Local Dev"
```

### 7.2 H-1b signed bundle and permissions

macOS associates permissions with the `local.tetituts.desktop` bundle ID and signing identity. A later probe with the same identity inherits the permission grants.

- Run the H-4 script in section 7.3. It installs the probe and pauses for you to grant permissions before pressing Enter.
- To set permissions first, follow the packaging guide after WS-01 provides the self-test binary.

  ```sh
  sh desktop/packaging/install-dev.sh platform/macos/target/debug/tetituts-selftest \
    --identity "Tetituts Local Dev" --replace
  open -n -W ~/Applications/Tetituts-dev/Tetituts.app --args request
  ```

Under **System Settings → Privacy & Security**, enable `~/Applications/Tetituts-dev/Tetituts.app` in **Accessibility** and **Input Monitoring**. Use the **+** button to add the bundle if it is missing. On the first signed launch, choose **Always Allow** if Keychain asks. The probe needs neither Local Network nor Bluetooth. The injection code uses Accessibility (Post Event), and reports a failing `preflight` action without it.

### 7.3 Run the script

```sh
platform/macos/examples/drag_probe_h4.sh [--replace] [--identity <name>] [--trials N]
                                         [--modes a,b,...] [--out <folder>] [--skip-build]
```

- If `~/Applications/Tetituts-dev/Tetituts.app` exists, the script requires `--replace`. Even with that option it refuses to replace a running app. It uses `ditto` to back up the previous bundle under `<dev-home>/backup/Tetituts.app.<timestamp>` and prints the restore command.
- `--modes` defaults to `read,promise,inject,inject-finder,cancel,inject-cancel,abort-mid`. Supply an ordered subset to narrow the run. `--trials` defaults to 10 and accepts 1–100. `--out` defaults to `$HOME/tetituts-drag-h4-<timestamp>`.
- The script checks the identity with `create-dev-identity.sh --name <name> --check`. If it fails, finish H-1a. It builds with `cargo build --locked --manifest-path platform/macos/Cargo.toml --example drag_probe` unless `--skip-build` applies, backs up the bundle if needed, and calls `install-dev.sh platform/macos/target/debug/examples/drag_probe --identity <name> [--replace]`. It then pauses for permissions. Each run uses `open -n -W --env TETITUTS_REQUIRE_TCC=1 Tetituts.app --args <mode> --trials N --report <out>/<name>.json --workdir <out>/work-<name> ...`.

### 7.4 Operator actions for ten trials per mode

| Mode and report | Operator action |
|---|---|
| `read` (`read.json`) | In Finder, open `<out>/read-files` (a.txt, b.txt, c.txt) and `<out>/dest-root`. Select the three files for each trial, hold Option and the left mouse button to copy, drag to that trial's prepared subfolder (`dest-root/read-01`, `read-02`, and so on), and release the mouse button before Option. Separate folders prevent Finder's replace-file dialog. The script supplies `--expect a.txt,b.txt,c.txt`. After ten trials, confirm whether every Finder drag copied the files normally. The answer goes in `<out>/manual.txt`. |
| `promise` (`promise.json`) | In each trial, drag the blue window to `sub-a` or `sub-b` inside `<out>/dest-promise`. This keeps the results separate from the injected trials. |
| `inject` (`inject.json`) | Keep the mouse still. The injector presses, drags to the green zone (`--drop self`), and releases. |
| `inject-finder` (`inject-finder.json`) | Position Finder on the right with `sub-a` visible in `<out>/dest-inject-finder`. After Enter, use the eight-second countdown to place the cursor over `sub-a`. Keep Finder in place for all ten trials. The script runs `inject --name-prefix inject-finder --drop cursor --dest-root <out>/dest-inject-finder`, producing `inject-finder-NN` actions. |
| `cancel` (`cancel.json`) | Drag the blue window, hold left-click, and press Escape for roughly 0.5 s while still holding left-click. Wait for slide-back to finish before releasing. Passing requires Escape to be recorded while the button is still down at session end, with no delivered file. Releasing early fails. After the trials, confirm whether the icon slid back before releasing the button. The script records the answer under `cancel: batal sebelum lepas = y\|N`. |
| `inject-cancel` (`inject-cancel.json`) | Keep hands off the mouse and keyboard and watch the drag icon. The injector sends Escape and holds the button until the session ends. Confirm whether slide-back began immediately after Escape and before the injector released the button (about 1.8 s later). The script records the answer under `inject-cancel: batal sebelum lepas = y\|N`. |
| `abort-mid` (`abort-mid.json`) | Keep the mouse still. The injector holds the button without events for `--watchdog 3`. The default timeout is 23 s, and the watchdog releases the button. |

### 7.5 Reports and calculation

Each mode writes `<out>/<name>.json` and logs each trial to stderr. The summary prints pass, fail, skip, the threshold, and whether the mode met it. The script returns 0 if all required thresholds are met, 1 otherwise, or 2 for invalid arguments or prerequisites. Action names are `<mode>-NN`, including `inject-finder-NN` for `inject-finder.json`.

Use a new or empty output folder. The script keeps previous reports intact. The [report checker](../platform/macos/examples/drag_probe_report.py) checks the format, mode, trial names and statuses before scoring the selected modes. A skipped trial, a preflight action, or a failed final button release prevents a successful run. The `read` step requires both a positive manual answer and matching contents in the source folder and every trial folder.

The script records manual answers in `manual.txt` as `<key> = y|N`. It accepts y, ya, or yes regardless of case. An empty answer or Ctrl-D counts as N. Review the source files, destination paths, and any failures against the [decision rules](#78-decision-rules) before recording a result. A successful subset cannot establish a pass for the whole procedure.

### 7.6 Restore the bundle and release the mouse button

- Restore the original bundle with the command printed for `--replace`: `sh desktop/packaging/install-dev.sh "<dev-home>/backup/Tetituts.app.<timestamp>" --replace`. If there was no previous bundle, the probe can remain installed. The packaging guide describes removing the development bundle with `rm -rf ~/Applications/Tetituts-dev`.
- On Ctrl-C, the script prints `pkill -f "<app>/Contents/MacOS/tetituts-desktop"`. Use SIGTERM and avoid `-9` so the cleanup can run. Click once manually if needed. The probe's source also handles SIGINT, SIGHUP, and application Quit.
- A button stuck after SIGKILL can be cleared with one physical left click.
- To revoke privacy permissions, use `tccutil reset Accessibility local.tetituts.desktop` and repeat for `ListenEvent` and `PostEvent` as described in the packaging guide.

### 7.7 H-4 results sheet

Enter `P` for pass or `F` for fail and record the total. macOS version, build, and Finder version: ______.

| Step and mode | 1 | 2 | 3 | 4 | 5 | 6 | 7 | 8 | 9 | 10 | Passes | Threshold | Passed? |
|---|---|---|---|---|---|---|---|---|---|---|---|---|---|
| 1 `read` | | | | | | | | | | | /10 | ≥9 | |
| 2 `promise` (Finder subfolder) | | | | | | | | | | | /10 | ≥9 | |
| 3 `inject` (drop zone) | | | | | | | | | | | /10 | ≥9 | |
| 3b `inject-finder` (Finder, `inject-finder-NN`) | | | | | | | | | | | /10 | ≥9 | |
| 5a `cancel` (physical Escape) | | | | | | | | | | | /10 | 10 | |
| 5b `inject-cancel` (injected Escape) | | | | | | | | | | | /10 | 10 | |
| 5c `abort-mid` | | | | | | | | | | | /10 | Informational | |
| Finder drag remained normal (manual `read` confirmation) | y / n | | | | | | | | | | | y | |
| Wrong destination, partial file, or stuck button | | | | | | | | | | | Count | 0 | |

### 7.8 Decision rules

- **Proceed.** Mark L-18 passed only if all five section 8 criteria and the results-sheet thresholds are met, with no wrong-location files or stuck buttons. WS-76 may open once the port is approved.
- **Stop.** Mark L-18 failed with evidence when a conclusive trial fails a criterion or proves an OS limitation. The effects are listed in section 1.
- **Inconclusive because of callback timing.** If every trial in one cancellation mode fails because the left button was already released when the session ended, use the manual answer for that **same** mode. A `y` for `cancel: batal sebelum lepas` supports physical Escape only. A `y` for `inject-cancel: batal sebelum lepas` means slide-back started immediately after injected Escape, before injector release. A failing injected Escape could otherwise produce the same report when the injector releases the button. Without a `y` for that mode, count uniform failures as failures. With such a `y`, mark the callback evidence inconclusive and evaluate criterion 4 from that manual answer together with operation 0, no written file, and an intact source on every trial. Record the reasoning in the results sheet. The summary flags the case per mode.
- **Other inconclusive runs.** A preflight, skip, or partial H-4 leaves L-18 pending and the decision at stop by default.
- Before changing the decision, add the results sheet, macOS version, and any observed limitations to this document.

## 8. Acceptance criteria and probe mapping

| # | WS-75 acceptance criterion | Mode or action | Threshold |
|---|---|---|---|
| 1 | File list read in at least 9 of 10 trials | `read`, `read-01` through `read-10` | ≥9 pass |
| 2 | Native drag delivers a file to the chosen subfolder | `promise-NN` and `inject-finder-NN` with `--dest-root` | ≥9 pass. `verify_delivery` checks subfolder and contents. |
| 3 | The fully injected step 3 gesture succeeds at least 9 of 10 times | `inject-NN` for the drop zone and `inject-finder-NN` for Finder | ≥9 pass |
| 4 | Escape cancels with no remnants | Physical `cancel` and `inject-cancel-NN`. `abort-mid` records what happens when the injector stops. | Every cancellation trial passes `judge_trial` and `judge_cancel`. Manual Escape requires a held button in the callback, recorded Escape, and operation 0. Injected Escape also requires the worker timestamp ordering. `abort-mid` is informational. |
| 5 | Source files remain intact | `source_intact` in each trial and mode | All trials |

## 9. Review findings and fixes

Sonnet-A made the first fixes and Opus verified the unit tests. GUI execution remains pending.

1. **Escape evidence.** Operation 0 without a promise could also be caused by releasing over the source window. Round 1 used timestamp ordering, which still depended on when AppKit notified the probe. Round 2 moved the button and Escape check into the callback and the per-trial verdict into unit-tested `judge_trial`. Manual cancellation passes only if the button is still held and Escape is recorded. GUI ordering and the effect of injected Escape on `CGEventSourceKeyState` remain unverified (section 4).
2. **Watchdog versus timeout in `abort-mid`.** The parser now rejects a timeout below watchdog + 10 s. The default is max(20, watchdog + 20) seconds.
3. **Waiting for button release before an injection.** The existing per-trial guard applies only in injection modes and fails the trial after 15 seconds. The behavior is documented in section 4.
4. **`inject-finder` action names.** The H-4 label uses `--name-prefix inject-finder` and reports `inject-finder-NN`. The probe mode and JSON `mode` are still `inject`. Probe help documents `--name-prefix`.
5. **Build invocation.** The manual `drag_probe_h4.sh` uses the locked dependency graph, honors `CARGO_TARGET_DIR` and checks the expected binary before installation.
6. **Round 1 review fixes (Sonnet-C/D, reviewed by Opus).** The fixes added callback-state cancellation, pure per-mode `judge_trial` tests, handling for SIGTERM/SIGINT/SIGHUP and Quit, panic cleanup with a poisoned or busy mutex, primary-display coordinates, a failing summary for `release-final` in any mode, cancellation before release after gesture timeout or error (the signal path differs), the qualified claim about the private queue and required filename sanitization, and distinct `read` trial subfolders. Native behavior still awaits H-1a, H-1b, and H-4 as applicable. The decision stays at stop by default.
7. **Round 2 review (Opus).** The record now states that signals release the button without Escape. A test pinned the trial root used by `verify_delivery` for `inject --drop self`. The review documented the unverified assumption that AppKit calls back before mouse-up, added section 7.8's inconclusive rule, and added the manual slide-back question. These fixes were unit tested.
8. **Round 3 review (Opus).** `judge_trial_delivery_must_be_in_subfolder_of_root` uses different configured and per-trial roots to check three cases. `inject --drop self` uses the trial root. Other `inject` runs use `--dest-root`. `promise` also uses `--dest-root`, even though the default drop option sets `drop_self=true`. Other modes do not reach this branch with a written file. Each cancellation mode now has a separate manual answer. The script normalizes y/N and continues on Ctrl-D. Section 4 records that a caught panic can trigger Escape before release. The evidence remains unit tests only and the decision stays at stop by default.

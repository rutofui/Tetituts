# Physical release gates (DS-F)

The GF gates require tests across physical devices. Each gate has a runbook. All gates are pending until the required devices are available, and they currently establish no claim of support for any OS, role, feature, or route. [Capability matrix](../matriks-kemampuan.md)

## Index

| Gate | Runbook | Scope | Minimum equipment |
|---|---|---|---|
| GF-MAC2 | [GF-MAC2.md](GF-MAC2.md) | Mac ↔ Mac control, screen edges, pointer movement across the full chain, clipboard, files, Broadcast to a subset, sleep, lock, multiple monitors, and mixed Retina configurations | 2 Macs, a third device running any OS for Broadcast to a subset, and a second display for the multi-monitor test |
| GF-POINTER | [GF-POINTER.md](GF-POINTER.md) | Shared pointer, both directions, mixed DPI, full and partial mesh, return and release | Mac and Windows x64, plus a third eligible Mac or Windows device for mesh tests |
| GF-WIN | [GF-WIN.md](GF-WIN.md) | Windows as controller and target, capture, SendInput, mixed DPI, UIPI, clipboard text and files, and file reception | 1 Windows PC, a companion device, and a third device for Broadcast to a subset |
| GF-X11 | [GF-X11.md](GF-X11.md) | Linux X11 in both roles, including clipboard text and files | 1 Linux PC running X11, a companion device, and a third device for Broadcast to a subset |
| GF-WL | [GF-WL.md](GF-WL.md) | Test Linux Wayland on GNOME and KDE separately in both roles, with clipboard support according to each compositor's capabilities | 1 Linux PC with both sessions, a companion device, and a third device for Broadcast to a subset |
| GF-LAN | [GF-LAN.md](GF-LAN.md) | mDNS on a physical LAN with multicast allowed and blocked, cable disconnect, and multiple targets `X-MULTI-3` (GF-LAN.9) | 2 devices on the same segment. GF-LAN.9 requires 4 devices (1 controller and 3 targets) |
| GF-TS | [GF-TS.md](GF-TS.md) | Tailscale across two networks, including MagicDNS, tailnet IPs, direct and relay connections, blocked ports, and slow-route lease settings. [Tailscale guide](../../desktop/TAILSCALE.md) | 2 devices on the tailnet |
| GF-BLE | [GF-BLE.md](GF-BLE.md) | Bluetooth without IP, including pairing, input, text, and files up to the limit, plus mixed BLE and IP | 2 devices with BLE adapters |
| GF-DRAG | [GF-DRAG.md](GF-DRAG.md) | Native drag and drop in each direction. Q-10 lists the directions required for release | Device pair for each relevant combination of operating systems |
| GF-PERF | [GF-PERF.md](GF-PERF.md) | p95 ≤ 20 ms on wired LAN, ≤ 40 ms during a 1 GiB transfer, release in ≤ 2 seconds when a cable is disconnected or packets are dropped (both directions and one direction), input latency on slow routes carrying large messages, and Wi-Fi and Tailscale direct latency (GF-PERF.6) | 2 devices and wired LAN. GF-PERF.6 also requires Wi-Fi and a tailnet |
| GF-KEY | [GF-KEY.md](GF-KEY.md) | Keyboard input follows the target layout, including IME, dead keys, and AltGr. Record supported limits | Device pair with different keyboard layouts |
| GF-DIST | [GF-DIST.md](GF-DIST.md) | Signed Windows installer, macOS Developer ID signing and notarization, Linux packages, preservation of pairing after upgrade, and distribution builds with test hooks disabled | Signing credentials and a clean machine |

The first step of each OS runbook is to build and launch the desktop app on the target device, then confirm that the app selected the native adapter.

## Runbook template

Every `docs/gerbang/GF-XXX.md` uses this outline.

```md
# GF-XXX: <title>

Gate status: Pending. This gate requires physical devices. Local evidence alone cannot advance a matrix cell.

## Objective
## Devices and prerequisites      (minimum hardware, OS versions, network, account, any H steps, build)
## Step 0. Build and launch       (build on the target device, launch, and explain how to verify the native adapter)
## Test steps                     (GF-XXX.1, GF-XXX.2, and so on; action and expected outcome for each step)
## Measurements to record         (name, unit or format, and step)
## Pass criteria                  (measurable outcomes; a skipped test cannot pass)
## Matrix cells covered           (grid patterns and Table B IDs; see docs/matriks-kemampuan.md)
## If a test fails                (record failure; keep the gate status at pending-validation with evidence "GF failed <date>"; no partial claims)
## Results sheet                  (date, commit, each device's OS and version, route, results by step, evidence and logs)
```

## Status values

Record one of these statuses for each gate item on the results sheet.

| Status | Meaning |
|---|---|
| `passed` | The listed command or scenario produced supporting evidence. |
| `failed` | The result did not meet the criteria. |
| `blocked-on-manual-step (H-n)` | The required manual step H-n is pending. |
| `deferred (Q-n)` | The user chose to defer the item. |
| `not-implemented` | The code is missing or the test run is pending. |

The matrix has two status columns. WS-80 records evidence for **Code status**, which accepts `verified-locally`, `app-compiled`, `adapter-compiled`, `not-compiled`, or `not-implemented`. The test operator records **Gate status**, which accepts `pending-validation` or `validation-passed <ID> <YYYY-MM-DD>`. The corresponding fields in `desktop/support-matrix.json` are `code_status` and `gate_status`. [Status column formats](../matriks-kemampuan.md#status-column-formats)

## Rules for support claims

- Claim support for an OS, role, feature, or route only after its gate passes.
- A single Mac, automated tests, and compilation checks provide local evidence. Physical gates require separate test runs.
- A test that skips itself (`skip` or unavailable hardware) cannot pass.
- Mark a failed step `failed` for all affected items and record no partial claims.
- A grid cell can pass only when both the functional gate (by OS, with GF-DRAG for `drag_native`) and the route gate (`lan` → GF-LAN, `tailscale` → GF-TS, `ble` → GF-BLE) pass. The capability matrix includes the full criteria for Broadcast to a subset, the two Wayland compositors, and how to combine `drag_native` results. [Rule 3 in the capability matrix](../matriks-kemampuan.md#rules)
- Record compositor, OS, file manager, IME, and UIPI limitations as `failed` with a note beginning `limit:`. Record them in the Evidence column and keep the row at `pending-validation`. Classify a limitation as P1 only if it leaves the application in a bad state. [Rule 4 in the capability matrix](../matriks-kemampuan.md#rules)
- Each step cited under “Matrix cells covered” must have a measurable criterion under “Pass criteria.” All cited steps must pass for the cell to advance.

## Measuring release timing (AP)

Use the same rules as GF-PERF.4 when checking that all session keys and buttons are released within 2 seconds and that the controller returns to local input within 2 seconds.

1. Use the trigger action as the **reference point**. Triggers include the emergency shortcut, **Take back control**, `kill`, disconnecting the Ethernet cable, disabling Wi-Fi or Bluetooth, locking the screen, sleep, a DROP rule, or freezing the process. The last exchange that could renew the lease is invisible in builds without `dev-hooks`. Use the margins in step 4 to account for that uncertainty.
2. For builds without `dev-hooks`, record the trigger, a raw input viewer on the target, and the mode indicator on the controller. Use a single camera recording of both screens or record both screens separately with the same visible clock. Require at least 30 fps, preferably 60 fps. Record the raw input viewer used. Suitable viewers include a local HTML page that timestamps `keydown`, `keyup`, `mousedown`, and `mouseup` on any OS, `xev` on X11, `wev` on Wayland, or Keyboard Viewer on macOS for keys only.
3. The measured interval starts at the frame containing the trigger and ends at the frame showing `keyup` or `mouseup` for every held key and button. To time the return to local control, end at the frame where the controller's local app receives local input again.
4. Each trial passes if the measured interval plus the gate margin is ≤ 2 seconds. Add 200 ms for LAN or direct Tailscale and 400 ms for Tailscale relays or Bluetooth. Record raw and adjusted times separately. These margins follow the route defaults in `src/proto.rs`. The engine caps the default heartbeat at 200 ms. Both Tailscale paths and Bluetooth use a 1500 ms target lease and a 1100 ms controller timeout when waiting for a challenge.
5. Lease logging (`TETITUTS_LATENCY_LOG`, K-9) requires `dev-hooks`. Only GF-PERF, GF-TS.7, and GF-BLE.9 use it.

## Directional pairs

The “Compatibility” section of the building plan covers nine directional pairs and all Linux backends. Use the GF-MAC2, GF-WIN, GF-X11, and GF-WL results sheets. Companion P can run any OS, including the same OS as the controller, to cover all pairs. A pair passes when its runbook verifies input capture on the controller and input injection on the target in that direction. For Linux, record results separately for X11, GNOME Wayland, and KDE Wayland. Include the gate item status, date, and results sheet in each cell. All pairs start at `not-implemented`.

| Controller → target | Runbook | Status (Linux: X11 / GNOME / KDE) |
|---|---|---|
| macOS → macOS | GF-MAC2 | `not-implemented` |
| macOS → Windows | GF-WIN (P = Mac) | `not-implemented` |
| macOS → Linux | GF-X11, GF-WL (P = Mac) | `not-implemented` / `not-implemented` / `not-implemented` |
| Windows → macOS | GF-WIN (P = Mac) | `not-implemented` |
| Windows → Windows | GF-WIN (P = second Windows PC) | `not-implemented` |
| Windows → Linux | GF-WIN (P = Linux) or GF-X11/GF-WL (P = Windows) | `not-implemented` / `not-implemented` / `not-implemented` |
| Linux → macOS | GF-X11, GF-WL (P = Mac) | `not-implemented` / `not-implemented` / `not-implemented` |
| Linux → Windows | GF-X11, GF-WL (P = Windows) | `not-implemented` / `not-implemented` / `not-implemented` |
| Linux → Linux | GF-X11, GF-WL (P = second Linux PC) | `not-implemented` / `not-implemented` / `not-implemented` |

The building plan's compatibility criterion requires a pass in all nine rows for every applicable Linux backend. Update matrix cells separately using the functional and route gate results.

## Completing results sheets and updating the matrix

1. Run the procedure on physical devices and complete the runbook's **Results sheet** with the date, commit, each device's OS and version, route, outcomes by step, and links to evidence and logs.
2. Assign each gate item one of the statuses above. A `passed` result requires evidence.
3. For each cell or row that has passed every applicable gate, set **Gate status** to `validation-passed <ID> <YYYY-MM-DD>` and add the results sheet path in **Evidence**. Update `docs/matriks-kemampuan.md` and `desktop/support-matrix.json` in the same commit. Write the new value to `gate_status` in JSON and preserve `code_status`. The UI uses the JSON to label unverified features.
4. For failed steps, record the details on the results sheet. Keep the cell at `pending-validation` and record “GF-xx failed <date>” plus the results sheet in **Evidence**.
5. Update the directional pairs table using the OS runbook results.

For each physical run, identify the build version, full source SHA and SHA-256 of each installed artifact. Record OS/version, architecture, native adapter, direction, actual route (including direct or relay), operating mode, topology, step ID, expected and observed result, unit, official item status and sanitized attachment. Use synthetic input and omit account names, addresses and real keystrokes.

Before promotion, compare each sheet with the cell and the packaging receipt. Match the full source SHA and each installed artifact hash, OS/version and native adapter, source and target roles, actual route and mode. Verify all required step IDs, measurements, sanitized attachments and latest passing date. Missing or mismatched evidence leaves the cell pending.

For exploratory build A, save one sheet per gate at `docs/gerbang/hasil/<40-lowercase-hex-source-SHA>/GF-<gate>.md`. One sheet can contain multiple directions, routes and attempts. Each passing Table A row stores the two paths relative to `docs/` in its JSON `evidence` array and links to both sheets in Markdown. Use `validation-passed <functional>+<route> <YYYY-MM-DD>` with the latest passing date. Keep a failed row pending and link its recorded failure. W3 reconciles the matrix and documentation after W8 supplies results.

After freezing candidate B, record its reruns and receipts as separate QA artifacts keyed to B and its exact package hashes. Record the diagnostic binary hash separately for any measurement requiring hooks. A failed rerun holds promotion.

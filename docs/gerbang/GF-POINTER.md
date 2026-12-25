# GF-POINTER — Shared pointer across physical devices

Gate status is pending for each direction and route. This gate covers the shared pointer section of the [capability matrix](../matriks-kemampuan.md#shared-pointer-mode).

## Devices and setup

Use a physical Mac with Accessibility and Input Monitoring granted, a Windows x64 PC in an ordinary user session, and displays with different scale factors. Add a third eligible Mac or Windows device for mesh tests. Use disposable profiles, pair the devices, grant control both ways and turn on **Settings → Mouse & keyboard → Shared pointer** on each participant. Record the installed artifact hash and native adapter for each device, actual network path, monitor scale, edge alignment, configured return shortcut and heartbeat margin. Confirm local input works on every computer before each trial. Use a synthetic input viewer and the [release timing procedure](README.md#measuring-release-timing-ap).

## Procedure and pass criteria

Repeat the worksheet with the Mac following Windows and with Windows following the Mac, for every route claimed. Record the actual holder and follower in every trial.

| Item | Action | Required observation |
|---|---|---|
| GF-POINTER.1 | On two devices, cross the aligned edge in both directions ten times at mixed DPI. Move the follower mouse, click a test control and type one synthetic key. | The expected holder receives each action once, the follower receives none, and all ten returns restore the cursor at the expected edge without a jump to another display. Record cursor visibility on both displays. |
| GF-POINTER.2 | Pair all three devices with one another. Move the holder A → B → C → A. Send input from each follower in turn. | Both followers track every holder change. Each single test click reaches only the current holder once. |
| GF-POINTER.3 | Use a partial mesh A–B–C with no A–C pairing. Move the holder to C, then back to B. | A keeps its cursor and can use its local test control while C holds. B can follow C. Once B holds, eligible peers can follow B again. |
| GF-POINTER.4 | Hold a synthetic modifier and mouse button while following. In separate trials lock, sleep or disconnect the holder, then repeat with the follower as trigger device. Unlock, wake or reconnect. | The session releases every held input, local control and the visible cursor return to each available desktop, and no stale event is replayed. Measure release and local recovery using the AP procedure. For a sleeping or locked desktop record visibility and local input immediately after wake or unlock as well. |
| GF-POINTER.5 | Hold a modifier and button on the follower and press its configured emergency return shortcut. Repeat using **Bring pointer here**. | The local cursor accepts input, the former holder releases both inputs, and no key or button stays down. Record raw and adjusted times for each action. |

For .4 and .5 each timed release and local recovery must meet the adjusted ≤2 s limit. If a required observation cannot be timed, record the missing measurement and leave the claim pending. Record a stuck button, missing cursor, wrong destination, stale input or missed timing limit as failed. Recover locally before repeating. A missing device, permission or required route blocks the affected trial. Record the prerequisite under the official blocked-on-manual-step status. A failure, skip or blocked step keeps the direction and route pending. Link results here via the matrix only after all five items and the corresponding route gate pass.

## Results sheet

Build version and full source SHA ______. Device aliases, OS versions, native adapters and package SHA-256 ______. Display geometry and scale ______. Pairings, permissions and mode ______. Test date and actual route ______.

| Item / trial | Follower → holder | Trigger / topology | Expected and observed | Raw release / recovery (ms) | Margin and adjusted times (ms) | Item status | Sanitized evidence |
|---|---|---|---|---|---|---|---|
| | | | | | | | |

Use one row per direction, route, topology and trigger. Record the route gate sheet alongside the results. Archive each worksheet using the [QA evidence contract](README.md#completing-results-sheets-and-updating-the-matrix).

# Tetituts building plan

Tetituts shares one physical mouse and keyboard across Windows, Linux, and macOS computers. Each computer runs Tetituts and shows the app on its own display. One computer acts as the **controller**. The others become **targets** after their users approve pairing. Both roles are planned for all three OS families. The coverage of each release depends on test results for each role, feature, and connection route.

## 1. User experience

1. **Pair and connect.** Open Tetituts on both computers. On the controller, select a discovered device, enter an IP address or hostname, or select Bluetooth. Verify the devices' identities as described in section 6 and confirm on both devices. The app shows separate permissions for control, Broadcast, clipboard sharing, and file sharing.
2. **Arrange displays.** Open **Layout**, click **Show monitor numbers**, and drag a monitor or a group of monitors for one computer to match the physical arrangement. The editor highlights edge segments the pointer can cross. Click **Apply** to activate the arrangement. The device selector also reaches computers outside the map, including computers in other locations.
3. **Control one computer.** When the pointer crosses a connected edge, the mouse and keyboard switch together. An indicator on the controller names the target. Focus changes after any held mouse buttons and keyboard keys are released. Recognized file-drag gestures are the exception.
4. **Control several computers at once.** In **Broadcast**, select a group and input types. The app shows which targets are ready and which are unavailable. Each target must allow Broadcast. Click coordinates are mapped proportionally to a selected monitor on each computer. The same click can hit different elements when window layouts differ. On Wayland, sending waits for input capture to activate. End Broadcast on the controller or choose **Take control** on a target. Select a reconnected target again to rejoin it.
5. **Copy between computers.** Copy text or files on A, switch to B, and paste using B's shortcut. For files, wait for **Ready to paste**. This also works between two targets, and the app identifies the recipient before transfer. While Broadcast is active, select one clipboard or file destination at a time.
6. **Drag files.** On supported native drag-and-drop pairs, drag a file from the file manager on A across a screen edge and drop it in a folder on B. Where the drop zone is supported, drop the file on the Tetituts panel on A that shows B's computer name and receive folder. **Files** shows transfer progress, cancellation, and name conflicts. Both operations copy the files and preserve the originals.

### Display layout editor

**Display.** The editor is available after pairing and can be reopened from the controller's settings. The map shows one numbered card per monitor, grouped by computer name. Each card reflects the monitor's logical resolution and orientation. Labels distinguish the controller, offline devices, and unplaced devices. **Show monitor numbers** shows the corresponding numbers on reachable physical displays.

**Arrange with drag and drop.** Drag a monitor card to move it. On a computer with several monitors, dragging a card moves the group and preserves the system's internal arrangement. Near a matching edge, the card snaps into place and highlights the segment the pointer can traverse. Slide the card along the edge to adjust the vertical alignment. Top and bottom edges work the same way for stacked monitors. You can also select a card with Tab and move it with the arrow keys. Escape cancels a move in progress.

**Crossing edges.** Two outer edges on different computers form a crossing wherever they touch along a segment of positive length. Corner-only contact leaves no route. For example, if a MacBook display is lower than the Windows monitor beside it, the editor highlights only the aligned part of the edges. On crossing, the app calculates the proportional entry point on the opposite segment and converts it to the target's local coordinates. If the displays overlap, the editor marks the collision and returns the card to its last valid draft position on release.

**Apply and restore.** Dragging edits the draft. **Apply** validates the arrangement against detected monitors and saves it as the active layout. If a control session is active, end it as described in section 6 before activating new routes. **Cancel** restores the active layout. After applying, cross a highlighted edge and check which device receives focus. When a monitor or computer goes offline, retain its position, mark it offline, and disable its crossings until it returns. Recalculate segments when the orientation or internal layout changes and mark conflicts for review. New monitors and monitors with uncertain identities appear in **Unplaced**.

## 2. Connection options

| Condition | Tetituts behavior | Recovery |
|---|---|---|
| Ethernet or Wi-Fi on the same local network segment | Advertise `_tetituts._tcp.local.` via mDNS/DNS-SD. Show the device name and connect to the port in its service record when selected. | Allow manual entry of an IP address or hostname and port. Distinguish discovered devices from trusted ones. |
| The target is reachable but discovery missed it | Connect directly by IPv4 address, IPv6 address, or hostname. Remember the most recent address for a paired device. | Distinguish name resolution failures, timeouts, and a target service that is unavailable. A manual address still requires an accessible route and firewall permission. |
| Devices are on different networks, or a direct route is blocked | Use an active Tailscale client on both computers and require a permitted tailnet route to the target. Accept tailnet IP addresses and MagicDNS names. Tailscale selects a direct or relayed route. Pairing in Tetituts is still required. | Show name resolution and service connection diagnostics. On failure, prompt the user to check Tailscale, the target firewall, and tailnet access to the app port. |
| Bluetooth is the only available connection | Use BLE GATT between the apps. Detect central and peripheral capabilities before pairing and show features available for that combination of adapters. Radio roles are independent of controller and target roles. | Explain unsupported radio roles and features. Offer an IP route, if available, for files that exceed the BLE limit. |

A computer can have multiple addresses. Group authenticated connections by device key. If a route fails, the app may reconnect over another authorized route and verify the device identity again. To start control again, select the target. File transfers can resume while permission remains active and a verified partial copy exists.

Local discovery and cross-network connections follow the documented protocols and network behavior. [RFC 6762](https://www.rfc-editor.org/rfc/rfc6762) · [RFC 6763](https://www.rfc-editor.org/rfc/rfc6763) · [Tailscale MagicDNS](https://tailscale.com/docs/features/magicdns) · [Tailscale connection types](https://tailscale.com/docs/reference/connection-types) · [Tailscale access policy](https://tailscale.com/docs/features/access-control/grants/grants-explained)

## 3. Architecture and technical decisions

**Initial proposal.** Build one desktop app with a Rust core and a Tauri settings UI. The core runs in the user's session, stays active when the settings window closes, and provides a system tray or menu bar menu. The core and native adapters process mouse and keyboard events directly. The UI changes settings and displays status. Local use relies on device pairing and requires neither a Tetituts account nor a central server.

| Component | Responsibilities |
|---|---|
| Desktop UI | Permission setup, device list, pairing requests, display layout editor with a drag-and-drop draft, group selector, focus status, and transfer panel. |
| Session manager | Store trusted identities and permissions, choose routes, negotiate protocol versions and capabilities, maintain connections to multiple computers, and detect disconnects. |
| Input router | Select the recipient for each event, use the active layout's edge segments, map keyboard layouts, coalesce pointer movement when the queue is full, and preserve press and release order. |
| OS adapters | Capture or apply authorized input, read monitor geometry, and handle OS permissions, clipboard integration, and native drag and drop. |
| Transfer manager | Offer text or file lists, receive approval, stream data, verify integrity, resolve conflicts, and clean up temporary transfer data. |

**Layout model.** Persist each computer group's position. Associate each monitor with its device identity and its adapter-provided display ID when that ID is stable. Use one Rust core geometry function to compute segments for both editor previews and active router layouts. The Tauri editor displays cards and handles drag interactions. On Apply, the core rechecks geometry, adapter capabilities, and target availability before replacing the active layout. On Wayland, a segment triggers input capture only if the compositor accepts its barrier.

**Initial star topology.** The controller connects to every target. To copy from target B to target C, the controller checks that B allows outbound sharing and C allows receiving. The offer and transfer status identify both devices. Data streams after the user selects C and C authorizes the offer under its settings. The UI explains that the controller is a trusted device and can read data it relays.

**Initial IP protocol.** Use TCP with TLS 1.3. One TCP port accepts separate control and data connections. Set the default port and its override option in phase 0. Use the same port configuration for the listener, mDNS advertisements, installers, and firewall and Tailscale instructions. A data connection authenticates the same device key and references an authenticated control session and an active transfer offer. Check the session and transfer identities before accepting data. Negotiate versions and capabilities for each direction and bound messages and queues. Use per-target queues and throttle transfers when input latency rises. [TLS 1.3](https://www.rfc-editor.org/rfc/rfc8446)

**Bluetooth.** Prototype an authenticated, bidirectional app channel using the same identity as the IP route. Verify fragmentation at the negotiated packet size, input-priority queues, and control release when the radio disconnects. Test physical adapters with a Bluetooth mouse active. Start with one BLE target, then measure the stable number of targets and BLE plus IP combinations. For each adapter pair, record input latency, file throughput, usable transfer sizes, and reconnect behavior. Use phase 0 measurements to set latency and throughput thresholds before phase 4 acceptance. Validate input, text, and files separately. [Windows Bluetooth GATT](https://learn.microsoft.com/en-us/windows/uwp/devices-sensors/gatt-server) · [Windows peripheral role support](https://learn.microsoft.com/en-us/uwp/api/windows.devices.bluetooth.bluetoothadapter.isperipheralrolesupported?view=winrt-28000) · [Apple Core Bluetooth](https://developer.apple.com/documentation/corebluetooth/cbperipheralmanager)

## 4. OS implementation

| Platform | Input control | Clipboard and files | Initial verification |
|---|---|---|---|
| Windows | A Win32 adapter captures and suppresses local input while another computer has focus. The target uses SendInput. | Win32 clipboard and OLE for file data and Explorer drag and drop. | Verify a keystroke reaches only the target. Test mixed-DPI monitors and UIPI boundaries with an elevated target app. |
| macOS | A Quartz event tap captures source input. Quartz event posting applies it on the target. Guide users through role-specific permissions and check the result. | NSPasteboard for text and file URLs. AppKit file promises for compatible drag gestures. | Test Finder, Retina displays, denied and revoked permissions, and recovery after sleep. |
| Linux X11 | Test X11 pointer and keyboard grabs and input injection through XTest. | The CLIPBOARD selection and file manager MIME targets, including lists of local URIs. | Test modifiers, clipboard ownership after the source app closes, and drops in selected file managers. |
| Linux Wayland | Use InputCapture on the source and RemoteDesktop on the target with libei/EIS when available. Select a target or group to prepare capture. Send input after the compositor activates capture at an edge barrier. | Use the clipboard portal where access is granted and desktop-supported drag-and-drop integration. | Test GNOME and KDE Plasma separately. Test edge activation, denied permissions, capture release, monitor changes, and targets with partial feature support. |

Windows limits the targets that SendInput can reach. On Wayland, different portals handle capture and injection. If the compositor stops capture or changes monitor zones, stop sending, update barriers, and wait for capture to activate again. Verify the stop shortcut during capture on each backend. Where the app shortcut is unavailable, show the tested compositor stop action and the target's **Take control** action. Test control in a signed-in, unlocked desktop session. [Microsoft SendInput](https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-sendinput) · [Apple Quartz event taps](https://developer.apple.com/documentation/coregraphics/cgevent/tapcreate(tap:place:options:eventsofinterest:callback:userinfo:)) · [XDG InputCapture](https://flatpak.github.io/xdg-desktop-portal/docs/doc-org.freedesktop.portal.InputCapture.html) · [XDG RemoteDesktop](https://flatpak.github.io/xdg-desktop-portal/docs/doc-org.freedesktop.portal.RemoteDesktop.html)

## 5. Input, clipboard, and file behavior

**Input.** Send the physical key identity and whether it was pressed or released. Set the target keyboard layout and offer Ctrl/Cmd mapping for common shortcuts. Test accented characters, dead keys, AltGr, IMEs, smooth scrolling, regular selection dragging, and additional mouse buttons. Compute pointer transitions using logical coordinates and relative position on display edges so rotated or differently scaled displays behave consistently. The target tracks buttons and keys held by the Tetituts session and releases them when it loses focus, the controller stops responding, the computer locks, or the user revokes permission.

**Clipboard text.** Start with bidirectional Unicode text. Give each copy a source ID and change number to prevent an A → B → A loop. Bind an offer to the selected target and the local clipboard revision at receipt. Before publishing, recheck the active target, latest offer, local clipboard revision, and both endpoints' permissions. Cancel preparation if the user switches targets, makes another copy, pauses sharing, or revokes permission. Provide an explicit send action when automatic clipboard access is unavailable or the user prefers to initiate it. [XDG Clipboard](https://flatpak.github.io/xdg-desktop-portal/docs/doc-org.freedesktop.portal.Clipboard.html)

**File copy and paste.** After the user chooses a target and sharing permissions pass, send an offer with relative names, sizes, and a transfer ID. In the initial release, stage a verified local copy in the target's private cache. Show that files are being prepared and the local clipboard remains available. Until preparation is complete, the OS pastes the local clipboard contents. Once the checks used for clipboard text pass and the adapter publishes local file references, show **Ready to paste**. The user can then paste into a chosen folder through a verified file manager. Set a cache quota and retention period long enough to support repeated pasting. When references expire or permissions are revoked, release the clipboard entry only if Tetituts still owns it. Clean the cache after releasing the references and after active reads finish.

**Cross-screen dragging.** Verify two stages independently. First, Tetituts receives the drag payload from the source file manager. Second, Tetituts starts a native drag on the target while the same physical button is held. Test Explorer → Finder and Finder → Explorer separately before expanding to selected Linux file managers. Verify drops into chosen subfolders, pressing Escape during the drag, and disconnecting before the drop. Use the Tetituts drop zone with a chosen receive folder as an independently releasable flow. Bind a drag transfer to one target, one gesture, and an authorization that still applies. [Microsoft Shell Clipboard Formats](https://learn.microsoft.com/en-us/windows/win32/shell/clipboard) · [Microsoft RegisterDragDrop](https://learn.microsoft.com/en-us/windows/win32/api/ole2/nf-ole2-registerdragdrop) · [Apple AppKit file promises](https://developer.apple.com/documentation/appkit/supporting-drag-and-drop-through-file-promises)

**Transfer integrity.** When Tetituts writes to a receive folder, create a temporary file on the destination volume, verify its size and hash, and publish it without overwriting an existing file. For copies or drops handled by a file manager, verify the copy provided to the manager and test how that file manager resolves conflicts. Validate relative names and keep all writes inside the destination folder, including when paths contain symlinks or junctions. Skip source symlinks and show a notice. Limit depth, entry count, disk usage, and concurrent transfers. Save progress only for recoverable connection failures. Verify the source, target, offer, and partial data before resuming. If the source changed, offer to restart. Cancellation and revocation remove temporary data owned by the transfer.

## 6. Consent, privacy, and recovery

- **Pair before control.** For the prototype, compare the full SHA-256 fingerprints of the device certificates over a trusted channel and use TLS to prove that both endpoints possess the keys. Pin the exact certificate. Pair again if a certificate changes. For short-code pairing, choose a reviewed comparison mechanism that binds the code to the key exchange. Validate it before shipping it in the MVP. The target opens pairing locally, attempts are limited, requests expire, and both devices must approve. Store private keys in the OS credential store.
- **Pair a remote computer.** Prefer pairing while both computers are accessible. The same identities can then connect over Tailscale. If the computers are already in different locations, someone at the target opens pairing, verifies identities over a trusted conversation, and approves the request. Pair a new computer when someone can access the target screen.
- **Permissions and takeover.** Each endpoint configures directional permissions for control, Broadcast, clipboard sharing, and file sharing. Display control indicators on both sides. Revoking a permission stops the corresponding operation, cancels offers, and cleans up declined transfers. Revoking trust closes every connection with the peer. Choose **Take control** on the target or **Return control here** on the controller, using the platform-specific stop mechanisms described in section 4.
- **Discovery and logs.** Advertise only the mDNS data necessary to find the service. Diagnostic logs may include time, connection status, route type, latency, transfer size, and error codes. Exclude keystrokes, clipboard contents, private file names, and keys.

### Control sessions and input recovery

1. **Start.** Each target grants one active control lease with a new ID and short local deadline. The controller starts sending input after the target confirms the grant. The target applies events only from the active connection and lease ID, with a newer sequence number and valid permissions. Coalesce movement before the send queue while preserving the order of button presses, clicks, scrolls, and keystrokes.
2. **Maintain.** Renew the deadline with heartbeats that answer the target's latest challenge. Bound each renewal by the challenge time on the target's monotonic clock. A late response or expired session requires a new grant. Set the lease duration and heartbeat interval from measurements, using the release target in section 8. Cancel control and release held input if the queue cannot accept a press or release event.
3. **Stop.** On takeover, revocation, capture stop, lock, logout, or expiry, the target disables the ID before processing more input, drops queued events, and releases keys and buttons tracked for the session. The controller immediately stops sending and restores local input. Input handling and session monitoring must stay responsive during file transfers.
4. **Switch or recover.** In Focus mode, switch targets after the previous target confirms release or the worst-case remaining lease expires, counting from the last renewal that could have reached it. Reselect after a disconnect or takeover. Physically release any buttons or keys held at session end before trying to press them again. In Broadcast, remove a failing target from the group session while continuing to send to the other targets.

## 7. Roadmap and exit criteria

The capacity estimate assumes two full-time desktop or systems engineers and part-time QA. The initial budget for the internal MVP is **7–10 weeks** if the priority platform pairs pass phase 0. Re-estimate after phase 0. Set the beta schedule after using the test matrix to choose the required operating systems, file managers, adapters, and features.

| Phase | Estimate | Required demonstrations |
|---|---|---|
| 0 — Technical validation | Initial budget of 2–3 weeks | Demonstrate IP-based pairing, input, takeover, and recovery when packets stop between two computers running different operating systems. Choose the port, platform versions, and test hardware. Record bidirectional drag, GNOME and KDE capture, and BLE without IP separately. Build an initial app with a stable identity and test permission flows on clean machines. |
| 1 — Connectivity and trust | 2–3 weeks after priority pairs pass phase 0 | Pair, decline, reconnect, and revoke devices. Demonstrate Ethernet and Wi-Fi, manual IP when multicast is blocked, and two separate networks connected via Tailscale with initial pairing and the service on one port. |
| 2 — Control and text MVP | 3–4 weeks | One controller switches between at least two targets running different operating systems. The editor shows detected displays, supports drag and snap, highlights active segments, and saves positions. Test switching based on the map, releasing input, and bidirectional text clipboard. Limit the internal release to pairs that pass. |
| 3 — Broadcast and files | Re-estimate after phase 0 | Two targets receive selected input types simultaneously. Copy files and folders, including B → C. Verify the old clipboard is available until the transfer is ready, and verify control can stop during a large transfer. |
| 4 — Native dragging, drop zone, and Bluetooth | Estimate per feature after phase 0 | Test the full gesture for each native drag direction. Verify the receive folder for the drop zone. For every offered BLE feature, pass the relevant tests on the adapter pair, with BLE-only and combined BLE and IP configurations. |
| 5 — Beta and distribution | After agreeing on beta scope and the required matrix results | Provide a signed Windows installer, a signed and notarized macOS app, and tested Linux packages. Test clean installation, an upgrade that preserves pairing, and rollback on supported configurations. |

**Phase 0 exit decisions.** For each feature and direction, record the configuration, reproducible results, limitations, and remaining work. If native dragging fails validation, the beta can ship a separately labeled drop zone with its own criteria. If Bluetooth passes for input and text only, show that coverage in the UI and keep BLE file transfer as a development target. If Wayland capture fails on a backend, the release can enable the target role there if it passed. A beta promoted for all three OS families must demonstrate each family as both controller and target on at least one published configuration. Use each pair's own results to determine coverage.

## 8. Testing and release decisions

| Area | Proposed acceptance criteria |
|---|---|
| Compatibility | For full coverage, test nine directed controller → target pairs, including same-OS pairs. Split Linux into X11, GNOME Wayland, and KDE Wayland for both roles. Record OS version, portal backend, file manager, adapter, connection, and feature results. Use virtual machines for quick tests where appropriate. Use independent endpoints for same-OS pairs and physical hardware to verify claimed capture, drag, Bluetooth, and monitor configurations. |
| Multiple devices | Test one controller with three targets, switching A → B → C, Broadcast to a subset, and a slow or disconnected target. Verify only selected members receive input. In Focus mode, verify the new target receives input after the previous target releases control or its remaining lease expires. |
| Editor and display edges | Test monitor identification, drag and snap, keyboard movement, collisions, **Cancel**, and layout restoration after reopening. Cover partially aligned edges, corners that only touch, vertical arrangements, portrait displays, mixed DPI scales, and a dual-monitor computer. Verify the pointer crosses only segments shown as active. Disconnect and reconnect a monitor to verify its position is saved and crossings are enabled only while available. |
| Input response | On an idle wired LAN, the initial p95 target is ≤ 20 ms from receipt by the controller core to delivery by the target adapter to its OS. Use synchronized clocks and report synchronization error. Repeat during a 1 GiB transfer with a p95 target of ≤ 40 ms. Measure Wi-Fi, direct Tailscale, relay, and BLE separately. |
| Disconnection | Unplug a cable and simulate packet loss in one or both directions with TCP left open. Hold Ctrl and a mouse button, take control or fail over, then restore the old route. The initial target is to release all session-held inputs within 2 seconds of the last exchange that could renew the lease. Require zero stale clicks or keystrokes after the session ID is disabled. Repeat during a controller crash, sleep, lock, and a file transfer that fills the queue. |
| Clipboard and files | Test paste before and after **Ready to paste**, a new local copy during transfer, target changes, revocation, and B → C. Include Unicode, rapid copying, multiple files, empty files, nested folders, name conflicts, a full disk, cancellation, and resume. Source and destination hashes must match. Test 1 GiB files over IP. |
| Native drag | For each claimed direction, start in the source file manager, cross the edge while holding the same button, and release in a chosen target subfolder. Verify that the file arrives there and that the source is intact. Test cancellation and disconnection before the drop. |
| Drop zone | Drop a file onto a panel naming the target computer and folder. Verify the result appears only in that folder, conflicts are handled, and the source stays intact. |
| Bluetooth | Disable IP on both ends and test pairing, input, text, and files up to the configured limit. Repeat with a physical Bluetooth mouse active, radio interference, and simultaneous BLE and IP targets. Record adapter roles, latency, throughput, and the number of connections that pass. Input must meet its threshold during a BLE transfer. |
| Consent and routes | Decline pairing and let a request expire. Change a device's identity, revoke permission in an active session, and attempt to reconnect. Verify the data connection stops when transfer permission ends. Test mDNS with multicast allowed and blocked. Across two Tailscale networks, test MagicDNS, a tailnet IP address, direct and relayed connections, and a refused port. |

### First sprint backlog

1. Prepare a physical Windows computer and Mac for a bidirectional prototype, plus a Linux computer with selectable GNOME and KDE sessions. Inventory additional endpoints for same-OS tests and for one controller with three targets.
2. Create a minimal build for two computers. Implement manual IP pairing, local approval, one click and one keystroke, **Take control**, and modifier release when the connection stops delivering packets. Record initial latency.
3. Verify Explorer → Finder and Finder → Explorer in separate tests. On Linux, record input capture and injection results per backend. On BLE, record central and peripheral capabilities, input, and potential file transfer without IP.
4. Test clean installation and runtime permission states. End the sprint with a reproducible demo, an initial capability matrix, and a decision about the pairs or features ready for phase 1.

## 9. Division of work between agents

Sol owns inter-module contracts, the work queue, integration, and acceptance decisions. Each agent receives its ticket ID, relevant sections, input and output contracts, assigned files, and evidence to submit. Assign one active writer per file. Agents propose contract changes to Sol, who updates them and informs dependent agents. Agents can start with contract-compliant fixtures. They must then participate in integration tests before their work can pass.

### Order and validation

| Order | Work | When it can begin | Exit criteria |
|---|---|---|---|
| First | F01 foundation and F02 hardware inventory | Immediately, in parallel | Tested build path, initial contracts, and a list of available and unavailable hardware. |
| Early parallel work | P01 control leases, P02 geometry, P03–P05 OS adapters, P06 drag prototype, P07 Bluetooth prototype, and P08 editor UI | Once the corresponding contracts exist. Physical prototypes also need platform access. | Reproducible evidence for each unit or prototype. Record simulated tests separately from hardware tests. |
| First integration | N01 authentication and N02 pairing, followed by I01 two-computer scenario | N01 follows F01. I01 requires P01, N01, N02, and two adapters that passed for the necessary roles. | Verify consent-based connection and input recovery on two physical computers before extending support. |
| Parallel work after the foundation | N03–N04 discovery and routing, U01–U03 editor and UI, C01 clipboard, and T01–T03 transfers | After each ticket's dependencies are ready. Independent tests can run alongside I01. | Shared contracts exercised through the application. |
| Expansion | B01 Broadcast, D01–D03 drag and Bluetooth, I02 MVP integration, and I03 advanced feature integration | After the relevant prerequisites pass. Native drag and BLE depend on phase 0 evidence. | Record results by direction, feature, and transport. Offer features according to passing evidence. |
| Last | R01 OS packages, R02 matrix testing, and R03 release audit | Package design and initial installation checks can start in F02. The release candidate follows I02 or I03, according to scope. | Joint review of distribution builds, hardware evidence, upgrades, and release decisions. |

### Tickets, change boundaries, and acceptance evidence

The code areas below define work boundaries. Before work begins, Sol establishes the exact files and data types. **Dependencies** must pass before the ticket can close. Agents may start independent pieces earlier when the contract is clear.

| ID and owner | Dependencies | Scope | Evidence to submit |
|---|---|---|---|
| F01 · Sol | — | Define the Cargo structure, build and format commands, module boundaries, input and monitor types, session messages, and initial fixtures. | Local build and instructions for testing from a clean checkout. |
| F02 · Platform QA | — | Inventory operating systems, CPU architectures, BLE adapters, desktop session permissions, physical devices, test tailnet, and signing availability. | List configurations available for actual tests, including two endpoints for same-OS pairs. |
| P01 · Core | F01 | Build the control lease state machine with deadlines, heartbeats, input ordering, release of held input, takeover, and cancellation. | Deterministic tests for timeout, duplication, ID rollover, target changes, and replies after expiration. |
| P02 · Geometry | F01 | Validate display positions and compute directional edge segments, entry point mapping, and offline-device filtering. | Fixtures for partial edges, corner contact, overlap, vertical arrangements, orientations, and multiple monitors per computer. |
| P03 · macOS | F01, F02 | Quartz permissions, capture, injection, monitor identification, release, and AppKit smoke tests. | macOS build, denied-permission test, and clicks and keystrokes reaching a test app in an authorized session. |
| P04 · Windows | F01, F02 | Win32 capture and injection adapter, DPI, local input suppression, internal event classification, and UIPI conditions. | Windows build, mixed-DPI and regular-session tests, and documented limitations. |
| P05a · Linux X11 | F01, F02 | X11 capture, XTest, display data, and recovery when a session stops. | Input and release tests in an X11 session with the OS version recorded. |
| P05b · Linux Wayland | F01, F02 | InputCapture and RemoteDesktop portals and libei. Bind barriers to zones and handle compositor changes. | Separate controller and target results on GNOME and KDE, including denial and capture stop. |
| P06 · Native drag | F02 | Test receiving drag data and starting a drag on the target. Test each Explorer ↔ Finder direction separately. | Record apps and OS versions, initiation procedure, destination folder, and cancellation before drop. Add Linux after verifying the initial mechanism. |
| P07 · Bluetooth | F02 | Test direct BLE, central and peripheral roles, bidirectional traffic, a simultaneous Bluetooth mouse, and channel capacity. Set latency and throughput thresholds. | Measurements with IP disabled, adapter versions, radio disconnect behavior, and initial size limits. |
| P08 · Editor UI | F01 | Prototype monitor cards, groups, dragging and arrow keys, drafts, status, and fixtures from the display contract. | Reproducible UI scenario using fixture data. U01 connects these results to production geometry. |
| N01 · Transport | F01 | Bidirectional TCP/TLS, trusted identity, frame limits, and separate control sessions and data connections on the same listener. | Tests for valid connections, incorrect identities, invalid frames, and data channels restricted to valid sessions. |
| N02 · Pairing | N01 | Pairing opened locally, identity verification on both sides, credential storage, and directional permissions. | Tests for mutual approval, expiration, denial, revocation, key replacement, and restart. |
| N03 · Discovery | N01, N02 | Browse and advertise with mDNS, support IPv4, IPv6 and hostnames, and merge device identities after authentication. | Discovery and manual address tests with multicast blocked. |
| N04 · Tailscale | N01, N02 | Connect through tailnet IP addresses or MagicDNS, document port access, and show route diagnostics. | Test separate networks, direct and relayed routes, refused ports, and pairing with a user at the target. |
| I01 · Sol | P01, N01, N02, two P03–P05 adapters | Connect input, delivery, and release on computers running different operating systems. Use manual addressing first. | Demonstrate local consent, then test cable removal and packet loss with TCP left open. Verify old input is rejected after recovery. |
| U01 · Layout UI | P02, P08, one monitor adapter | Connect Tauri settings to the core. Add segment previews, snapping, physical identification, drafts, and persistence. | Demonstrate three computers with different scales and orientations. Test cancellation, restart, and monitor disconnection and return. |
| U02 · Devices UI | N02, N03 | Permission setup, device list, pairing, address selection, focus status, and takeover. | Test denied permissions, offline display, re-pairing, and focus changes. |
| U03 · Transfers and Broadcast UI | B01, T02 | Group and input mode selection, per-target status, transfer panel, cancellation, and conflicts. | Test partial participation, target changes, transfer failures, and cancellation with accurate status. |
| C01 · Clipboard | N02, suitable target adapter | Unicode text, change numbers, permissions, pause, loop prevention, and B → C relaying. | Test rapid copying, a new local copy, focus changes, and revocation. |
| T01 · File storage | F01 | Manifests, relative names, quotas, hashes, staging, final placement without guessing a unique name, and resume validation. | Test empty files, nested folders, conflicts, quota, full disk, cancellation, and resuming without damaging a target. |
| T02 · Transfers | T01, N01, N02 | Tie offers, acceptance, data channels, progress, pause, and resume to the recipient's identity. | Test B → C, a 1 GiB file, idle timeouts, throttling, and revocation during transfer. |
| T03 · File clipboard | C01, T02 | Integrate cache and native file formats, show **Ready to paste**, and clean up after clipboard ownership is lost. | Test pasting before readiness, repeated pasting, cancellation after a new local copy, and Explorer, Finder, and selected Linux file managers. |
| B01 · Broadcast | P01, P02, I01 | Group membership, pointer mapping, per-target queues, separate permissions, and stop. | Two targets receive selected input while a slow target does not block the others. A recovered target must be selected again. |
| D01 · Drop zone | T02 | Drop files onto a panel identifying the destination computer and folder. | The file arrives in the named folder and the source stays intact. |
| D02 · Native drag | P06, P02, T02 | Connect the physical gesture to the drop session for each viable pair. | Test a chosen folder, Escape, disconnection mid-gesture, and source file preservation. |
| D03 · Bluetooth | P07, P01, N02 | Bind identities and BLE channels. Add fragmentation and input priority. Add text and files after C01 and T02. | Matrix by adapter and feature, BLE-only and combined BLE plus IP, reconnects, and radio loss while input is held. |
| I02 · Sol | I01, N03, U01, U02, C01 | Integrate the MVP flows, focus indicator, two targets, clipboard, and recovery. | Retest all claimed flows on the MVP candidate. |
| I03 · Sol | I02, N04, B01, U03, T03, D01–D03 as applicable | Integrate advanced features and the capability matrix by direction. | Multi-computer tests using mixed transports and the chosen features. |
| R01 · Distribution | F02, I02 or I03 candidate | Create Windows, macOS, and Linux packages. Sign and notarize when credentials are available. | Clean installation, update, rollback, and retention of pairing in the current version. |
| R02 · Release QA | R01 | Run the section 8 matrix on the release build and record measurements. | Evidence with the build version, steps, and actual results by operating system, direction, and feature. |
| R03 · Sol | R02 | Conduct the final adversarial review. Compare the build, support claims, permissions, results, and known limitations. | Each ticket has a documented pass or blocker. The release report states the coverage demonstrated. |

### Review cycle

1. **Assignment.** Sol starts tickets when dependencies and access are available. Use agents with Rust and concurrency expertise for P01 and N01, platform agents for P03–P07, UI agents for P08 and U01–U03, and QA agents for matrix verification. Choose models based on the work and available capacity. Parallel work uses separate file areas.
2. **Handoff.** Report the ticket ID, edited files, interfaces, verification commands and output, and checks that need another device. Label simulated, build-only, and physical-device evidence.
3. **Direct adversarial review.** Sol reviews changes as reports arrive, tracing normal entry points, partial failures, races, authorization, OS interactions, and regressions. Sol sends findings with priorities, locations, expected behavior, and verification steps. The owner fixes and reports back. Repeat until the work meets acceptance criteria.
4. **Integration.** Sol integrates after review, reruns cross-module tests, and starts unblocked work. Assign each cross-module finding to one owner with a clear contract update.
5. **Reporting.** Track each ticket as `ready`, `in progress`, `in review`, `partial`, `passed`, or `blocked`. `passed` requires the ticket's specified evidence. Record any tests still blocked by missing hardware, permissions, or credentials. Claim full release coverage after all required features pass.

## 10. Implementation status and local evidence

The historical G-0 through G-6 summary records that no physical test gate (GF-xx) had passed. Status is tracked by operating system, role, feature, and route in the [capability matrix](docs/matriks-kemampuan.md), with separate code and validation fields from `desktop/support-matrix.json`. The [final workstream report](docs/laporan-akhir.md) records results and remaining work. The [local verification record](docs/uji-lokal.md) lists each L-series check on one Mac. The [hardware validation runbooks](docs/gerbang/README.md) cover the remaining gates.

Testing used an Apple Silicon Mac as requested. Loopback tests used real TCP and TLS on one host and substituted test input adapters where OS permissions were unavailable. At that point, Windows and Linux evidence came from cross-checks with `cargo check` and isolated Docker and Xvfb harnesses. The Windows and Linux desktop apps had yet to be built. Cross-OS physical tests, LAN multicast, a two-device tailnet, and real BLE still required suitable environments.

| Wave | Scope | Reference | Status in the implementation closeout |
|---|---|---|---|
| G-0, G-0b | Core crate scaffold, types, module contracts, and change procedure | tag `kontrak-beku` | Complete. See the final workstream report. |
| G-1, G-2 | Core modules for leases, control sessions, transfers, layout, discovery, transport and engine, plus macOS adapters, desktop scaffold, and macOS bundle | `docs/kontrak/` | Automated tests passed. See the final workstream report. |
| G-3 | Clipboard and file sharing, UI panels, and desktop engine integration | tag `gelombang-3-lulus` | Automated tests passed. See the final workstream report. |
| G-4 | Local verification on one Mac (WS-60) | tag `gelombang-4-lulus` | Partial. See the L-series checks below. DS-L was still open. |
| G-5 | Windows, Linux X11 and Wayland, BLE, native drag experiments, distribution, and CI | tag `gelombang-5-lulus` | Code and cross-checks passed, with native runs still pending. WS-75 concluded with a stop decision, so WS-76 was skipped. The Tauri bundler and CI definitions were ready to run. |
| G-6 | Matrix reconciliation, validation and contract docs, and final report (WS-80) | `docs/laporan-akhir.md` | Matrix and final report completed. |

The L-series record uses `passed`, `failed`, `manual step required (H-n)`, `deferred (Q-n)`, and `not implemented`. See [local verification](docs/uji-lokal.md).

| Check | Status | Notes |
|---|---|---|
| L-01, L-02, L-07, L-10, L-13, L-14 | `passed` | Measured in WS-60 at commit `5f8d14d`. Repeated on the WS-80 V2 source tree with the full regression suite, `freeze.sh`, `latency.sh` including `--under-load`, `big-transfer.sh`, `tailscale-local.sh`, and `pair-restart.sh`. V2 ran before Fix 1. See the final workstream report. H-3b applies to manual checks only. |
| L-03 | `manual step required (H-3)` | The automated portion passed, including 22 `engine_pairing` tests and one WS-80 V2 run of `pair-restart.sh`. The UI part awaits manual verification. |
| L-04 | `manual step required (H-1a, H-1b)` | The `Tetituts Local Dev` identity had yet to be created. |
| L-05, L-06 | `manual step required (H-1a, H-1b, H-3)` | Capture and the keyboard path require permissions and manual input. |
| L-08, L-11, L-15 | `manual step required (H-3, H-1b)` | Requires a running bundle and manual interaction. |
| L-09 | `manual step required (H-1b)` | Requires system pasteboard permission. |
| L-12 | `manual step required (H-1b)` | Two real mDNS instances require Local Network permission. |
| L-16 | See the final workstream report. | Cross-check evidence is recorded for WS-70, WS-71, WS-72, and WS-74. |
| L-17 | See the final workstream report. | The reconciled matrix showed macOS features as unverified, Windows, Linux, and BLE builds as pending for their target OS, and native drag as unavailable. |
| L-18 | `manual step required (H-1a, H-1b, H-4)` | The native drag experiment defaulted to stopping. See the [macOS native drag experiment](docs/spike-drag-macos.md). |

For items that require manual steps and whose macOS paths have changed since G-4, H-3b follows completion of their other H-steps. Q-9 was answered (a) and treated as (b) because WS-75 stopped. Q-10 was answered (b), requiring at least one cross-OS native drag direction to pass GF-DRAG before an external release. The WS-75 stop decision left native drag unimplemented on all platforms and blocked external release under that criterion. The drop zone was a temporary fallback.

### Reproducible local checks

```sh
cargo test --all-targets --locked -- --test-threads=1
cargo clippy --all-targets --locked -- -D warnings
cargo test --locked --manifest-path desktop/Cargo.toml -- --test-threads=1
node --test --test-concurrency=1 desktop/ui-tests/*.test.mjs
```

The execution plan's comprehensive verification section lists the remaining commands. The [root README](README.md) lists commands for the platform crates. The layout editor is an ES module at `desktop/ui/panels/layout.js`, reached from `desktop/ui/index.html` and tested by `desktop/ui-tests/layout.test.mjs` and `desktop/ui-tests/geometry.test.mjs`.

Run the desktop app from the project root.

```sh
cargo run --locked --manifest-path desktop/Cargo.toml
```

In a local build, open **Layout** to view detected displays. Drag a monitor group and click **Apply** to save it on the Tetituts map. Use the operating system's display settings to change its display arrangement.

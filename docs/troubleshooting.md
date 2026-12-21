# Troubleshooting Tetituts

## Local diagnostics

Settings → Diagnostics controls the local log. It starts enabled. Each profile keeps a current and a previous log in its own `logs` folder, up to 1 MiB each. Turning logging off stops new entries and leaves existing files in place. Tetituts records times, build and OS information, role and permission states, connection and input-control events, and reason codes. Peer numbers restart with the app. The log excludes names, identifiers, addresses, paths, clipboard contents, keystrokes, pointer coordinates and pairing codes. Tetituts never uploads these logs.

Select **Copy diagnostics** in Settings or the tray to copy a plain-text summary to the local clipboard. It includes the OS version, anonymous connection and layout details, the latest 64 crossing attempts, recent notice codes and up to 48 log lines written during this run. Review the text before sharing it. **Open log folder** shows the local files.

## Regain control of this computer

Use the session action at the top of the window or in the Tetituts menu bar or tray. On a computer being controlled, choose **Take back control**. When controlling another computer, choose **Return to this computer**. For a shared pointer, choose **Bring pointer here**. To end simultaneous input, choose **Stop Broadcast**. If a shortcut conflicts with another app, use the tray and change the shortcut under **Settings → General → Mouse and keyboard**.

If Tetituts resets a shortcut after you change computers or desktop sessions, use **Ctrl + Alt + Shift + Esc** (**Ctrl + Option + Shift + Esc** on Mac). Choose another supported combination in **Settings → General → Mouse and keyboard**. The list depends on the active desktop session.

If more than one device is sharing the pointer, **Take back control** ends all incoming input sessions. **Bring pointer here** moves the shared pointer. The session bar lists the computers that currently send input.

On Linux and macOS, remote input stays paused while the system reports a locked desktop or while Tetituts is waiting for the initial session status. Unlock the active desktop. On Linux, a missing logind session or an interrupted system bus can keep the pause in effect. Check the desktop session and wait for reconnection.

## Launch at sign-in

Open Tetituts without the `--profile` argument to manage **Launch Tetituts at sign-in**. The operating system launches the default profile. Opening another profile leaves this setting alone.

## Connect two computers

| Symptom | What to do |
|---|---|
| I installed v0.1.33-alpha | Use [pairing in Devices](getting-started.md#v0133-alpha-and-pairing-in-devices). Compare the codes and select matching permissions on both computers. |
| Pairing codes differ or a request was unexpected | Choose **Decline**. To [start again](getting-started.md#pair-computers), choose **Allow pairing for 60 seconds** on the intended receiver’s **Home** screen. On the other computer, choose **Find nearby computers** and **Pair**. Compare the new six digits before confirming. |
| The receiver shows **Waiting for request…** | Compare the codes first. On the computer that started pairing, select the features and choose **Codes match · Pair**. The receiver can then review the request and turn off any unwanted features before confirming. |
| **Find nearby computers** is missing | Open **Workspace → Devices** on both computers. Choose **Add device** if shown. On the receiver, choose **Allow pairing on this computer**. On the sender, select **Pair** under **Nearby devices**. |
| The 60-second window ended while the code was on screen | Continue with the open dialog. Current builds give each person up to two minutes to decide. If the code itself expires, open pairing again and compare the new code. |
| The dialog reopened after I chose **Close** | Tetituts could not send your confirmation. Your choices are still selected. Check that both screens still show the same code, then confirm again or choose **Decline**. |
| The requested features differ from the saved permissions | Check the selections under **Review access** and the summary. Choose **Pair only** to clear the selection, then select only the features you want to allow. |
| Pairing stopped after an access change | Check the current permissions under **Devices**. A newer approval, a saved permission change or **Forget device** cancels an earlier request for that computer. Start a new request only if you still want to pair. |
| Tetituts could not save the pairing | Check free disk space and write access to the Tetituts profile on the computer reporting the error. Review **Devices** on each computer before trying again. One computer may have saved its own choice. |
| Broadcast is selected but cannot start | The receiver must allow both mouse and keyboard control and Broadcast for the sending computer. Review both permissions in **Workspace → Devices**. Grant control only if you want that computer to operate this one. |
| I can’t start control from a button on Wayland | Start from a connected edge. Place the screens together in **Workspace → Arrange displays** and choose **Apply**, then cross their shared edge. To start Broadcast, first enter an input session this way. If capture is unavailable, check the InputCapture portal and the [Wayland settings](#experimental-features). |
| A device is missing from discovery | Check that Tetituts is running and listening on the receiver. On the receiver's **Settings → Network** page, copy its listening address. Enter it in **Settings → Network** on the other computer and select **Check connection**. Discovery can fail when Wi-Fi isolates clients or multicast is blocked. Manual connection still requires the listening TCP port to be reachable. |
| A Windows PC says **Ready to pair** but the connection times out | Check that both computers can communicate on the same network. On the PC, check the active Windows Firewall profile. On a trusted network, allow inbound traffic to Tetituts from the other computer on the configured TCP port (default 24832). Nearby discovery also uses UDP port 5353. Select **Check again** on the sending computer. |
| Both computers are on the same Wi-Fi but the route says Tailscale | Tailscale is optional. An existing connection stays on its current route. Check the receiver’s LAN address first. Once the LAN route is available, reconnect between transfers. Tetituts tries a discovered or saved private LAN address ahead of Tailscale. You can keep the existing pairing. |
| A paired device stays offline | Look for the peer in **Workspace → Devices** and check **Connect automatically**. Check its current listening port, LAN reachability, and the last connection error. To change the port, open **Settings → General → This computer → Change connection port** and save. Reconnect using the new port on the other computer. **Forget device** removes trust and ends sharing with that peer. Reconnecting after forgetting requires pairing again. |
| Tailscale is online but Tetituts fails to connect | Use **Check connection** with the receiver's tailnet address and its Tetituts port. Check the host firewall and tailnet rules for that port. Record direct, relay, or unknown only as observed. A successful Tailscale ping alone does not establish that the app can connect. [Tailscale diagnosis](../desktop/TAILSCALE.md) |
| Connected, but the pointer or keyboard stays local | For one-way control, enable **Control other devices** on the controller and allow control on the receiver in **Workspace → Devices**. For Shared pointer, enable it and allow control on each computer. On macOS, check Accessibility for the copy of Tetituts you launched. Input Monitoring is required on the controller and on each Mac using Shared pointer. On Windows, first test in a normal, non-elevated window. |
| The pointer crosses at the wrong spot or sticks on an edge | In **Workspace → Arrange displays**, use **Show monitor numbers**. Match the actual monitors, orientations, and scale on both machines, place the intended screen edges together, and apply. Test across the middle of their shared edge. If you change displays or scaling, check the layout again. |

## Experimental features

Use **Settings → General → Experimental features**. A switch under **Unavailable features** explains which build or session is needed. The Experimental badge means verification on physical computers is pending.

- **No tray icon on Linux.** Leave the window open to keep sharing. Closing it quits Tetituts when the tray is unavailable. To restore the icon, enable the desktop's tray or AppIndicator extension, check that the AppIndicator library is installed (`libayatana-appindicator3-1` on Ubuntu 24.04), then reopen Tetituts. On Wayland the desktop must also provide a StatusNotifier host.
- **Bluetooth discovery.** Enable Bluetooth in the OS and in Tetituts on each computer. Confirm that the receiving computer is listening. Open pairing on the receiver, then search in **Settings → Network** on the other computer. Leaving the panel stops the search. Scanning and accepting connections use different adapter capabilities. If one computer can search but cannot receive, start the search from that computer. If neither operation works, check the adapter and OS permission or use the local network. On Linux, check that BlueZ is running and the adapter is powered. Reopen the pairing window after 60 seconds. If a radio stops, retry discovery or use the retry action for incoming connections. Turning off Bluetooth in Tetituts closes Bluetooth links and keeps the pairing record.
- **Wayland.** Sign in to a Wayland session, save the switch and restart Tetituts. Accept the desktop prompts for the operations you intend to use. The app updates its reported capabilities after the portal answers. After changing system permissions, use **Restart Tetituts** under **Experimental features** to request a fresh session. If the compositor has no data-control protocol, clipboard sharing requires the Clipboard portal and a grant for the same RemoteDesktop session. A missing grant leaves **Sharing** available for explicit file transfers. If the portal is missing, check the desktop's `xdg-desktop-portal` service and matching GNOME or KDE backend. An XWayland window alone cannot provide desktop-wide input access. If your Wayland panel does not host tray icons, keep the window open or minimize it. Closing it quits Tetituts and releases control.
- **File dragging.** The sender needs permission to send and the destination needs permission to receive. Dropping onto a computer opens a review. If that route becomes unavailable, select the recipient again. On the receiving computer, enable **Drag files between devices** and use **Drag to copy** beside a saved entry. A skipped, incomplete, moved or deleted item cannot be dragged. To cancel, release over an area that does not accept drops. Escape also works on some desktops. Sway 1.9 can intercept it during a drag. Use the receiving folder if the file manager declines the drag. For a single gesture between Explorer and Finder, use [cross-screen dragging](#drag-between-windows-and-macos).

## Switch between display arrangements

In **Workspace → Arrange displays**, place the other computer on the side where you want the pointer to cross. Select **Apply**. Connect or disconnect a monitor, arrange this combination and apply again. For example, your desktop can sit to the right of your laptop screen and to the left of your external monitor. The editor shows **Display profile restored** when a saved arrangement returns. This also works when the display change happens on the other computer.

Tetituts follows the displays enabled by the operating system. Choose **Extend** in the OS to use both screens independently. A new combination starts with Smart Layout. Resolution, scale, rotation, primary display and enumeration order can change without creating a separate profile when display IDs stay the same. Tetituts adjusts the saved arrangement to fit. A different dock, port or driver can give a display a new ID. If the editor shows **New display combination**, check the monitor numbers and apply the intended placement.

Each application profile keeps up to 24 recently used combinations in its local `layout.json`. The oldest unused combination is discarded at the limit. Paired computers exchange the active arrangement according to their control permissions. They do not receive the saved profile list. A temporarily offline computer retains its last known displays. If you have unsaved edits when displays change, the editor preserves the draft and offers to reload the current arrangement. Older builds may discard the profile history when they write the layout.

## Drag between Windows and macOS

- **The request starts too soon.** Choose **Drag files across screens** instead of **Send files at the screen edge** for that recipient in **Workspace → Devices → Permissions and settings → Quick file transfers**.
- **Copy appears only on A.** Leave the primary button down and continue moving past the shared edge. The file pointer appears separately on B. When using B’s mouse to drag a file stored on A, enable the shared pointer on both machines and update the app on A. Use the same mouse from press to release. Touching the strip without further movement cancels the drag.
- **No copy pointer on B.** Allow file transfers in the correct direction. On B, turn on **Let … drop files into open folders** for A. On A, apply a layout where the displays share an edge. Drag a local file from Explorer or Finder.
- **Dragging from Finder stops at the edge.** Check **Settings → System permissions** on the Mac. Allow Input Monitoring in macOS and reopen Tetituts.
- **Finder does not accept the drop.** Check **System Settings → Privacy & Security → Accessibility** and **Automation → Tetituts → Finder** on the receiving Mac. Finder can omit the folder address from its accessibility data. Tetituts can then ask Finder for the folder of the exact window under the file pointer. Open a regular local folder in Finder and release over empty space. Separate macOS permission may be required for protected folders.
- **The pointer disappears without a transfer.** The **+ Copy** label follows the file even over other applications. Bring the destination folder to the front before you drag. Release with the tip of the arrow over visible empty space inside the folder, away from the toolbar, sidebar and other files. If another window covers Finder or Explorer, the copy is canceled. Virtual views, remote shares and shortcuts are unsupported. Press **Esc** to cancel before release. A disconnected or idle gesture expires. Repeat the drag after reconnecting.
- **A request is waiting on B.** Open **Sharing**, check the destination and accept. To skip the prompt for trusted direct transfers, enable **Automatically accept direct file transfers** for A on B. This includes manual sends and allowed drops into folders outside the incoming directory. Check the global automatic acceptance setting as well.

## Send at a screen edge on Windows

- **No edge appears.** On the sending computer, use **Workspace → Devices → Permissions and settings** for the intended receiver. Allow sending files here and receiving files there, then turn on **Send files at the screen edge**. Revoking the local file permission clears the corresponding quick transfer option. Check that the devices are connected directly and that the displays share a side in the applied layout. A corner alone does not count.
- **The strip appears but nothing is sent.** Drag a small local file from Explorer with the left mouse button held. Aim for the middle of the shared edge and release after the strip disappears. Network paths, virtual items, text, and move-only drags are excluded. If needed, try a local file in **Sharing** to check the connection separately.
- **The receiver still prompts.** Auto-accept is a separate opt-in on the receiving computer. Open the sender’s permissions there. The per-device option applies only to direct transfers from that device.
- **The file went to the incoming folder.** Touching the edge starts an ordinary copy. Check **Settings → General → Incoming files** on the receiver. Use **Sharing** to cancel a pending transfer. Releasing the mouse or pressing Escape after sending cannot recall saved copies.

## Recover a file transfer

- Expand the list of items before accepting an offer. A replacement offer needs its own answer, even when the sender reuses the same name.
- Use the file picker or drop local files on the main window. Selections expire after ten minutes. Select files again after a successful send or profile restart. Choose a new receiving directory with the folder picker.
- On Windows, choose a local folder that supports private staging and alternate data streams. Tetituts records the Internet zone before saving received files. A volume that cannot store this marker can prevent the transfer from completing.

- **The destination needs to be selected again.** The connection may have changed between direct and relayed delivery, the controller may have reconnected, or the receiving folder may have changed. Check the controller name and the destination folder in **Sharing**, select the device again and confirm. If the receiver runs an older build, reconnect to refresh its folder label.

- **The incoming file banner disappeared.** Open Tetituts from the tray or menu bar and select **Sharing**. While the offer is pending, check the sender and file name, then choose **Accept** or **Decline**. If the offer expired, ask the sender to send it again.
- **Disconnected during a direct transfer.** Keep both Tetituts processes open and restore the connection. A suspended transfer can resume during its retention period, which defaults to 120 seconds. Cancel ends the offer. Once the engine marks it failed after expiry, send a new offer. Restarting the app ends the in-memory session.
- **Destination full, unwritable, or unable to save files safely.** On the receiving computer, open **Settings → General → Destination folder** and choose a writable folder on a local drive with enough free space. Save, then send a new offer. If the problem repeats, you can report the size of a synthetic test file.
- **A name already exists.** Open the offer in **Sharing**. Choose a new name or skip the conflicting entry, review the remaining entries, then apply. Check the saved-file count before treating the transfer as complete.

A crash while the receiver is creating a transfer can leave an empty directory named `.tetituts-s2-<32 hex digits>` in the destination. During upgrade, Tetituts moves old staging records aside into a `staging-ledger.quarantine-…` directory. The upgrade preserves the transfer contents those records referred to. Quit every Tetituts profile using that folder before inspecting it. Remove an individual directory only if you can confirm it belongs to your transfer, it is empty and you want to remove it. Leave older or unrecognized staging directories and their contents in place. Deleting by filename pattern can affect another profile’s transfer.

## Change builds or recover from an upgrade

If the system credential store no longer contains the profile identity, restore the original credential or start a fresh profile and pair again. Keep the original profile intact while recovering. Automatic updates are configured per profile. Check that preference after upgrading from a version that shared one setting.

If a layout has an unusable revision or timestamp, Tetituts keeps the original in `layout.before-recovery.json` in the profile directory and clears the synchronization metadata. Check the screen positions before editing again.

Finish or cancel transfers, return control locally and quit every Tetituts process using the package or profile. Closing the window leaves the app running. Temporarily disable any login item or launcher that would restart an older copy. Before installing, confirm in Task Manager or Activity Monitor that the old app has exited and another installer is not running.

Install the intended build from the project, reopen it, and check the displayed peers, their permissions, screen layout and receive folder. Check reconnection before reenabling startup. Use a test host or isolated user account for side-by-side testing with a legacy build. A legacy executable may still write the same profile.

If an upgrade fails, record the version, source of the package and error. Use a signed corrective release when available. For a pilot downgrade, use a known compatible installer only after all instances have quit and the profile format is confirmed compatible. If the profile contains `pairing-undo-v1.json`, close other instances, make sure the profile is writable, and open the same or a newer version that supports pairing recovery. Check the original peer fingerprint, sharing permissions and settings before a pilot downgrade. If recovery reports an error, keep the file and contact private support. Preserve the OS keyring and current trust records. Leave unfamiliar temporary receive directories in place if their ownership is uncertain. [Distribution testing](gerbang/GF-DIST.md) · [Report an ordinary bug](https://github.com/rutofui/Tetituts/issues/new/choose) · [Report a security concern privately](../SECURITY.md)

## Clipboard sharing

Use matching versions of Tetituts. For text from A to B, let B read the clipboard on A and let A write the clipboard on B in **Workspace → Devices**. Reverse the permissions for the other direction. Text sharing works without a controller.

- **What is shared.** Plain text up to 1 MiB, and files or folders. Images and rich formatting are not shared.
- **Text.** A new copy can go to multiple connected computers. On current builds, **Home** and **Sharing** group the permitted directions for text by device. **Send only** (A → B) lets B receive text from A. **Receive only** (A ← B) lets A receive from B. **Both ways** (A ↔ B) allows both. A is this computer. Check the actual text at the destination with a harmless sample.
- **Idle** means no connected computer currently has a usable text direction. Check the connection and permissions in **Sharing**. If one computer runs an older build, update both before relying on automatic sharing. **Paused** keeps copies local when you resume.
- **Files.** Files are sent only when you choose **Sharing → Clipboard → Send to …**, or when the pointer of a controller moves to the destination. Wait for **Ready to paste**. Relayed Tailscale and Bluetooth routes limit each file to 5 MiB.
- **Content copied before Tetituts started, or while sync was paused,** is not shared automatically. Use **Send to …** or copy it again.
- **Concealed content** from password managers is never shared.
- **Copying on two computers at the same moment** can leave them holding each other’s text. Copy again on either one.
- **“The other device did not accept the clipboard.”** Check both permission directions in **Sharing** and confirm that both versions support the transfer.
- **“The operating system denied read access to the clipboard.”** On macOS, allow Tetituts under **System Settings → Privacy & Security → Paste from Other Apps**.
- **Two computers that are not paired with each other** share the clipboard only through a controller paired with both, when its pointer moves to the destination. The direction labels describe direct connections. Check the controller’s permissions and pointer position for transfers through it.

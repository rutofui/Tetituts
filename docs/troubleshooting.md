# Troubleshooting Tetituts

## Regain control of this computer

Use the return shortcut shown in **Devices**, or open the Tetituts menu-bar or tray icon. On the controller choose **Return control here**. On a computer being controlled choose **Take control**. In shared pointer mode choose **Bring pointer here**. If a shortcut conflicts with another app, pick a different combination in **Settings** and check it before starting the next session.

## Connect two computers

| Symptom | What to do |
|---|---|
| Pairing codes differ or a request was unexpected | Decline the request. Open **Devices → Allow pairing** on the intended receiver, initiate a fresh pairing and compare the new six digits on the two screens. |
| A device is missing from discovery | Check that Tetituts is running and listening on the receiver. On the receiver's **Connections** page, copy its listening address. Enter it in **Connections** on the other computer and select **Check connection**. Discovery can fail when Wi-Fi isolates clients or multicast is blocked. Manual connection still requires the listening TCP port to be reachable. |
| A paired device stays offline | Look for the peer in **Devices** and check **Connect automatically**. Check its current listening port, LAN reachability, and the last connection error. After a port change, diagnose the new address. **Forget device** removes trust and ends sharing with that peer. Reconnecting after forgetting requires pairing again. |
| Tailscale is online but Tetituts fails to connect | Use **Check connection** with the receiver's tailnet address and its Tetituts port. Check the host firewall and tailnet rules for that port. Record direct, relay, or unknown only as observed. A successful Tailscale ping alone does not establish that the app can connect. [Tailscale diagnosis](../desktop/TAILSCALE.md) |
| Connected, but the pointer or keyboard stays local | Check **Control other devices** on the controller and permission to control the target in **Devices**. On macOS, check Accessibility and Input Monitoring for the copy of Tetituts you launched. Check Local Network access for LAN discovery. On Windows, first test in a normal, non-elevated window. |
| The pointer crosses at the wrong spot or sticks on an edge | In **Layout**, use **Show monitor numbers**. Match the actual monitors, orientations, and scale on both machines, place the intended screen edges together, and apply. Test across the middle of their shared edge. If you change displays or scaling, check the layout again. |

## Recover a file transfer

- **The incoming file banner disappeared.** Open Tetituts from the tray or menu bar and select **Files**. While the offer is pending, check the sender and file name, then choose **Accept** or **Decline**. If the offer expired, ask the sender to send it again.
- **Disconnected during a direct transfer.** Keep both Tetituts processes open and restore the connection. A suspended transfer can resume during its retention period, which defaults to 120 seconds. Cancel ends the offer. Once the engine marks it failed after expiry, send a new offer. Restarting the app ends the in-memory session.
- **Destination full, unwritable, or unable to save files safely.** On the receiving computer, open **Settings → Destination folder** and choose a writable folder on a local drive with enough free space. Save, then send a new offer. If the problem repeats, you can report the size of a synthetic test file.
- **A name already exists.** Open the offer in **Files**. Choose a new name or skip the conflicting entry, review the remaining entries, then apply. Check the saved-file count before treating the transfer as complete.

A crash while the receiver is creating a transfer can leave an empty directory named `.tetituts-s2-<32 hex digits>` in the destination. During upgrade, Tetituts moves old staging records aside into a `staging-ledger.quarantine-…` directory. The upgrade preserves the transfer contents those records referred to. Quit every Tetituts profile using that folder before inspecting it. Remove an individual directory only if you can confirm it belongs to your transfer, it is empty and you want to remove it. Leave older or unrecognized staging directories and their contents in place. Deleting by filename pattern can affect another profile’s transfer.

## Change builds or recover from an upgrade

Finish or cancel transfers, return control locally and quit every Tetituts process using the package or profile. Closing the window leaves the app running. Temporarily disable any login item or launcher that would restart an older copy. Before installing, confirm in Task Manager or Activity Monitor that the old app has exited and another installer is not running.

Install the intended build from the project, reopen it, and check the displayed peers, their permissions, screen layout and receive folder. Check reconnection before reenabling startup. Use a test host or isolated user account for side-by-side testing with a legacy build. A legacy executable may still write the same profile.

If an upgrade fails, record the version, source of the package and error. Use a signed corrective release when available. For a pilot downgrade, use a known compatible installer only after all instances have quit and the profile format is confirmed compatible. If the profile contains `pairing-undo-v1.json`, close other instances, make sure the profile is writable, and open the same or a newer version that supports pairing recovery. Check the original peer fingerprint, sharing permissions and settings before a pilot downgrade. If recovery reports an error, keep the file and contact private support. Preserve the OS keyring and current trust records. Leave unfamiliar temporary receive directories in place if their ownership is uncertain. [Distribution testing](gerbang/GF-DIST.md) · [Report an ordinary bug](https://github.com/rutofui/Tetituts/issues/new/choose) · [Report a security concern privately](../SECURITY.md)

## Clipboard sharing

Both computers need the same Tetituts version and both clipboard permissions for each other in **Devices**. A controller is not required.

- **What is shared.** Plain text up to 1 MiB, and files or folders. Images and rich formatting are not shared.
- **Text.** A new copy is offered to every connected, permitted computer at once. The latest copy wins on all of them.
- **Files.** Files are sent only when you choose **Files → Clipboard → Send to …**, or when the pointer of a controller moves to the destination. Wait for **Ready to paste**. Relayed Tailscale and Bluetooth routes limit each file to 5 MiB.
- **Content copied before Tetituts started, or while sync was paused,** is not shared automatically. Use **Send to …** or copy it again.
- **Concealed content** from password managers is never shared.
- **Copying on two computers at the same moment** can leave them holding each other’s text. Copy again on either one.
- **“The other device cannot receive the clipboard from this computer.”** The other computer runs an older version that accepts clipboard content only from its controller. Update it.
- **“The operating system denied read access to the clipboard.”** On macOS, allow Tetituts under **System Settings → Privacy & Security → Paste from Other Apps**.
- **Two computers that are not paired with each other** share the clipboard only through a controller paired with both, when its pointer moves to the destination.

# Getting started with Tetituts

[Download and verify](#download-and-verify) · [Pair computers](#pair-computers) · [Shared pointer](#shared-pointer) · [Broadcast](#broadcast) · [Clipboard and files](#clipboard-and-files) · [Test builds](#getting-a-test-build) · [Updates](#update-or-switch-builds)

## Download and verify

Use the **same version on every computer**. Find your operating system and architecture in [GitHub Releases](https://github.com/rutofui/Tetituts/releases). Check the release notes for signing details. The [capability matrix](matriks-kemampuan.md) records which combinations of devices and connections have been verified on physical hardware.

Download the installer and `SHA256SUMS.txt` from the same release. In the download folder, run the command for your platform, substituting the actual filename for `<file>`. Compare the result with the matching line in the checksum file before installing.

- **Windows PowerShell** — `Get-FileHash <file> -Algorithm SHA256`
- **macOS** — `shasum -a 256 <file>`
- **Linux** — `sha256sum <file>`

A matching hash checks that the download matches the published file. Test packages can lack a production signature.

### Install on your platform

- **macOS** — Open the universal DMG and copy Tetituts to Applications. Test packages may use an ad hoc signature and lack Apple notarization. Allow Local Network access for discovery. For keyboard and mouse control, check **Settings → System permissions** on each Mac. File sharing alone does not require input access.
- **Windows x64** — Run the setup EXE. Windows may report an unknown publisher. Tetituts requires WebView2.
- **Linux x64** — Make the AppImage executable and launch it, or install the Debian package with your package manager. Tetituts detects your desktop session. For Wayland, [enable the backend](#device-integrations) in Settings.

You can also [download all four installers and checksums with ORAS](../desktop/packaging/README.md#desktop-pre-release-mirror) without signing in.

## Pair computers

A has the keyboard or files you want to use. B receives input, text or file offers. Install the same build on both. Follow the instructions that match the buttons on your screens.

### v0.1.33-alpha and pairing in Devices

1. Open **Workspace → Devices** on both computers and choose **Add device** if shown. On B, choose **Allow pairing on this computer**. On A, choose **Pair** next to B under **Nearby devices**.
2. Compare the six digits on both screens. Decline any unexpected request or mismatch.
3. Select the same purpose on each computer. Use **Mouse & keyboard** for control, **Clipboard** for text or **Files only** to send from A to B. Check the permissions and choose **Codes match · Pair** on each computer before the code expires.
4. For control, open **Workspace → Arrange displays** on A. Position the displays and select **Apply**. Cross the shared edge and back. [Mouse and keyboard](#mouse-and-keyboard)

### Pairing from Home

Open **Workspace → Home** on both computers. If one already has a pairing, open **Workspace → Devices** and choose **Add device** there.

1. On B, choose **Allow pairing for 60 seconds**. On A, choose **Find nearby computers**, then **Pair** next to B’s name.
2. Compare the six digits on both screens. Choose **Decline** if the codes differ or the request was unexpected.
3. On A, select the features you want. You can combine **Mouse & keyboard**, **Clipboard** and **Files**. Clipboard text and file offers go from A to B. Check the permissions and choose **Codes match · Pair**.
4. On B, review A’s request. Turn off any features you don’t want to allow, then choose **Codes match · Allow and pair**.

The 60-second window controls when a new request can arrive. The countdown in the pairing dialog shows the time left for the current review. Once both screens show a code on current builds, A has up to two minutes to choose features. B gets up to two minutes to review them once the request arrives. Either person can decline at any time before confirming.

To pair without granting access, select **Pair only** and confirm with **Codes match · Pair only** on both computers.

**When pairing again**, each computer starts with its own saved permissions. If B remembers A, compare **Requested now** with **Saved on this computer**. Change the selections as needed and check the summary before confirming. Choosing **Pair only** clears all selections on that computer.

Removing permission to send or receive files clears that device’s **Quick file transfers** options for that direction. You can turn them on again in **Devices**. If you allow receiving files again, the global **Accept files automatically** setting still applies.

Closing the waiting dialog after you confirm keeps pairing in progress. If you change this device’s permissions or choose **Forget device** while it waits, Tetituts cancels the earlier request. Start again if you still want to pair.

Search for the computer by name or address in the nearby list. If it does not appear, refresh the list or choose **More connection options → [Connect by address](troubleshooting.md#connect-two-computers)** on Home or use [an existing Tailscale network](../desktop/TAILSCALE.md). Enable **Connect automatically** for a paired computer to reconnect when it becomes reachable.

On a direct Ethernet connection or an isolated network, open **Settings → Network** on the receiver. Under **This computer’s addresses**, copy the address for the network you both use. Paste it into **Connect by address** on the other computer. If you see several addresses, **Check connection** can help you choose. Verify the six digits on both computers before pairing.

## Mouse and keyboard

Choose **Mouse & keyboard** when pairing. During guided setup, the arrow marks the active part of the edge. Follow it across and use the reverse arrow to come back. If you get stuck, choose **It didn’t work**, release any keys and mouse buttons, and try again. You can also choose **Finish later**. If control is unavailable, check **Settings → General → Control other devices** on the source and allow control on the receiver.

If input capture stops, open **Settings → General** and choose **Retry input capture** after checking system permissions. On a Mac, open **Settings → System permissions**. Allow **Accessibility** to receive control. To control another computer or use Shared pointer, allow both **Accessibility** and **Input Monitoring**.

If the layout differs from your desk, choose **Change position** after pairing or open **Workspace → Arrange displays**. When this computer and the one you want to move have one display each, choose **Left**, **Right**, **Above** or **Below**. With three or more computers, select the computer you want to move first. Occupied positions are unavailable. You can also drag displays into place or use the arrow keys. Check the preview. Use **Undo** or **Redo** to revise moves before you save. You can also press Ctrl+Z and Ctrl+Shift+Z, or Cmd+Z and Cmd+Shift+Z on a Mac. Choose **Apply** to save the arrangement for these displays. [Switch between arrangements](troubleshooting.md#switch-between-display-arrangements)

Cross a connected edge to switch computers, or select the computer on **Home** and choose **Control**. The outlined computer receives input. Choose **Return to this computer** to come back. The receiver can choose **Take back control**. [Regain control](troubleshooting.md#regain-control-of-this-computer)

### Keyboard shortcuts and typing

Press **Ctrl + Alt + Shift + Esc** on the controlling computer to return here. On a Mac, use **Ctrl + Option + Shift + Esc**. If you changed the shortcut, use the combination shown at the top of the window.

On a **Wayland receiver**, bring the Tetituts window to the front before using the shortcut. You can also choose **Take back control** at the top of the window. If device status cannot load, choose **Return control here**, then check the status again. [Recovery steps](troubleshooting.md#regain-control-of-this-computer)

The receiving computer uses its own keyboard layout and input method. For example, with a US keyboard controlling a German layout, the key marked **Y** types **Z**. Select the layout or input method you want on the receiving computer.

For each paired computer, open **Workspace → Devices → Permissions and settings**. Find **Swap Ctrl and Cmd** on macOS, **Swap Ctrl and Win** on Windows or **Swap Ctrl and Super** on Linux. The description shows what the other computer receives.

New pairings enable the swap when one computer is a Mac and the other is a Windows or Linux computer. With the swap on, press **Ctrl+C** on Windows to send **Cmd+C** to the Mac, or **Cmd+C** on the Mac to send **Ctrl+C** to Windows. Release the modifier keys before trying a changed setting. The local return shortcut stays the same.

## Shared pointer

On macOS and Windows you can use a single visible cursor. Any participating mouse or trackpad moves it, and each keyboard types on the computer that shows it. This mode is off by default and works independently of the classic controller role.

1. Pair each participating computer with every other one and allow control in both directions. If the pairing dialog shows **Shared pointer**, expand it to choose **Shared pointer** in place of **Mouse & keyboard**. This choice requests permission. Each computer still controls whether the mode is enabled.
2. Turn on **Settings → General → Share one pointer across devices** on each computer.
3. Move a mouse to choose the starting computer. Follow the edge shown for the screen that currently holds the pointer. You can also choose **Bring pointer here** to bring the cursor back.

[Shared pointer limits](matriks-kemampuan.md#shared-pointer-mode)

## Broadcast

1. On the sender, enable **Control other devices** in **Settings → General**. On each receiver, open **Workspace → Devices → Permissions and settings** for the sender. Allow both control and broadcasting. You can also grant these permissions under **Customize permissions** when pairing.
2. Open **Broadcast**, select the recipients and choose a monitor for each. Choose keyboard, mouse or both. Check **Review selection** before starting.
3. Choose **Start broadcast**. Check **Receiving input** to see which devices joined. Leave out any computer that should not receive your input. Avoid typing passwords during a broadcast.
4. Use **Cancel Broadcast** while waiting for confirmation or **Stop Broadcast** during the session. One receiver can leave with **Take back control** while the others continue. If a selected computer reconnects or its monitor disappears before you start, select a monitor again or deselect that computer.

On Wayland, the desktop may require an edge crossing before broadcasting. [Connection and control help](troubleshooting.md#connect-two-computers)

## Clipboard and files

Selecting **Clipboard** on A and approving it on B lets you copy text on A and paste it on B. For the reverse direction, open **Workspace → Devices** on both computers. Let A read B’s clipboard and let B write to A’s clipboard. A controller is optional. Check the scope or pause sharing in **Sharing**. [Clipboard permissions](troubleshooting.md#clipboard-sharing)

If **Home** shows arrows, read them from this computer's perspective. **A → B** sends from A to B, **A ← B** receives from B and **A ↔ B** allows both directions. They describe text permissions for connected devices. Check the destination by pasting a harmless sample. **Idle** means no eligible text exchange is available. **Paused** keeps new copies local, including after you resume. On builds without arrows, check each device in **Sharing**.

After connecting a device or granting clipboard access, make a new copy to share it automatically. For a single transfer of existing content, choose **Sharing → Send to** beside the intended recipient. File permissions are separate.

Clipboard sharing pauses while the computer is locked, asleep or waiting for the system to confirm an active desktop. After you return, copy the text again to share it. Your manual pause setting stays in effect.

To send files or folders, open **Sharing**. Bluetooth, relayed Tailscale and Tailscale connections with an unconfirmed path allow up to 5 MiB per file. For larger files, check **Workspace → Devices** for a direct path on both computers.

1. Choose a recipient and add files or a folder, or drop them directly on a recipient in **Sharing**. With **Settings → General → Device integrations → Drag files between devices** enabled, you can also drop files on a computer on **Home**. Check the device, any relay computer and the receiving folder. A change of destination can require another selection.
2. Review the list. Search and paging only change what you see. Sending includes **all** selected items, including files inside subfolders. Remove anything you want to keep local. If two names conflict, remove one or rename it on disk and select it again.
3. Choose the send button for that recipient. Tetituts checks the files before sending the offer. You can cancel during preparation. The receiver can review the offer and resolve name conflicts in **Sharing**. [Transfer recovery](troubleshooting.md#recover-a-file-transfer)

On the receiving computer, expand **Review names and sizes** before you decide. Search covers every page. **Accept** and **Decline** apply to the entire offer.

Check the countdown in **Sharing**. If the offer expires, ask the sender for a new one. Declining an offer leaves the receiving folder unchanged. Canceling after acceptance can leave files that were already saved.

After verification, the receiving computer shows how many items it has processed. Each top-level file or folder counts once. If you resolve a name conflict, the count covers that round of choices. Wait for **Saved** to see which items reached the folder. The sender sees a waiting message until the receiver reports the result.

If a transfer times out or the connection drops after verification, check the receiving folder before you resend anything. The receiving computer can finish saving verified files even when it can no longer confirm delivery to the sender. Send only the items that are missing.

If a name is already taken, enter a new name and choose **Rename** or press Enter. If you use an input method, finish the word first, then press Enter again to confirm the file name. **Retry save** uses the original name after you move the existing item. **Skip** leaves that item out. For a long list, **Find unresolved** takes you to a name that still needs a decision. **Skip remaining** and **Retry remaining saves** cover all pages and keep your confirmed choices and name drafts. Use **Undo bulk choice** to reverse the last group action. Confirm each edited name before you select **Apply choices** and check the countdown.

Search a long results list by the original or saved name. Choose **Not saved** to see skipped and failed items together. Choose **Show files** to locate the first saved item in its original destination. When several items were saved, each has a **Show in folder** button that selects it under its final name. On Linux this needs a compatible file manager.

To keep another copy, use **Show in folder** or **Show files**, then copy the selected item in your file manager. With **Drag files between devices** enabled on the receiver, you can also drag **Drag to copy** from a completed transfer into a local folder. Releasing over Tetituts leaves the outgoing selection alone.

Selections expire after ten minutes. Select the items again to send another copy.

Closing the window usually keeps Tetituts running in the tray or menu bar. Launch Tetituts again to reopen the same profile, or use the tray icon. On Linux without a tray host, minimize the window to keep sharing. Closing it quits Tetituts.

### Drag files between Windows and macOS

1. Run matching versions on both computers. For Windows to Mac use Explorer on A and Finder on B. Reverse the roles for Mac to Windows. Connect them directly, allow sending files on A and receiving them on B, then place their screens side by side in **Workspace → Arrange displays** on A. Choose **Apply**.
2. In **Workspace → Devices → Permissions and settings → Quick file transfers**, enable **Drag files across screens to …** on A for B. On B, enable **Let … drop files into open folders** for A. Both switches start off. Turning on cross-screen drag turns off sending to the incoming folder at that edge.
3. On the Mac, check **Settings → System permissions**. Allow Accessibility to identify the Finder folder under the pointer and Input Monitoring to track dragging from Finder. If macOS asks to let Tetituts control Finder, **Automation → Finder** lets Tetituts read the folder of the exact window you drop into when Accessibility omits the folder address. Reopen Tetituts if macOS requests it.
4. Open a local folder in the receiving file manager. On A, use a local mouse or the shared pointer to drag a local file or folder through the shared edge. Keep the primary button held and continue moving past the edge. The original cursor stays on A. Follow the **+ Copy** pointer on B and release over empty space in the folder. Press **Esc** before release to cancel.
5. Review the destination and accept on B unless direct transfers are already accepted automatically. Check **Sharing** for progress and conflicts. A keeps the originals.

Repeat the setup with A and B reversed to enable both directions. Tetituts uses a separate file pointer on the adjacent display. Neither peer needs permission to control the other computer. Releases in other apps, virtual folders and network shares are unsupported. An unrecognized target cancels the copy. [Troubleshoot cross-screen dragging](troubleshooting.md#drag-between-windows-and-macos)

### Send files at a screen edge on Windows

1. In **Workspace → Arrange displays**, place the destination display against the appropriate side of this computer and choose **Apply**. The two computers need a direct connection and file permissions. Mouse and keyboard control is optional.
2. On the sending PC, open **Workspace → Devices → Permissions and settings** for the receiver. Under **Quick file transfers**, enable **Send files at the screen edge**. Check the side and receiving folder. The switch is off by default and applies to all shared edges with that device.
3. In Explorer, drag local files or folders into the thin strip along that edge. Release on the strip to send a copy. Move away or press **Esc** before release to cancel. The originals stay in place. Check progress or cancel in **Sharing**. Tetituts can stay in the notification area.
4. On the receiving PC, accept the request. To skip future prompts from this specific computer, turn on **Automatically accept direct file transfers** for the sender in **Devices**. This covers manual direct sends too. The global **Accept files automatically** setting, if enabled, still applies to all permitted devices.

**Send immediately on contact, before release** starts a transfer as soon as you touch the strip. This option stays on for devices where you enabled edge sending in an older version. Turn it off to require release. Newly enabled edges wait for release.

This feature uses the receiver’s incoming folder. The **Drag files between devices** switch controls drops on **Home** and dragging saved copies out of **Sharing** independently. [Edge transfer troubleshooting](troubleshooting.md#send-at-a-screen-edge-on-windows)

## Device integrations

Open **Settings → General → Device integrations**, choose the options you need and save. New profiles start with these switches off. Open **Unavailable features** for any build or desktop requirements.

- **Bluetooth** uses Bluetooth LE. Enable it on both computers, allow Bluetooth access and open pairing on the receiver. Choose **Open Bluetooth in Network** and **Find devices** on the other computer. Compare the pairing codes. Bluetooth changes take effect when you save.
- **Drag files between devices** works inside Tetituts on macOS, Windows, X11 and Wayland. Enable the switch to drop files or folders on a computer on **Home**. Dropping on a recipient in **Sharing** always opens a review. On the receiving computer, enable the same switch to drag a saved item from **Sharing** into a local folder. To drag directly from Explorer to Finder or back, use the [cross-screen settings](#drag-files-between-windows-and-macos).
- **Wayland** requires a Linux Wayland session. Save and choose **Restart Tetituts** after changing the backend. Your desktop can ask separately to receive input and to control other devices. Review each request and check the status under the switch. For another attempt, choose **Request remote input access** to receive input or **Retry input capture** in **Mouse and keyboard** to control another device. File transfers remain available when input or clipboard access is denied.

[Device integration troubleshooting](troubleshooting.md#device-integrations)

## Getting a test build

To test a newer commit on `main`, sign in to GitHub, open a successful [Desktop test packages run](https://github.com/rutofui/Tetituts/actions/workflows/desktop-release.yml) and download the ZIP under **Artifacts**. Extract the archive before opening the installer. Older runs were named **Desktop release**.

| Artifact suffix | Package |
| --- | --- |
| `universal-apple-darwin` | macOS DMG |
| `x86_64-pc-windows-msvc` | Windows setup EXE |
| `x86_64-unknown-linux-gnu` | Linux AppImage or .deb |

You can also [build a specific commit from source](../README.md#build-from-source).

## Update or switch builds

Choose **Quit** from the tray or menu bar before installing another build. On Windows, run the new installer. On macOS, replace the app and recheck input permissions if prompted. On Linux, replace the AppImage or upgrade the Debian package.

Open **Settings → General → App updates** to see your version and available update options. Releases with in-app updates can check for a newer version on Windows, macOS and Linux AppImage. On Windows and AppImage, **Install updates automatically on launch** applies only to the active profile. Installing an update replaces the application for all profiles. Close other profiles before installation.

For a manual update, select **Open GitHub Releases**. The browser opens the [latest public release](https://github.com/rutofui/Tetituts/releases/latest). Choose the package for your operating system and [verify the download](#download-and-verify). If your browser cannot open, copy the address shown in Settings. Quit Tetituts in every profile before installing.

Debian packages always use manual updates. **Tetituts QA** uses a separate [test package](#getting-a-test-build) and profile. Install a newer QA package to keep using that profile.

[Upgrade recovery](troubleshooting.md#change-builds-or-recover-from-an-upgrade) · [Release and update setup](../desktop/packaging/README.md#desktop-releases-and-updates) · [Back to Tetituts](../README.md)

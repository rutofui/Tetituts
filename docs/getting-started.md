# Getting started with Tetituts

[Download and verify](#download-and-verify) · [Pair computers](#pair-computers) · [Shared pointer](#shared-pointer) · [Broadcast](#broadcast) · [Clipboard and files](#clipboard-and-files) · [Settings](#settings) · [Test builds](#getting-a-test-build) · [Updates](#update-or-switch-builds)

## Download and verify

Use the **same version on every computer**. Find your operating system and architecture in [GitHub Releases](https://github.com/rutofui/Tetituts/releases). Check the release notes for signing details. The [capability matrix](matriks-kemampuan.md) records which combinations of computers and connections have been verified on physical hardware.

Download the installer and `SHA256SUMS.txt` from the same release. In the download folder, run the command for your platform, substituting the actual filename for `<file>`. Compare the result with the matching line in the checksum file before installing.

- **Windows PowerShell** — `Get-FileHash <file> -Algorithm SHA256`
- **macOS** — `shasum -a 256 <file>`
- **Linux** — `sha256sum <file>`

A matching hash checks that the download matches the published file. Test packages can lack a production signature.

### Install on your platform

- **macOS** — Open the universal DMG and copy Tetituts to Applications. Test packages may use an ad hoc signature and lack Apple notarization. Allow Local Network access for discovery. For keyboard and mouse control, check **Settings → System permissions** on each Mac. File sharing alone does not require input access.
- **Windows x64** — Run the setup EXE. Windows may report an unknown publisher. Tetituts requires WebView2.
- **Linux x64** — Make the AppImage executable and launch it, or install the Debian package with your package manager. Tetituts detects your desktop session. For Wayland, [turn it on](#experimental-features) in Settings.

You can also [download all four installers and checksums with ORAS](../desktop/packaging/README.md#desktop-pre-release-mirror) without signing in.

## Pair computers

A has the keyboard or files you want to use. B receives input, text or file offers. Install the same build on both and connect them to the same Wi-Fi or wired network.

1. Select **Connect a computer** on both computers. Each one can then receive a request for 60 seconds.
2. On A, select **Connect** next to B’s name. Doing this on one side is enough.
3. Compare the six digits on both screens. Select **Codes match** only if they are the same. If they differ, or you didn’t expect the request, select **Codes don’t match**.
4. On A, choose what to share with B. You can combine **Mouse & keyboard**, **Clipboard** and **Files**. The arrows show that text and files go from A to B. Select **Both ways** next to **Clipboard** or **Files** if B may also send to A. Then select **Allow and pair**.
5. On B, select what you want to allow from A’s request. **Requested both ways** means that A also accepts text or files from B. Select **Both ways** to share them, then select **Allow and pair**.
6. If you chose **Mouse & keyboard**, tell A which side B is on. Then follow the highlighted edge across and back. [Mouse and keyboard](#mouse-and-keyboard)

Nothing is shared until both people confirm. To pair without sharing anything, select **Pair without access**. To stop, select **Decline**. Each person has up to two minutes to decide, and the dialog shows the time left.

The 60 seconds only control when a new request can arrive. You can select **Stop accepting requests** at any time, or **Accept requests for 60 seconds** to start again.

**When you pair again**, each computer starts with the access it saved. If B remembers A, compare **Requested now** with **Saved on this computer** and check the summary before you confirm. **Pair without access** then removes the saved access on that computer.

Closing the dialog after you confirm keeps pairing in progress. If you change the access of that computer or select **Forget computer** while it waits, Tetituts cancels the request. Start again if you still want to pair.

### Other ways to connect

If the computer isn’t in the list, select **Search again** first. Then open **Other ways to connect** on the same page:

- **By address** — On the other computer, open **Connect a computer** and look under **Local addresses**. Enter the address on the network you both use, then select **Connect**. This also works over a direct Ethernet cable. If you see several addresses, **Check connection** can help you choose. [Connection help](troubleshooting.md#connect-two-computers)
- **Tailscale** — Choose a computer from [an existing Tailscale network](../desktop/TAILSCALE.md).
- **Bluetooth** — Select **Set up Bluetooth**, turn it on in Tetituts on both computers, then select **Find computers**. [Experimental features](#experimental-features)

Compare the six digits on both computers, whichever way you connect.

A paired computer reconnects when it becomes reachable. To change this, open **Workspace → Devices**, select the computer and use **Connect automatically** under **Connection and keyboard**.

### v0.1.33-alpha and pairing in Devices

That version uses other names. Follow the instructions that match the buttons on your screens.

1. Open **Workspace → Devices** on both computers and choose **Add device** if shown. On B, choose **Allow pairing on this computer**. On A, choose **Pair** next to B under **Nearby devices**.
2. Compare the six digits on both screens. Decline any unexpected request or mismatch.
3. Select the same purpose on each computer. Use **Mouse & keyboard** for control, **Clipboard** for text or **Files only** to send from A to B. Check the permissions and choose **Codes match · Pair** on each computer before the code expires.
4. For control, open **Workspace → Arrange displays** on A. Position the displays and select **Apply**. Cross the shared edge and back.

## Mouse and keyboard

Choose **Mouse & keyboard** when you pair. During the first try, the arrow marks the active part of the edge. Follow it across and use the reverse arrow to come back. If you get stuck, select **It didn’t work**, release all keys and mouse buttons, and try again. You can also select **Finish later**. If control is unavailable, check **Settings → Mouse & keyboard → Control other computers** on the computer you control from, and allow control on the receiver.

If input capture stops, check the system permissions and select **Retry input capture** in **Settings → Mouse & keyboard**. On a Mac, open **Settings → System permissions**. Allow **Accessibility** to receive control. To control another computer or use a shared pointer, allow both **Accessibility** and **Input Monitoring**.

If the layout differs from your desk, select **Change position** after pairing or open **Workspace → Arrange displays**. When this computer and the one you want to move have one display each, choose **Left**, **Right**, **Above** or **Below**. With three or more computers, select the computer you want to move first. Occupied positions are unavailable. You can also drag displays into place or use the arrow keys. Use **Undo** or **Redo** to revise moves before you save, or press Ctrl+Z and Ctrl+Shift+Z (Cmd+Z and Cmd+Shift+Z on a Mac). Select **Apply** to save the arrangement for these displays. [Switch between arrangements](troubleshooting.md#switch-between-display-arrangements)

Move the pointer to a connected edge and keep pushing for a moment to switch computers, or select the computer on **Home** and use its **Control** button. The outlined computer receives input. Select **Return to this computer** to come back. The person at the other computer can select **Take back control**. [Regain control](troubleshooting.md#regain-control-of-this-computer)

### Keyboard shortcuts and typing

Press **Ctrl + Alt + Shift + Esc** on the controlling computer to return here. On a Mac, use **Ctrl + Option + Shift + Esc**. The bar at the top of the window shows the current shortcut.

To change it, open **Settings → Mouse & keyboard → Return shortcut**, select **Record shortcut** and press the new keys. Check the result and select **Save**. You can also choose the keys from the lists. Tetituts refuses combinations that type text or that apps and the system often use.

On a **Wayland receiver**, bring the Tetituts window to the front before you use the shortcut. You can also select **Take back control** at the top of the window. If the status can’t load, select **Return control here**, then check the status again. [Recovery steps](troubleshooting.md#regain-control-of-this-computer)

In the Tetituts window, press Ctrl+1 to Ctrl+4 to open **Workspace**, **Sharing**, **Broadcast** and **Settings**. Ctrl+comma also opens **Settings**. On a Mac, use Cmd instead of Ctrl.

The receiving computer uses its own keyboard layout and input method. For example, with a US keyboard controlling a German layout, the key marked **Y** types **Z**. Select the layout or input method you want on the receiving computer.

To swap modifier keys for one computer, open **Workspace → Devices**, select the computer and open **Connection and keyboard**. The switch is called **Swap Ctrl and Cmd** on macOS, **Swap Ctrl and Win** on Windows and **Swap Ctrl and Super** on Linux. The description shows what the other computer receives.

New pairings enable the swap when one computer is a Mac and the other is a Windows or Linux computer. With the swap on, press **Ctrl+C** on Windows to send **Cmd+C** to the Mac, or **Cmd+C** on the Mac to send **Ctrl+C** to Windows. Release the modifier keys before you try a changed setting. The return shortcut stays the same.

## Shared pointer

On macOS and Windows you can use a single visible cursor. Any participating mouse or trackpad moves it, and each keyboard types on the computer that shows it. This mode is off by default and doesn’t need **Control other computers**.

1. Pair each participating computer with every other one and allow control in both directions. If the pairing dialog shows **Shared pointer**, you can choose it in place of **Mouse & keyboard**. This requests the access. Each computer still decides whether the mode is on.
2. Turn on **Settings → Mouse & keyboard → Shared pointer** on each computer.
3. Move a mouse to choose the starting computer. Follow the edge shown for the screen that currently holds the pointer. You can also select **Bring pointer here** to bring the cursor back.

[Shared pointer limits](matriks-kemampuan.md#shared-pointer-mode)

## Broadcast

1. On the sender, turn on **Control other computers** in **Settings → Mouse & keyboard**. On each receiver, open **Workspace → Devices**, select the sender and allow **Mouse & keyboard** and **Broadcast** under **Access**. You can also do this under **Customize access** when you pair.
2. Open **Broadcast**, select the computers and choose a monitor for each. Choose keyboard, mouse or both. Check **Review selection** before you start.
3. Select **Start broadcast**. Check **Receiving input** to see which computers joined. Leave out any computer that should not receive your input. Avoid typing passwords during a broadcast.
4. Use **Cancel Broadcast** while you wait for confirmation or **Stop Broadcast** during the session. One receiver can leave with **Take back control** while the others continue. If a selected computer reconnects or its monitor disappears before you start, select a monitor again or deselect that computer.

On Wayland, the desktop may require an edge crossing first. [Broadcast help](troubleshooting.md#broadcast-doesnt-start)

## Clipboard and files

If you select **Clipboard** on A and approve it on B, you can copy text on A and paste it on B. For the reverse direction, open **Workspace → Devices** on both computers and allow it under **Access**. Neither computer needs to control the other. Check who receives your text, or pause it, in **Sharing**. [Clipboard access](troubleshooting.md#clipboard-sharing)

The arrows on **Home** read from this computer: **A → B** sends from A to B, **A ← B** receives from B and **A ↔ B** allows both directions. They describe text access for connected computers. Check the destination by pasting a harmless sample. **Idle** means that no text can be exchanged now. **Paused** keeps new copies on this computer, including after you resume.

After you connect a computer or grant clipboard access, make a new copy to share it automatically. To send what you copied earlier once, open **Sharing** and select **Send clipboard** for that computer. File access is separate.

Clipboard sharing pauses while the computer is locked, asleep or waiting for the system to confirm an active desktop. After you return, copy the text again. Your own pause setting stays in effect.

To send files or folders, open **Sharing**. Bluetooth, relayed Tailscale and Tailscale connections with an unconfirmed path allow up to 5 MiB per file. For larger files, check **Workspace → Devices** for a direct path on both computers.

1. Choose a recipient and add files or a folder, or drop them on a recipient in **Sharing**. With **Settings → Advanced → Drag files between computers** on, you can also drop files on a computer on **Home**. Check the computer, any computer in between and the receiving folder. If the destination changes, you may need to select it again.
2. Review the list. Search and paging only change what you see. Sending includes **all** selected items, including files inside subfolders. Remove anything you want to keep private. If two items have the same name, remove one or rename it on disk and select it again.
3. Select the send button for that recipient. Tetituts checks the files before it sends the offer. You can cancel while it prepares. The receiver reviews the offer and resolves name conflicts in **Sharing**. [Transfer recovery](troubleshooting.md#recover-a-file-transfer)

On the receiving computer, expand **Review names and sizes** before you decide. Search covers every page. **Accept** and **Decline** apply to the entire offer.

Check the countdown in **Sharing**. If the offer expires, ask the sender for a new one. Declining an offer leaves the receiving folder unchanged. Canceling after you accept can leave files that were already saved.

After verification, the receiving computer shows how many items it has processed. Each top-level file or folder counts once. If you resolve a name conflict, the count covers that round of choices. Wait for **Saved** to see which items reached the folder. The sender sees a waiting message until the receiver reports the result.

If a transfer times out or the connection drops after verification, check the receiving folder before you resend anything. The receiving computer can finish saving verified files even when it can no longer confirm this to the sender. Send only the items that are missing.

If a name is already taken, choose one of these for each item, then select **Apply choices** before the countdown ends:

- **Keep both** saves the new file with a number after its name. Existing files are never replaced.
- **Rename** uses the name you type. If you use an input method, finish the word first, then press Enter again to confirm the name.
- **Skip** leaves that item out.
- **Try same name again** uses the original name after you move or rename the existing item.

For a long list, **Find unresolved** takes you to a name that still needs a decision. **Keep all** and **Skip all** cover every page. If you already chose for some items, the buttons say **Keep remaining** and **Skip remaining**, and your choices and typed names stay. **Undo bulk choice** reverses the last group action.

Search a long results list by the original or saved name. Select **Not saved** to see skipped and failed items together. Select **Show files** to locate the first saved item in its original destination. When several items were saved, each has a **Show in folder** button that selects it under its final name. On Linux this needs a compatible file manager.

To keep another copy, use **Show in folder** or **Show files**, then copy the selected item in your file manager. With **Drag files between computers** on at the receiver, you can also drag **Drag to copy** from a completed transfer into a local folder. Releasing over Tetituts leaves the outgoing selection alone.

Selections expire after ten minutes. Select the items again to send another copy.

Closing the window usually keeps Tetituts running in the tray or menu bar. Launch Tetituts again to reopen the same profile, or use the tray icon. On Linux without a tray host, minimize the window to keep sharing. Closing it quits Tetituts.

### Drag files between Windows and macOS

1. Run matching versions on both computers. For Windows to Mac use Explorer on A and Finder on B. Reverse the roles for Mac to Windows. Connect them directly, allow sending files on A and receiving them on B, then place their screens side by side in **Workspace → Arrange displays** on A. Select **Apply**.
2. On A, open **Workspace → Devices**, select B, open **File shortcuts** and turn on **Drag files across screens**. On B, open **File shortcuts** for A and turn on **Let it drop files into open folders here**. Both switches start off. Turning on cross-screen drag turns off sending to the incoming folder at that edge.
3. On the Mac, check **Settings → System permissions**. Allow Accessibility to identify the Finder folder under the pointer and Input Monitoring to track dragging from Finder. If macOS asks to let Tetituts control Finder, **Automation → Finder** lets Tetituts read the folder of the exact window you drop into when Accessibility omits the folder address. Reopen Tetituts if macOS requests it.
4. Open a local folder in the receiving file manager. On A, use a local mouse or the shared pointer to drag a local file or folder through the shared edge. Keep the primary button held and continue moving past the edge. The original cursor stays on A. Follow the **+ Copy** pointer on B and release over empty space in the folder. Press **Esc** before release to cancel.
5. Review the destination and accept on B unless direct transfers are already accepted automatically. Check **Sharing** for progress and conflicts. A keeps the originals.

Repeat the setup with A and B reversed to enable both directions. Tetituts uses a separate file pointer on the adjacent display. Neither computer needs permission to control the other. Releases in other apps, virtual folders and network shares are unsupported. An unrecognized target cancels the copy. [Troubleshoot cross-screen dragging](troubleshooting.md#drag-between-windows-and-macos)

### Send files at a screen edge on Windows

1. In **Workspace → Arrange displays**, place the destination display against the appropriate side of this computer and select **Apply**. The two computers need a direct connection and file access. Mouse and keyboard control is optional.
2. On the sending PC, open **Workspace → Devices**, select the receiver and open **File shortcuts**. Turn on **Send files at the screen edge**. Check the side and receiving folder. The switch is off by default and applies to all shared edges with that computer.
3. In Explorer, drag local files or folders into the thin strip along that edge. Release on the strip to send a copy. Move away or press **Esc** before release to cancel. The originals stay in place. Check progress or cancel in **Sharing**. Tetituts can stay in the notification area.
4. On the receiving PC, accept the request. To skip future prompts from this computer, turn on **Accept its direct file transfers automatically** under **File shortcuts** for the sender. This covers manual sends too. The general **Accept files automatically** setting, if it is on, still applies to all computers with file access.

**Send immediately on contact, before release** starts a transfer as soon as you touch the strip. This option stays on for computers where you enabled edge sending in an older version. Turn it off to require release. Newly enabled edges wait for release.

This feature uses the receiver’s incoming folder. The **Drag files between computers** switch controls drops on **Home** and dragging saved copies out of **Sharing** independently. [Edge transfer troubleshooting](troubleshooting.md#send-at-a-screen-edge-on-windows)

## Settings

Switches and lists take effect as soon as you change them. The computer name, connection port and return shortcut have their own **Save** and **Cancel** buttons, so that a half-typed value is never used.

Choose a light or dark **Theme** in **Settings → General**. **System** follows your operating system.

**Get help** next to a problem opens the matching part of the [troubleshooting guide](troubleshooting.md) inside the app. It works offline and matches your version.

### Experimental features

Open **Settings → Advanced** and turn on the options you need. They start off in a new profile. Open **Unavailable features** for any build or desktop requirements.

- **Bluetooth** uses Bluetooth LE. Turn it on at both computers and allow Bluetooth access. Select **Open Bluetooth in Connect a computer** on both, then **Find computers** on one of them. Compare the codes before you pair.
- **Drag files between computers** works inside Tetituts on macOS, Windows, X11 and Wayland. Turn it on to drop files or folders on a computer on **Home**. Dropping on a recipient in **Sharing** always opens a review. On the receiving computer, turn on the same switch to drag a saved item from **Sharing** into a local folder. To drag directly from Explorer to Finder or back, use the [cross-screen settings](#drag-files-between-windows-and-macos).
- **Wayland** requires a Linux Wayland session. Select **Restart Tetituts** after you change it. Your desktop can ask separately to receive input and to control other computers. Review each request and check the status under the switch. To try again, select **Request remote input access** to receive input or **Retry input capture** in **Settings → Mouse & keyboard** to control another computer. File transfers stay available when input or clipboard access is denied.

[Bluetooth, Wayland and tray troubleshooting](troubleshooting.md#bluetooth-wayland-and-the-tray)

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

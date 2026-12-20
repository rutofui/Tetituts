# Getting started with Tetituts

[Download and verify](#download-and-verify) · [Pair computers](#pair-computers) · [Shared pointer](#shared-pointer) · [Clipboard and files](#clipboard-and-files) · [Test builds](#getting-a-test-build) · [Updates](#update-or-switch-builds)

## Download and verify

Use the **same version on every computer**. Open [GitHub Releases](https://github.com/rutofui/Tetituts/releases) and find **Choose your download** in the release notes. The unsigned alpha focuses on mouse and keyboard control, clipboard text and file transfers over a LAN between macOS and Windows x64 computers. [Physical validation is pending](matriks-kemampuan.md), including for these core features. Linux support is experimental.

Download the installer and `SHA256SUMS.txt` from the same release. In the download folder, run the command for your platform, substituting the actual filename for `<file>`. Compare the result with the matching line in the checksum file before installing.

- **Windows PowerShell** — `Get-FileHash <file> -Algorithm SHA256`
- **macOS** — `shasum -a 256 <file>`
- **Linux** — `sha256sum <file>`

A matching hash checks the download. The current alpha installers lack production signatures.

### Install on your platform

- **macOS** — Open the universal DMG and copy Tetituts to Applications. The app uses an ad hoc signature and lacks Apple notarization. Allow Local Network access for discovery. For keyboard and mouse control, check **Settings → System permissions** on each Mac. File sharing alone does not require input access.
- **Windows x64** — Run the setup EXE. Windows may report an unknown publisher. Tetituts requires WebView2.
- **Linux x64** — Make the AppImage executable and launch it, or install the Debian package with your package manager. Linux support is experimental. Tetituts detects your desktop session. For Wayland, [enable the backend](#experimental-features) in Settings.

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

The 60-second window controls when a new request can arrive. Once both screens show a code on current builds, A has up to two minutes to choose features. B gets up to two minutes to review them once the request arrives. Either person can decline at any time before confirming.

To pair without granting access, select **Pair only** and confirm with **Codes match · Pair only** on both computers.

**When pairing again**, each computer starts with its own saved permissions. If B remembers A, compare **Requested now** with **Saved on this computer**. Change the selections as needed and check the summary before confirming. Choosing **Pair only** clears all selections on that computer.

Removing permission to send or receive files clears that device’s **Quick file transfers** options for that direction. You can turn them on again in **Devices**. If you allow receiving files again, the global **Accept files automatically** setting still applies.

Closing the waiting dialog after you confirm keeps pairing in progress. If you change this device’s permissions or choose **Forget device** while it waits, Tetituts cancels the earlier request. Start again if you still want to pair.

If discovery misses a device, choose **More connection options → [Connect by address](troubleshooting.md#connect-two-computers)** on Home or use [an existing Tailscale network](../desktop/TAILSCALE.md). Enable **Connect automatically** for a paired computer to reconnect when it becomes reachable.

## Mouse and keyboard

Choose **Mouse & keyboard** when pairing. On builds with a guided trial, the arrow marks the active part of the edge. Follow it across and use the reverse arrow to come back. If you get stuck, choose **It didn’t work**, release any keys and mouse buttons, and try again. You can also choose **Finish later**. If control is unavailable, check **Settings → General → Control other devices** on the source and allow control on the receiver.

On a Mac, open **Settings → System permissions**. Allow **Accessibility** to receive control. To control another computer or use Shared pointer, allow both **Accessibility** and **Input Monitoring**.

If the layout differs from your desk, choose **Change position** after pairing or open **Workspace → Arrange displays**. With two connected computers and one detected display each, choose **Left**, **Right**, **Above** or **Below** for the other computer. For other layouts, drag the screens into place. Choose **Apply** to save the arrangement for these displays. [Switch between arrangements](troubleshooting.md#switch-between-display-arrangements)

Cross a connected edge to switch computers, or select the computer on **Home** and choose **Control**. The outlined computer receives input. Choose **Return to this computer** to come back. The receiver can choose **Take back control**. [Regain control](troubleshooting.md#regain-control-of-this-computer)

## Shared pointer

**Experimental.** On macOS and Windows you can use a single visible cursor. Any participating mouse or trackpad moves it, and each keyboard types on the computer that shows it. This mode is off by default and works independently of the classic controller role.

1. Pair each participating computer with every other one and allow control in both directions. If the pairing dialog shows **Shared pointer · Experimental**, expand it to choose **Shared pointer** in place of **Mouse & keyboard**. This choice requests permission. Each computer still controls whether the mode is enabled.
2. Turn on **Settings → General → Share one pointer across devices** on each computer.
3. Move a mouse to choose the starting computer. Follow the edge shown for the screen that currently holds the pointer. You can also choose **Bring pointer here** to bring the cursor back.

[Shared pointer limits](matriks-kemampuan.md#shared-pointer-mode)

## Clipboard and files

Selecting **Clipboard** on A and approving it on B lets you copy text on A and paste it on B. For the reverse direction, open **Workspace → Devices** on both computers. Let A read B’s clipboard and let B write to A’s clipboard. A controller is optional. Check the scope or pause sharing in **Sharing**. [Clipboard permissions](troubleshooting.md#clipboard-sharing)

If **Home** shows arrows, read them from this computer's perspective. **A → B** sends from A to B, **A ← B** receives from B and **A ↔ B** allows both directions. They describe text permissions for connected devices. Check the destination by pasting a harmless sample. **Idle** means no eligible text exchange is available. **Paused** keeps new copies local, including after you resume. On builds without arrows, check each device in **Sharing**.

For manual file offers, choose the recipient explicitly before sending. Check progress and resolve conflicts in **Sharing**. [Recover a file transfer](troubleshooting.md#recover-a-file-transfer)

To keep sharing when the window closes, use the macOS menu bar or Windows notification area. On a Linux desktop without a system tray, closing the window quits Tetituts.

### Drag files between Windows and macOS

1. Run this preview on both computers. For Windows to Mac use Explorer on A and Finder on B. Reverse the roles for Mac to Windows. Connect them directly, allow sending files on A and receiving them on B, then place their screens side by side in **Workspace → Arrange displays** on A. Choose **Apply**.
2. In **Workspace → Devices → Permissions and settings → Quick file transfers**, enable **Drag files across screens to …** on A for B. On B, enable **Let … drop files into open folders** for A. Both switches start off. Turning on cross-screen drag turns off immediate edge sending for that direction.
3. On the Mac, check **Settings → System permissions**. Allow Accessibility to identify the Finder folder under the pointer and Input Monitoring to track dragging from Finder. If macOS asks to let Tetituts control Finder, **Automation → Finder** lets Tetituts read the folder of the exact window you drop into when Accessibility omits the folder address. Reopen Tetituts if macOS requests it.
4. Open a local folder in the receiving file manager. On A, use a local mouse or the shared pointer to drag a local file or folder through the shared edge. Keep the primary button held and continue moving past the edge. The original cursor stays on A. Follow the **+ Copy** pointer on B and release over empty space in the folder. Press **Esc** before release to cancel.
5. Review the destination and accept on B unless direct transfers are already accepted automatically. Check **Sharing** for progress and conflicts. A keeps the originals.

Repeat the setup with A and B reversed to enable both directions. Tetituts uses a separate file pointer on the adjacent display. Neither peer needs permission to control the other computer. Releases in other apps, virtual folders and network shares are unsupported. An unrecognized target cancels the copy. [Troubleshoot cross-screen dragging](troubleshooting.md#drag-between-windows-and-macos)

### Send files at a screen edge on Windows

1. In **Workspace → Arrange displays**, place the destination display against the appropriate side of this computer and choose **Apply**. The two computers need a direct connection and file permissions. Mouse and keyboard control is optional.
2. On the sending PC, open **Workspace → Devices → Permissions and settings** for the receiver. Under **Quick file transfers**, enable **Send files at the screen edge**. Check the side and receiving folder. The switch is off by default and applies to all shared edges with that device.
3. In Explorer, drag local files or folders into the thin strip along that edge. **The transfer request starts on contact, before you release the mouse.** Release there. The originals stay in place. Check progress or cancel in **Sharing**. Tetituts can stay in the notification area.
4. On the receiving PC, accept the request. To skip future prompts from this specific computer, turn on **Automatically accept direct file transfers** for the sender in **Devices**. This covers manual direct sends too. The global **Accept files automatically** setting, if enabled, still applies to all permitted devices.

This feature uses the receiver’s incoming folder. The experimental **Drag files between devices** switch below controls drops inside Tetituts independently. [Edge transfer troubleshooting](troubleshooting.md#send-at-a-screen-edge-on-windows)

## Experimental features

Shared pointer, Broadcast, Bluetooth LE, Wayland and drag and drop are unverified on physical devices. [Shared pointer](#shared-pointer) lets multiple computers move one cursor. **Broadcast** sends keyboard or mouse input to selected computers at once. Check the recipients before starting.

For the following three options, open **Settings → General → Experimental features**, choose the features you need and save. New profiles start with all three off. The available switches depend on the build, operating system and desktop session.

- **Bluetooth LE** on macOS, Windows and Linux. Enable it on both computers, allow Bluetooth access and open the receiver’s pairing window. Choose **Settings → Network → Bluetooth → Find devices** on the other computer. Compare the six digits before pairing. Saving the switch starts or stops Bluetooth without a restart.
- **Drag files between devices** on macOS, Windows, X11 and Wayland. Drop files or folders onto a computer in **Home** or **Sharing**, check the destination and choose **Send files**. The receiver can enable the same switch and drag a saved item from **Sharing** into a local folder to make a copy. These are separate gestures.
- **Wayland** in a Linux Wayland session. Save, choose **Restart Tetituts** and respond to the desktop permission prompts. Check input and clipboard availability under the switch. File transfers still work when the desktop denies input or clipboard access.

[Experimental feature troubleshooting](troubleshooting.md#experimental-features)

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

Test packages require manual updates. On macOS and Windows releases that include the updater, check **Settings → General → App updates**.

[Upgrade recovery](troubleshooting.md#change-builds-or-recover-from-an-upgrade) · [Release and update setup](../desktop/packaging/README.md#desktop-releases-and-updates) · [Back to Tetituts](../README.md)

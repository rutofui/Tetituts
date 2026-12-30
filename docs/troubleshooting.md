# Troubleshooting Tetituts

Tetituts shows this guide under **Help** in the main window, so it also works without an internet connection. Each problem has its own heading.

## Connect two computers

Open Tetituts on both computers and select **Connect a computer** on each. When the other computer appears in the list, select **Connect** next to its name. Doing this on one side is enough. For the full steps, see [Pair computers](getting-started.md#pair-computers).

### The other computer doesn’t appear in the list

Check that Tetituts is open on both computers, that both show **Connect a computer**, and that they use the same Wi-Fi or wired network. Then select **Search again**. Discovery can fail when a Wi-Fi network isolates its devices or blocks multicast.

If it still doesn’t appear, connect by address. On the other computer, look under **Local addresses** in **Connect a computer**. On this computer, enter that address under **By address** and select **Connect**. The other computer’s listening port must be reachable.

### The connection timed out before a code appeared

Check that both computers are awake and on the same network. Select **Connect a computer** on the other computer, then select **Connect** here again. If it still times out, enter the other computer’s current address and select **Check connection**.

### A Windows PC is listed but the connection times out

Check the active Windows Firewall profile on the PC. On a trusted network, allow the other computer to reach Tetituts on the configured TCP port. The default is 24832. Discovery also uses UDP port 5353. Then select **Check again** on the computer that connects.

### This computer isn’t accepting requests

A computer accepts requests for 60 seconds after you select **Connect a computer**. Select **Accept requests for 60 seconds** to start again. If incoming connections are off, turn on **Accept incoming connections** in **Settings → Network**. You can still connect to a computer in the list while this one isn’t accepting requests.

### Check connection reports an unconfirmed identity

A computer answered, but its identity doesn’t match a computer you paired. Check the address and finish any open pairing first. For a new computer, connect and compare the codes on both screens. Checking a connection never grants access.

### A connection check ended without a result

Check the address on the other computer, then select **Check again**. The new check replaces the previous one.

### The address changed after I plugged in a cable

Wait a few seconds for **Local addresses** to update. Use the address on the same network as the other computer. A direct cable works without an internet connection.

### Tailscale is running but Tetituts can’t connect

Select **Check connection** with the other computer’s Tailscale address and its Tetituts port. Check the firewall and the tailnet rules for that port. A successful Tailscale ping doesn’t show that Tetituts can connect. See [Tailscale diagnosis](../desktop/TAILSCALE.md).

### I installed v0.1.33-alpha

That version pairs differently. Follow [pairing in Devices](getting-started.md#v0133-alpha-and-pairing-in-devices), compare the codes and select matching access on both computers.

## Pairing codes and requests

Both screens must show the same six digits. The computer name in the request is not verified, so the code is the only proof that you reached the right computer.

### The codes differ, or I didn’t expect the request

Select **Codes don’t match**, or **Decline** if you’re already choosing access. Then select **Connect a computer** on both computers and compare the new code.

### We both selected Connect

Check the computer name and compare the six digits. One screen asks what to share. Choose there first, then review the request on the other screen. If both screens keep waiting, decline one request and compare the code that remains.

### “Waiting for request…” stays on the screen

The other person is still choosing what to share. When their request arrives, review it and turn off anything you don’t want before you select **Allow and pair**. If **Reload request** appears, select it. You can always decline.

### The 60 seconds ended while the code was on the screen

Continue with the open dialog. Each person has up to two minutes to decide. If the code itself expires, start again and compare the new code.

### No code appears

After 25 seconds, Tetituts checks the connection. If **Check pairing status** appears, select it. This reads the current status and doesn’t send another request. A message about an **Earlier pairing** belongs to a separate request. Always check the name and code in the current dialog.

### The pairing code is unavailable

Select **Reload pairing code**. If the code still doesn’t appear, select **Stop** and start again when that request ends. If a different code appears, compare all six digits again.

### No attempts are left

If a code is still on the screen, finish reviewing it first. Otherwise start again only if you recognize the other computer. Select **Connect a computer** on both computers and compare the new code.

### Tetituts couldn’t confirm the pairing request

Look for the other computer in **Devices** on both computers. Finish any open code comparison. If they still aren’t paired, connect again and compare the new code.

### Pairing status is unavailable

If you started the request, select **Connect** again when the connection recovers. If you were receiving a request, reopen Tetituts and check **Devices** first. Compare only the code that both screens show now.

### Tetituts couldn’t confirm the decline

Select **Stop** next to the countdown in **Connect a computer** to stop accepting requests. If the dialog is still open, reload the code and decline again.

### The dialog reopened after I closed it

Tetituts couldn’t send your decision. Your choices are still selected. Check that both screens still show the same code, then confirm again or decline.

### The requested access differs from what I saved

Check the selection and the summary in the dialog. Select **Pair without access** to pair without sharing anything, or select only what you want to allow. If the saved access changed while you compared codes, check the code again before you decide.

### Pairing stopped after an access change

A newer approval, a changed access setting or **Forget computer** cancels an earlier request for that computer. Check its access in **Devices**. Start again only if you still want to pair.

### Tetituts couldn’t save the pairing

Check the free disk space and the write access to the Tetituts profile on the computer that shows the error. Check **Devices** on both computers before you try again. One computer may already have saved its own choice.

## A computer stays offline or disconnects

Pairing stays in place while a computer is offline. In **Workspace → Devices**, select **Manage** next to the computer to see its access, connection and last error.

### A paired computer stays offline

Check that Tetituts is open on the other computer. Under **Connection and keyboard**, check that **Connect automatically** is on and read the previous error. If the other computer changed its port, reconnect with the new port. You can change this computer’s port in **Settings → Network**. **Forget computer** removes the pairing and all access, so use it only when you want to pair again.

### Tetituts keeps using Tailscale or Bluetooth on the same Wi-Fi

Open **Workspace → Devices** to see the active connection and any routes on standby. Turn on **Connect automatically** on both computers. Leave Bluetooth enabled on both if you want it as a backup. A route appears under On standby after Tetituts has verified the other computer and received a reply.

Tetituts compares round-trip time, variations in delay and missed replies. It prefers LAN when performance is similar. Allow several replies after a network change. Tetituts waits for remote control, a drag or a transfer to finish before making an optional switch. A link that keeps dropping gets more time to settle.

If the active connection fails, Tetituts can use a working standby immediately after detecting the loss. If none is ready, it tries the other addresses and continues automatic reconnection. Control returns locally on a lost session. Check any interrupted transfer before sending it again. **Disconnect** still stops automatic connections on this computer.

Update both computers to keep several connections open together. With an older version, Tetituts can still reconnect through another saved address and check for a faster IP connection while using Bluetooth.

### The other computer went to sleep while it was connected

A connection alone doesn’t keep a computer awake. Windows and Linux stay awake while files are moving and for ten minutes after remote mouse or keyboard input. After that, the sleep settings of that computer apply. A Mac always follows its own sleep settings. Wake the computer with its own keyboard or mouse. To reach it at any time, choose a longer sleep time in its system settings.

### The last error says a control request wasn’t answered in time

The connection was working, but one of the computers was too busy to confirm control. Tetituts returns the mouse and keyboard to their own computer and reconnects. If it happens often, look for an app that keeps the processor full on either computer.

### Tetituts couldn’t confirm a connection change

Tetituts checks the connection after five seconds without an answer. Check both computers before you reconnect or disconnect again.

### Incoming connections can’t start

In **Settings → Network**, check the port and whether **Accept incoming connections** is on. The same page lists the addresses other computers can use to reach this one. **Retry listening** uses the saved port. For Bluetooth, **Retry incoming connections** keeps the network port as it is. Wait for the status to update before you retry.

## Access and saved changes

Access is saved on the computer that grants it. The access table on a computer’s page in **Devices** shows both directions. To change what the other computer allows, open **Devices** there.

### An access change couldn’t be saved

Look for the message next to the setting on the computer’s page in **Devices**. A change that worked for another computer or another setting doesn’t confirm this one. Retry only the change you still want.

### An access change couldn’t be confirmed

Select **Check again** on the computer’s page. This reads the saved values. The switches stay unavailable while an earlier save may still finish. Wait for the latest values and review them before you change anything. If you wanted to remove access, keep the computers disconnected until you can check the change.

### A computer still appears after Forget computer

It may still have access. Select **Disconnect** if it’s available. Select **Check again** if the list couldn’t be verified. If saving failed, check the free disk space and write access. If the computer is still paired, open its page and select **Forget computer** again.

### A setting can’t be loaded or confirmed

If **Settings** doesn’t load, select **Reload settings**. Switches apply immediately. The computer name, the connection port and the return shortcut each have their own **Save** button. If a save takes more than five seconds, Tetituts reads the saved value again. A switch then shows the last saved value, and your text stays in the field so you can try again. Select **Check again** to read the value once more.

## Mouse and keyboard control

You can start control from the computer list, from **Home**, or by moving the pointer across a shared screen edge.

### Connected, but the pointer or keyboard stays on this computer

For one-way control, turn on **Control other computers** in **Settings → Mouse & keyboard** on the computer you control from. On the other computer, allow mouse and keyboard control in **Devices**. For **Shared pointer**, turn it on and allow control on both computers. On a Mac, check [system permissions](#system-permissions). On Windows, test in a normal window first. Windows that run as administrator can refuse input.

### The pointer crosses at the wrong place or sticks at an edge

In **Workspace → Arrange displays**, select **Show monitor numbers**. Check the monitors, their orientation and their scale on both computers. Place the screen edges together and select **Apply**. Then cross near the middle of the shared edge.

### The pointer moves to another computer when I don’t want it to

Move through the connected edge in one continuous motion. Tetituts checks for a short, steady push beyond the edge so you can still click a scrollbar or a close button. If the pointer slides along the edge while the other computer responds, it enters at the latest position. Pull back to cancel a pending crossing. Clicking or switching between the local mouse and a remote mouse restarts the push. After a connection returns or you unlock the computer, make a fresh push. On Wayland, and when you return from one-way control, the pointer still crosses at once.

The computer that shows the pointer decides when to cross, so use the same version of Tetituts on all your computers. If you often work along that edge, open **Workspace → Arrange displays**, move the other computer to another side or line up a shorter part of the edge, then select **Apply**.

Between two Macs, macOS can also move the pointer. In **System Settings → Displays → Advanced**, turn off the options under **Link to Mac or iPad**.

### Control stopped after an access or system change

Check the [system permissions](#system-permissions) on both computers. On the controlling computer, open **Settings → Mouse & keyboard** and select **Retry input capture** if it appears. On a Mac, restart Tetituts if macOS asks you to.

### Control doesn’t start from a button on Wayland

Start from a connected edge. Place the screens together in **Workspace → Arrange displays**, select **Apply**, then cross the shared edge. To start Broadcast, start an input session this way first. If capture is unavailable, see [Wayland](#wayland).

### A drag still looks active after control ends on Wayland

Release the mouse buttons. On the computer that was controlled, move the pointer slightly with its own mouse or touchpad and don’t click. Some apps on KDE process the release only after the next movement. Check where the item ended up before you try again. If access has closed, select **Request remote input access** in **Settings → Advanced** when you’re ready.

### Broadcast doesn’t start

Each receiving computer must allow mouse and keyboard control and **Broadcast** for this computer. Review both in **Devices** on the receiving computer. Allow control only for a computer that should operate it. Broadcast also needs **Control other computers** to be on here.

### Broadcast keeps starting or stopping

If a computer loses access or its selected display disappears or is replaced, that computer leaves Broadcast. The others can keep receiving input. Check **Receiving input** before you continue. To include the computer again, stop Broadcast, check its access and select its display again.

Select **Cancel Broadcast** while Tetituts waits for a start confirmation. Wait until one broadcast ends before you start another. If **Stop not confirmed** appears, check the other computers and try to stop again. Don’t type anything sensitive until Broadcast ends.

## Regain control of this computer

Use the button at the top of the window or in the Tetituts menu bar or tray:

- **Take back control** ends control by another computer.
- **Return to this computer** ends your control of another computer.
- **Bring pointer here** moves a shared pointer to this computer.
- **Stop Broadcast** ends input to several computers.

You can also use the return shortcut. Change it in **Settings → Mouse & keyboard**.

### The return shortcut doesn’t work

Another app may use the same keys. Use the button at the top of the window. Then open **Return shortcut** in **Settings → Mouse & keyboard**, select **Record shortcut**, press other keys and select **Save**. If recording doesn’t pick up a key, choose the keys from the lists below it. If Tetituts reset the shortcut after you changed computers or desktop sessions, use **Ctrl + Alt + Shift + Esc**, or **Ctrl + Option + Shift + Esc** on a Mac.

On a computer that receives input on Wayland, the shortcut works while the Tetituts window has keyboard focus. If the desktop reserves the keys, select **Take back control** or use the shortcut on the controlling computer. After you take back control, wait two seconds before you cross an edge again.

### The current status is unavailable

Select **Return control here**. Tetituts then asks to return control, end incoming control or stop Broadcast, depending on the last known session. A request alone doesn’t confirm that control has returned, so check both screens. If the message stays, select **Retry connection**. The return shortcut on the controlling computer still works.

### Several computers share one pointer

**Take back control** ends every incoming session. **Bring pointer here** only moves the pointer. The bar at the top lists the computers that send input.

### Control is paused on a locked computer

On Linux and macOS, remote input is paused while the desktop is locked or while Tetituts waits for the session status. Unlock the desktop. On Linux, a missing login session (logind) or an interrupted system bus can keep it paused. Tetituts retries automatically.

### The Windows pointer disappeared after a forced exit

While input capture is running, a second Tetituts process can restore the pointer if the main process stops unexpectedly. If both stopped and the pointer is still invisible, reopen Tetituts in the same Windows session. If necessary, apply your pointer scheme again in Windows Mouse Properties.

## System permissions

Open **Settings → System permissions** to see what the system still needs. Each permission is only needed for the feature it names. On Windows and Linux this page is hidden when nothing needs your attention.

### Control doesn’t work on a Mac

Allow **Accessibility** to let other computers control this Mac. Allow **Input Monitoring** to control other computers from this Mac, and on every Mac that uses **Shared pointer**. Both are in **System Settings → Privacy & Security**. Select **Open settings** next to a permission to go there, then restart Tetituts so that macOS applies the change.

### The permission is on but control still doesn’t work

After enabling the permission, restart Tetituts once and select **Check again**. If access is still missing, select **Show app in Finder** to locate the running copy. In **System Settings → Privacy & Security**, open the permission that still needs attention. If an older Tetituts entry is in the way, select only that entry and use **−**. Use **+** to add the copy shown in Finder, turn it on and reopen Tetituts when macOS prompts you. Leave permissions marked **Granted** alone.

### No computers appear on a Mac

Check **Local Network** in **System Settings → Privacy & Security**. macOS doesn’t report this permission to apps, so Tetituts can’t show whether it’s on.

### The clipboard asks every time on a Mac

Allow Tetituts under **System Settings → Privacy & Security → Paste from Other Apps**.

### Linux keeps waiting for the desktop

Return to your desktop and unlock it. If sharing stays paused, check that the system login service (logind) is running and can identify your session.

## Clipboard sharing

Tetituts shares plain text up to 1 MiB, and files or folders. It doesn’t share images or formatting. For text from A to B, A must let B read its clipboard, and B must let A write to its clipboard. Text sharing works without a controlling computer. **Sharing** lists the allowed directions for each computer.

### Copied text doesn’t arrive

Check that both computers are connected and that access is on in both. Use the same version of Tetituts on both. Then copy the text again. Text you copied before you connected, before you allowed access or while sharing was paused stays on this computer. To share it anyway, open **Sharing** and select **Send clipboard to** followed by the computer’s name.

### Clipboard sharing shows Idle or Paused

**Idle** means that no connected computer can use the clipboard right now. Check the connection and access in **Sharing**. **Paused** means that new copies stay on this computer, even after you resume. A screen lock can also pause sharing. After you unlock the desktop, wait for the status to update and copy again.

### The clipboard status is unknown

A pause or resume request may still be in progress. Tetituts checks after five seconds. Select **Check status** to read the status again. This doesn’t repeat the request or send your clipboard. Don’t copy sensitive text until you see **Sharing paused**.

### Copied files don’t arrive

Files are sent only when you select **Send clipboard to**, or when a controller’s pointer moves to the other computer. Both computers also need file access. Wait for **Ready to paste**. Over Bluetooth, a relayed Tailscale connection or an unconfirmed route, each file can be up to 5 MiB. Use the local network for larger files.

### Receiving text timed out

Your clipboard is unchanged. Check that both computers are connected and copy again on the other computer.

### The receipt wasn’t confirmed

The other computer may already have the content. Check its clipboard before you send again.

### The other computer didn’t accept the clipboard

Check the access for both directions in **Sharing** and use the same version of Tetituts on both computers.

### Passwords aren’t shared

Content that a password manager marks as concealed is never shared.

### Two computers copied at the same time

Two directly connected computers settle on the same copy. Copy again on either computer to replace it.

### The computers aren’t paired with each other

They share a clipboard only through a controlling computer that is paired with both, when its pointer moves to the destination. Check the access on that computer.

## Recover a file transfer

Open **Sharing** to see transfers that need an answer, transfers in progress and the history. Expand the item list before you accept. A new offer needs its own answer, even when it uses the same name.

### The message about an incoming file disappeared

Open **Sharing**. While the offer is waiting, check the sender and the files, then select **Accept** or **Decline**. If the offer expired, ask the sender to send it again.

### The offer expired

Check **Sharing** on both computers. A late confirmation can still have saved files. If something is missing, check the destination and send only those items.

### The offer wasn’t confirmed

Select **Check transfers** and look for the recipient and the files. The offer may have reached the other computer. **Clear selection** lets you choose other files. It doesn’t cancel the transfer.

### The recipient declined

Ask the other person whether they want the files before you send again.

### Checking or preparing takes a long time

Tetituts checks the source files before it sends an offer. After the other person accepts, it creates folders and empty files at the destination. The item count includes nested files and folders. Keep both apps open. You can still select **Cancel transfer**.

If the destination takes too long, check that the folder is writable and that the drive has free space. If the drive is slow, choose a local folder or send smaller batches.

### A folder with many small files seems to stop

The receiving computer checks each file as it saves it. On Linux, the progress can advance by several files at once. Keep both computers awake and check **Sharing** for the result before you send the folder again. If it keeps timing out, update Tetituts on both computers and on a controller that forwards the files.

### The connection dropped during a transfer

Keep Tetituts open on both computers and restore the connection. A direct transfer can continue for 120 seconds by default. If it’s marked as failed, send it again. Restarting Tetituts ends a transfer that is waiting to continue.

### There isn’t enough disk space

On the receiving computer, open **Sharing** and check the saved count. The **Not saved** filter shows unfinished, skipped and failed items. **Show files** opens the copies that were saved. Free up space or choose another **Destination folder** in **Settings**. Send only the items you still need.

### A file is too large for the connection

Over Bluetooth, a relayed Tailscale connection or an unconfirmed route, each file can be up to 5 MiB. Connect both computers to the same local network, then send the file again.

### Too many transfers are waiting

Up to 16 transfers can wait for their turn. Open **Sharing**, wait for one to finish or select **Cancel transfer** for one you no longer need. Then send the files again.

### Some items were skipped

Tetituts doesn’t send symbolic links or special files. Select the original files instead.

### The source files changed

Finish editing or downloading the files on the sending computer. Then select them again and send a new offer. A changed file can’t continue from an earlier copy.

### A name already exists

Open the transfer in **Sharing** and select **Resolve names**. Keep both, rename or skip each item, then select **Apply choices**. Existing files are never replaced. Check the saved count before you treat the transfer as complete.

### Two selected items have the same name

Remove one item from the selection or send it separately. Names that differ only in upper and lower case, or in how an accented character is stored, also count as the same name. Searching the list doesn’t change what is sent.

### The destination needs to be selected again

The connection, the controller or the receiving folder changed. Check the folder in **Sharing**, select the computer again and confirm.

### The files can’t be saved safely

Choose a writable folder on a local drive in **Settings**. On Windows, the drive must support alternate data streams, because Tetituts marks received files as coming from another computer. Then send a new offer.

### The other computer reported an error

Check **Sharing** on that computer. An older version on either computer can limit the details you see here.

### An empty folder named .tetituts-s2 was left behind

A crash during a transfer can leave an empty folder named `.tetituts-s2-` followed by 32 characters in the destination. An upgrade can also move old records to a folder named `staging-ledger.quarantine-…` and keep the transferred files. Quit Tetituts in every profile that uses the folder before you look at it. Remove a single folder only if it belongs to your transfer and is empty. Don’t delete by name pattern, because another profile may still use a folder like it.

## Drag between Windows and macOS

Hold a file from Explorer or Finder, cross the shared edge and release it over an open folder on the other computer. In these answers, A is the computer you drag from and B is the computer you drag to.

### The request starts too soon

On A, open the page of B in **Devices**. Under **File shortcuts**, turn on **Drag files across screens** and turn off **Send files at the screen edge**.

### The copy label appears only on A

Keep the mouse button down and move past the shared edge. The file pointer then appears on B. If you use B’s mouse to drag a file stored on A, turn on **Shared pointer** on both computers. Use the same mouse from press to release. Touching the edge without moving further cancels the drag.

### No file pointer appears on B

Allow files in the right direction. On B, open the page of A in **Devices** and turn on **Let it drop files into open folders here** under **File shortcuts**. On A, apply an arrangement in which the displays share an edge. Drag a local file from Explorer or Finder.

### Dragging from Finder stops at the edge

Open **Settings → System permissions** on the Mac, allow **Input Monitoring** and restart Tetituts.

### Finder doesn’t accept the drop

On the receiving Mac, check **Accessibility** and **Automation → Tetituts → Finder** in **System Settings → Privacy & Security**. Open a normal local folder and release over empty space. Protected folders can need their own macOS permission.

### The pointer disappears without a transfer

Starting another drag cancels any previous drag that is still waiting for a folder. If you already released the button, check **Sharing** for an existing transfer before dragging the same file again.

Bring the destination folder to the front before you drag. Release with the tip of the arrow over empty space inside the folder, away from the toolbar, the sidebar and other files. The copy is cancelled if another window covers the folder. Virtual views, network folders and shortcuts aren’t supported. Press **Esc** before you release to cancel.

### A request is waiting on B

Open **Sharing** on B, check the destination and accept. To skip this for a computer you trust, turn on **Accept its direct file transfers automatically** on its page in **Devices** on B. This also covers files sent in other ways.

## Send at a screen edge on Windows

Drag a file to the strip at a shared edge and release it to send a copy to the incoming folder of the other computer.

### No strip appears

On the sending computer, open the other computer’s page in **Devices**. Allow files to it. On the receiving computer, allow files from this one. Then turn on **Send files at the screen edge** under **File shortcuts**. The computers must be connected directly and their displays must share a side in the applied arrangement. A shared corner isn’t enough.

### The strip appears but nothing is sent

Drag a small local file from Explorer with the left mouse button and release it over the middle of the strip. Moving away or pressing **Esc** cancels. Network files, virtual items, text and move-only drags are excluded. To check the connection itself, send the file from **Sharing**.

### The file was sent before I released it

Turn off **Send immediately on contact, before release** under **File shortcuts**. You can cancel a transfer in **Sharing**, but **Esc** can’t undo copies that were already saved.

### The receiving computer still asks

Automatic acceptance is a separate choice on the receiving computer. Open the sender’s page in **Devices** there. The choice covers only direct transfers from that computer.

## Switch between display arrangements

Place the other computer on the side where the pointer should cross, then select **Apply**. Tetituts saves one arrangement for each combination of displays. When you connect the same displays again, **Display profile restored** appears. This also works when the displays change on the other computer.

### A new display combination appears

Check the monitor numbers and apply the arrangement you want. A different dock, port or driver can give the same display a new identity. Choose **Extend** in the system settings to use two screens separately. Changes to resolution, scale or rotation keep the saved arrangement.

### The save wasn’t confirmed

Tetituts checks the saved arrangement after five seconds. Select **Check saved layout** to check again, or **Keep editing** to continue with your draft. The earlier save may still finish. Review the positions before you apply again.

### The displays changed while I was editing

Your draft stays in the editor. **Reload latest layout** discards it. To keep it when the same displays are still available, select **Replace latest with my draft**, review the positions and select **Confirm replacement**. If you connected another monitor or changed the scale, reload first. If the original displays come back, you can still select **Apply**.

### The editor can’t load the displays

Select **Reload displays**. If a preview stops responding, select **Check again**. This refreshes the crossing edges and doesn’t move a screen.

### Displays with the same name are mixed up on Linux

When a driver doesn’t give a unique name, Tetituts uses the position to tell displays apart. Check the arrangement once after you move them in the system settings.

### An old arrangement is gone

Each profile keeps up to 24 recent combinations in its `layout.json` file and drops the oldest one at the limit. Paired computers share only the active arrangement. Older versions can drop the saved list when they write the file.

## Bluetooth, Wayland and the tray

Bluetooth, Wayland and file dragging are in **Settings → Advanced**. **Support status** there lists what this version or system doesn’t support. “Not yet verified on real computers” means that the feature has no complete [test record](matriks-kemampuan.md) yet.

### Bluetooth finds no computers

Turn on Bluetooth in the system and in **Settings → Advanced** on both computers. Open **Connect a computer** on both, then select **Find computers** under **Bluetooth** on one of them. If one computer can search but can’t receive, search from that computer. On Linux, check that BlueZ is running and that the adapter has power.

### Bluetooth stopped working

If the computers moved apart, bring them back within range and leave Tetituts open on both. On the computer that started the Bluetooth connection, check **Connect automatically** in **Devices → Connection and keyboard**. After a failed connection, Tetituts searches briefly in the background and retries when the paired computer returns. You can leave **Connect a computer** closed. If you selected **Disconnect**, select **Reconnect** to resume.

If the adapter was off, turn it back on or plug it in. If Bluetooth still shows an error, select **Retry incoming connections** on the receiving computer and **Find computers** on the other one. Turning off Bluetooth in Tetituts closes Bluetooth connections and keeps the pairings.

### The pointer lags over Bluetooth

Check the route and round-trip time in **Devices**. When Windows 11 initiates a Bluetooth connection, Tetituts asks for a shorter interval between radio transmissions. Windows may keep the default interval. A shorter interval can use more power and leave room for fewer simultaneous Bluetooth connections. The request ends when the link closes.

To keep a Windows session on Bluetooth, first enable Bluetooth in Tetituts on both computers. Return control to Windows and quit Tetituts from the tray. Press the Windows key and R together and run `"%LOCALAPPDATA%\Tetituts\tetituts-desktop.exe" --bluetooth-control`. Check the route in **Devices**. This option applies to all connections on this computer for that launch. Start Tetituts normally to use the saved network routes again.

### Control returns to this computer during a Bluetooth transfer

Check **Sharing** before sending the file again. A transfer can continue after keyboard and mouse control returns to this computer. Update Tetituts on both computers so they can limit how much data waits on the radio. If control still drops, move the computers closer together or use the same local network for the transfer.

### Wayland

Sign in to a Wayland session, turn on **Wayland** in **Settings → Advanced** and restart Tetituts. Approve the desktop prompts for what you want to use.

- To let other computers control this one, select **Request remote input access** in **Settings → Advanced**.
- To control other computers, select **Retry input capture** in **Settings → Mouse & keyboard**.
- If neither works, check the `xdg-desktop-portal` service and the backend for GNOME or KDE. If EIS support is unavailable, update the desktop and its RemoteDesktop portal, or sign in to an X11 session.
- If the clipboard is unavailable, the desktop needs a data-control protocol, or the Clipboard portal with access in the same session. You can still send files in **Sharing**.

On GNOME 46–48, a new or moved screen edge can need a new capture session. Select **Retry input capture** after you change the arrangement.

### There is no tray icon on Linux

Keep the window open or minimized. Without a tray, closing the window quits Tetituts. To get the icon back, turn on the tray or AppIndicator extension of your desktop, check that the AppIndicator library is installed (`libayatana-appindicator3-1` on Ubuntu 24.04), then reopen Tetituts. On Wayland, the desktop must also provide a StatusNotifier host.

### A received file can’t be dragged out

Turn on **Drag files between computers** in **Settings → Advanced** and use **Drag to copy** next to a saved item in **Sharing**. Skipped, moved or deleted items can’t be dragged. Release over an area that doesn’t accept files to cancel. If the file manager refuses the drag, select **Show in folder** and copy the file there.

## The window, messages and sign-in

### Tetituts is already open

Start Tetituts again with the same profile to bring its window back. If an older version reports that the profile is already open, use its tray or menu bar icon. Select **Quit** there before you switch versions.

### A message disappeared before I read it

Select **Recent messages** in the main window. It lists the messages since Tetituts started. They aren’t saved. When several messages need attention, select **Next** to see them one by one. Dismissing a message doesn’t answer a file offer.

### I can’t find the menu in a small window

In a narrow or short window, use the list at the top to change views. Screen readers announce it as **Current panel**.

### Tetituts doesn’t open at sign-in

The system opens only the default profile. Start Tetituts without `--profile` to change **Launch Tetituts at sign-in**. If **Review sign-in** appears, resolve the conflict in your system’s startup settings and select **Retry launch at sign-in**. Tetituts doesn’t change custom launchers or override a rule from an administrator.

If you move Tetituts, open it once from the new location. On Windows, use a short path and check **Startup apps**. On Linux, keep the AppImage executable and avoid a path that contains both `%` and `=`. Test packages have their own sign-in entry.

## Change builds or recover from an upgrade

Finish or cancel transfers, take back control and quit every Tetituts window that uses the same profile before you install another version. When a tray is available, closing the window doesn’t quit the app. After the update, check your computers, their access, the display arrangement and the destination folder.

### Tetituts reports an unreadable file

Select **Review settings**, **Open Devices** or **Review layout** in the message. **Next** shows other messages. A damaged computer list can still contain working pairings, so check it before you pair again. After Tetituts recovers its settings, incoming connections and diagnostics are off and clipboard sharing is paused. Review **Settings** and the access of each computer before you turn them on.

Tetituts keeps the original files in the [profile folder](../desktop/packaging/README.md#preserve-data-during-upgrades) as `settings.json.corrupt`, `peers.json.corrupt` or `layout.json.corrupt`. Further copies get a number, such as `.corrupt.1`. Keep them private. If Tetituts can’t save a copy, check the free disk space and write access.

### The device identity can’t be read on Linux

Tetituts keeps this computer’s identity in the login keyring. Unlock the keyring, check that a Secret Service provider is running and open the same profile again. Tetituts reads again once after a timeout and never repeats a write. Keep the original credential and pairing files.

### The device identity is missing

Restore the original credential, or start with a new profile and pair again. Keep the original profile while you recover it.

### A layout can’t be used after an upgrade

Tetituts keeps the original in `layout.before-recovery.json` in the profile folder and clears its synchronization data. Check the screen positions before you edit them.

### I use a test package

Test packages are named **Tetituts QA** and have their own identity. Older installers named `Tetituts` can share a folder with the regular app, so check the package before you replace an installation. If a test version reports a missing identity for a profile you paired earlier, leave that profile alone and start the test app with a new name, such as `--profile newtest`. Then pair again and keep using that name.

### An upgrade failed or I need an older version

Write down the version, where the package came from and the error. Use a signed corrected version if there is one. Before you install, check in Task Manager or Activity Monitor that the old app has quit. Go back to an older version only when it supports your profile and every Tetituts window is closed. If the profile contains `pairing-undo-v1.json`, open it once with the same or a newer version first. Keep the system keyring, the pairing files and any receiving folders you don’t recognize. Use a separate computer or user account to run two versions side by side.

See [distribution testing](gerbang/GF-DIST.md), [report a bug](https://github.com/rutofui/Tetituts/issues/new/choose) or [report a security problem privately](../SECURITY.md).

## Local diagnostics

**Settings → Advanced → Diagnostics** controls a local log. It is on by default. Each profile keeps the current and the previous log in its own `logs` folder, up to 1 MiB each. Turning the log off keeps existing files. The log contains times, version and system information, permission states, connection and control events, and reason codes. It doesn’t contain names, identifiers, addresses, paths, clipboard contents, keystrokes, pointer positions or pairing codes. Tetituts never uploads it.

### Get a summary for a bug report

Select **Copy diagnostics** in **Settings → Advanced** or in the tray, and wait for the confirmation. The summary includes the system version, anonymous connection and layout details, the last 64 edge crossings, recent notice codes and up to 48 log lines. Read it before you share it. **Open log folder** shows the files.

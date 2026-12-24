<a id="rencana-transfer-file-lintas-layar-tetituts"></a>
# Tetituts cross-screen file transfer plan

The goal is to copy files directly from Explorer to Finder or back in one gesture, leaving the originals on the sending computer.

<a id="versi-uji-windows-dan-macos"></a>
## Drag between Explorer and Finder

1. Run the same version of Tetituts on both computers and connect them directly. On the sender, open **Workspace → Arrange displays**, place the destination display against the correct side and choose **Apply**.
2. On each computer, open **Workspace → Devices → Permissions and settings** for its partner. Allow sending on A and receiving on B. This gesture does not require Tetituts remote control permission.
3. In **Quick file transfers**, enable **Drag files across screens to …** on A and **Let … drop files into open folders** on B. For both directions, enable both options and both file permissions on each computer. On Windows this mode disables sending to the incoming folder at that edge.
4. On the Mac, check **Settings → System permissions**. **Accessibility** identifies Finder folders and **Input Monitoring** tracks drags from Finder. When Accessibility omits the location, **Automation → Tetituts → Finder** allows lookup by the Finder window ID at the drop point. An ambiguous ID or a changed location cancels the transfer. Reopen the app if macOS asks.
5. Open a local folder on B. Using a local mouse or the shared pointer, hold the primary button and drag a file from A across the boundary. Keep moving the same mouse even when the original cursor stops at A’s edge. Follow the **+ Copy** pointer on B and release over empty space in the destination folder. Press **Esc** before release to cancel.
6. On B, check the folder name and select **Accept**. Optional automatic acceptance also covers direct manual offers from that computer. Check the global acceptance setting. Track progress and resolve name conflicts in **Sharing**.

The special pointer works on one directly adjacent destination display. Bring the destination window to the front before dragging. **+ Copy** can appear over other apps. The arrow tip determines the drop point. A window covering Finder or Explorer cancels the transfer. Avoid shortcuts, application bundles, virtual folders, network shares and sidebars. An unrecognized location cancels the transfer without falling back to Downloads.

If disconnected during copying, leave both apps open and reconnect within the waiting period (120 seconds by default). Tetituts resumes using data received in the selected folder. If the file has already been saved, the sender asks for the result again. Check **Sharing** before repeating the gesture to avoid a second copy. If disconnected before approval, repeat the gesture after reconnecting.

<a id="cara-kerja-dan-cakupan-pengujian"></a>
### Implementation and test coverage

The [Windows adapter](../platform/windows/src/edge_drop.rs) captures the Explorer selection and follows the mouse. The [desktop bridge](../desktop/src/edge_send/across.rs) forwards relative positions to the adjacent monitor. The [destination adapter](../platform/windows/src/folder_drop.rs) checks the Shell window and object under the drop point. The [Mac adapter](../platform/macos/src/edge_drop/native.rs) accepts file drags from Finder. The [Finder lookup](../platform/macos/src/folder_drop/finder.rs) uses Accessibility to identify the folder at the drop point. Its path stays on B. The [engine](../src/engine/folder_drag.rs) checks permissions, session, deadline and gesture ID. A direct `Purpose::Drag` offer needs one-time folder approval bound to that peer and session. This path uses `FOLDER_DRAG`, separate from the [native drag contract](gerbang/GF-DRAG.md).

Automated tests cover simulated OLE, Retina coordinates, cancellation and two engines identifying as Windows and macOS in both directions. In a physical Windows 11 → macOS check over Tailscale, the Mac trackpad moved the shared pointer from Explorer into a visible Finder folder. The file arrived with a matching SHA-256. Covering Finder with another app canceled the transfer. The reverse direction, multiple tabs and display scaling variations still need physical testing. The 100× target remains unmeasured.

<a id="mode-kirim-saat-menyentuh-tepi"></a>
## Send at the screen edge

This mode sends directly to B’s incoming folder. The setting applies to every segment adjoining that PC.

1. On A, open **Workspace → Arrange displays**, place B against the correct side and choose **Apply**.
2. In **Workspace → Devices**, open **Permissions and settings** for B. Allow A to send files. On B, allow receipt from A. Connect the PCs directly.
3. On A, enable **Quick file transfers → Send files at the screen edge to …**. Check the indicated edge and destination. **Drag files between devices** controls drops inside Tetituts separately.
4. In Explorer, drag a local file to the thin line on the edge toward B. Release there to send a copy. To cancel before sending, move off the strip or press **Esc**. If **Send immediately on contact, before release** is enabled for B, touching the strip starts the request. Older setups retain that preference. Check **Sharing** for progress or cancellation.
5. On B, choose **Accept**. If you own both PCs, **Automatically accept direct file transfers from …** for A also covers manual direct transfers from A. The global Settings option still applies if enabled.

<a id="hasil-pengujian-lokal"></a>
### Local results

- Windows COM tests used real Shell data objects and simulated a held button. With immediate sending turned on, entering the drop zone produced one request. Releasing afterward produced no second request. Move-only operations were rejected.
- Two engines on one PC transferred a Unicode folder, an empty subfolder and another file together with one-way file permissions only. Contents arrived intact. Other scenarios covered refusal, layout changes, permission revocation and relayed offers.
- A separate ordinary transfer test verified the hash of a 1 GiB file. It did not measure the edge gesture.
- Physical Explorer interaction on two PCs, response time and the proposed 100× speedup remain unmeasured.

<a id="verifikasi-pada-dua-pc"></a>
### Verification on two PCs

- Start with one small file. Repeat with multiple files and a Unicode folder name. Check contents, location, directory structure and originals. Test with the window minimized and from the tray.
- Drag along the edge with the button down, then release. Expect exactly one offer. Empty segments, corners and sides facing a PC without permission must produce none.
- Repeat with automatic acceptance limited to A. Try an offer from a third computer relayed through A. A’s automatic approval must not cover it.
- Disconnect, change permissions or rearrange screens. An outstanding offer must never switch to a different PC. Repeat with multiple monitors and mixed DPI.

<a id="perilaku-yang-direncanakan"></a>
## Proposed behavior

Use the existing layout in **Workspace → Arrange displays**. Select the A → B edge once to choose a behavior. Show the PC name, direction arrow, incoming folder and permission status. Configure each direction separately with one mode per edge.

| Proposed mode | On reaching the edge | When files are saved |
|---|---|---|
| **Drag across screens** | The file icon follows the held mouse onto B. | After release over a receptive folder and successful verification. |
| **Send at the edge** | Release on the selected segment to send. Immediate sending on contact requires a separate opt-in. Show “Sending 3 files to Laptop · Downloads” and **Cancel**. | In B’s incoming folder after approval and verification. |
| **Off** | Ordinary mouse behavior continues. | Manual transfers remain available. |

For two personally owned PCs, B could authorize **Automatically accept from A into this folder** once. Otherwise A immediately proposes the transfer and B can accept or decline. Preserve existing preferences, explain the scope of any global grant and never enable it automatically. Apply revocations immediately.

Show the destination name before triggering when possible. Offer a 300 ms dwell for accidental edge contact and 0 ms for instant mode. **Never convert a failed cross-screen drag into an automatic send.** Offer edge sending for the next attempt.

<a id="temuan-sebelum-implementasi"></a>
## Findings before implementation

The original report described files appearing but targeting or sending failing. The cause on the two affected PCs was unconfirmed. Distinguish three stages.

1. **Target selection.** In simulated Home, files appeared without a selected PC if device targeting was off or the drop missed. In Sharing, selecting A before adding files and then missing B could leave “Send files to A” visible. The simulation sent no files. See [selection and sending](../desktop/ui/panels/transfer/send.js).
2. **Delivery.** File permissions, connection, local selection, route, relay session and folder can change. [Recipient checks](../desktop/ui/lib/sharing.js), [local access](../desktop/src/app_rt.rs) and [route checks](../src/engine/hooks.rs) run at different stages. An offer ID alone does not establish that a file was saved.
3. **Screen crossing.** The [Windows implementation](../platform/windows/src/drag.rs) starts a local drag from saved files. The [router](../src/router.rs) guards transitions with a held button. The [transfer engine](../src/engine/sharing/xfer.rs) originally rejected `Purpose::Drag`. The switch for in-app dragging alone could not provide a single cross-PC gesture.

<a id="urutan-pekerjaan"></a>
## Work sequence

<a id="1-perbaiki-tujuan-dan-buktikan-kemampuan-explorer"></a>
### 1. Correct targeting and verify Explorer behavior

- Reproduce on two PCs with one small local file. Record the last successful stage from detection, selection, validation, offer, approval, transfer and verification through publication. Correlate events by action and offer IDs. Keep names and full paths out of diagnostic logs.
- On an invalid new drop, clear the old destination and keep the files. For a single eligible PC, show **Send to Laptop**. For several, show one named button per PC and distinguish duplicates. One click selects and confirms the displayed destination. An ordinary in-app drop still needs an explicit send.
- Explain the reason at the drop point, for example **Laptop has not allowed incoming files** or **Laptop’s folder changed to Downloads**. Offer reconnection, permission repair or confirmation of the new destination. Preserve valid choices. Request reselection if read access expires or files change. Reconcile offer status before retrying after a lost reply.
- Test the [Explorer prototype](../platform/windows/examples/drag_probe.rs) with a physical mouse. Verify local file and folder lists are readable while held. End the drag on A without moving files, triggering a second local drop or leaving a button pressed. If only release is reliable, label it **Release at the edge to send** until contact triggering is proven.

**Completion criteria.** A missed drop never retains a stale target. Failures can be traced to a stage. Report Explorer experiments separately from UI simulations.

<a id="2-kirim-saat-menyentuh-tepi"></a>
### 2. Trigger on edge contact

- Match the active [DirectedEdge](../src/layout.rs) by source monitor, side, position and adjacent PC ID. Ignore empty sides, gaps, other displays on the same PC and ambiguous corners. Never infer the target from recent selection or focus.
- Test OLE `IDropTarget` zones on active Windows segments with mixed DPI. Preserve clicks, taskbar interaction, pointer movement and window dragging. Accept only valid local file selections from physical-button drags. Ignore text, links and unsupported formats.
- Bind one gesture ID to one PC, layout revision, direct session, permission set and receiving folder identity. Revalidate at engine admission. Stop and explain changed destinations. Keep manual confirmation for older peers that cannot confirm the destination.
- Use the ordinary transfer path with native authorization for source selections. Keep scanning, hashing and network work outside mouse callbacks. Prevent duplicate offers from movement, repeated events or release. End the source drag safely. **Cancel** stops unfinished work. Report any files already saved.
- Show preparation, waiting for B, sending and saved states. Offer **Open folder** on B after completion. Use existing direct transfer resume when still valid. Never automatically resend an uncertain result.

**Completion criteria.** With automatic acceptance configured, one Explorer gesture starts exactly one transfer with no open Tetituts window, extra click or keyboard-control grant.

<a id="3-eksperimen-lanjutan-untuk-seret-native-windows"></a>
### 3. Further native Windows dragging experiments

1. **Verify the receiver.** Try Explorer as a target using `DoDragDrop`, `FileGroupDescriptorW` and `FileContents` via `IStream`. Check continuity, entry alignment and correct publication in two different subfolders. Test nested folders and large files separately. Follow the [Windows experiment notes](spike-drag-windows.md).
2. **Connect sessions.** Negotiate `DRAG_SOURCE` and `DRAG_TARGET` only for supported directions. Start after confirming the local drag and control and file permissions. B must signal readiness before crossing. Limit held-button exceptions to that verified session. Keep general `Purpose::Drag` admission closed.
3. **Save at the drop location.** B’s OS determines the destination from the local action. A cannot set B’s write path. Use private staging and verify integrity before publication. Check whether Explorer virtual files satisfy those guarantees. Otherwise retain edge mode and defer that direction. Never overwrite silently.
4. **Recover control.** Escape before release, an invalid drop, disconnection, layout change or permission revocation must end the session on both sides. Clear temporary data, release buttons and restore the cursor. After a valid drop report success or failure based on actual saved counts.

**Completion criteria.** Test both directions with a physical mouse, at least ten repetitions per scenario under [GF-DRAG](gerbang/GF-DRAG.md). Keep Windows → Windows evidence separate. Cross-platform release requirements still need passing cross-OS directions.

<a id="mengukur-target-100"></a>
## Measuring the 100× target

Separate interaction time from time to publication. Hold PCs, layout, network, acceptance policy, cursor start and files constant. Begin with files selected in Explorer, Tetituts in the background and both PCs connected. Separate setup from routine use.

- **Interaction time** runs from the first sending action through the last required user action. Also record engine admission time. Alternate the existing Send files flow with each new mode for 30 trials per scenario. Divide the old median by the new median. Claim 100× only at a ratio of at least 100 for equivalent work. Report failures separately and exclude them from successful timings.
- **Daily use** targets one gesture, no extra clicks on preapproved pairs and no switch to Tetituts. Target p95 ≤100 ms from edge contact to local feedback in instant mode. Measure first byte and publication separately.
- **Throughput** covers one small file, 1,000 small files in nested folders and one 1 GiB file on wired LAN and Wi-Fi. Record scanning, hashing, approval, transfer, publication and MiB/s. Optimize the measured bottleneck. Retain verification and [GF-PERF](gerbang/GF-PERF.md) input responsiveness limits.
- **Reliability** requires at least 100 routine sends per direction on two physical PCs. Initially aim for at least 99 successes per 100, zero misdelivery, duplicates, source changes or false successes. Halt rollout for any misdelivery or data loss.

Include two identically named PCs, three PCs sharing a divided edge, 100–200% scaling, monitor changes, ordinary and shared pointers, Unicode names, empty folders, name conflicts, full disks, revoked permissions and network loss. Compare contents and structure. Verify that disabling the feature restores previous behavior.

<a id="bukti-sebelum-implementasi"></a>
## Pre-implementation evidence

At `00100cc`, 141 Home, transfer and transfer-model UI tests passed. Additional simulations exposed the empty and stale destinations described above. Those tests used simulated interfaces. At that point there were no speed measurements or physical two-PC gesture results for this plan.

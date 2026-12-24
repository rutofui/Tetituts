# Explorer source probe for the Explorer → Finder pilot

The example is available. Physical verification of the read operation is pending. Explorer acts as the OLE source. The probe window on the same PC acts as the `IDropTarget`. Finder is tested separately as a destination on a Mac.

## What the probe measures

The main thread calls `OleInitialize`, positions a window midway down the right edge of the primary monitor's work area, registers it with `RegisterDragDrop`, and pumps messages for all windows on the single-threaded apartment (STA). The probe recalculates its position when the display configuration changes. Its window is visible and receives clicks while it runs. Close the window with X to revoke registration and exit the STA. [RegisterDragDrop](https://learn.microsoft.com/en-us/windows/win32/api/ole2/nf-ole2-registerdragdrop)

On `DragEnter`, the probe checks `MK_LBUTTON` and the current button state, requests `CF_HDROP` from `IDataObject::GetData`, reads names with `DragQueryFileW`, and releases the medium with `ReleaseStgMedium`. It samples the button again after reading. The log records the thread ID, coordinates, effects mask, list of paths, and time elapsed since callback entry. The list is capped at the first 10,000 selected paths and four million UTF-16 code units. A folder appears as a single path. [IDropTarget::DragEnter](https://learn.microsoft.com/en-us/windows/win32/api/oleidl/nf-oleidl-idroptarget-dragenter)

| Mode | While hovering | How the gesture ends in the probe area |
|---|---|---|
| `copy` | Offers COPY only if Explorer allows it and the list can be read while the button is held | Release the mouse button. The Drop callback returns NONE. |
| `cancel` | Always NONE | Press Escape while holding the mouse button. Observe the drag ending in Explorer and record DragLeave. |

Both modes read names only. The probe leaves the source intact. It performs no file-content reads, destination folder selection, file writes, or input injection. Once the cursor leaves the probe, the target under the cursor controls the next drop.

## Build on Windows x64

From the repository root, use a Windows Rust toolchain with the MSVC build tools. These commands build the standalone example and print its checksum. They leave Explorer and the running app alone.

```powershell
cargo build --locked --manifest-path platform/windows/Cargo.toml --example drag_probe
if ($LASTEXITCODE -ne 0) { throw "The Windows probe did not build." }
$target = if ($env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR } else { "platform/windows/target" }
$probe = Join-Path $target "debug/examples/drag_probe.exe"
Get-FileHash -LiteralPath $probe -Algorithm SHA256
```

Keep the checksum with the operator's results. The example compiled on Windows x64 with the locked dependencies. The hover and cancellation trials still need a separate interactive run.

## Build from a Mac

Use the Rust target `x86_64-pc-windows-gnu`. Linking requires a MinGW-w64 x86-64 host toolchain with `x86_64-w64-mingw32-dlltool` and the GCC linker. Run from the checkout root.

```sh
cargo check -j 1 --locked --manifest-path platform/windows/Cargo.toml --target x86_64-pc-windows-gnu --example drag_probe
cargo build -j 1 --locked --manifest-path platform/windows/Cargo.toml --target x86_64-pc-windows-gnu --example drag_probe
```

With the default target directory, the build produces `platform/windows/target/x86_64-pc-windows-gnu/debug/examples/drag_probe.exe`. Record its SHA-256 when handing off the binary. The Mac build for this run stopped before linking because `dlltool` was unavailable.

## Interactive Explorer session

Run these checks only in a dedicated test folder. The log contains full paths. Use disposable files and review the log before sharing it.

1. Use an interactive Windows 11 desktop with a physical mouse whose primary button is on the left. Run Explorer and the probe with standard user privileges. Record the Windows build, binary SHA-256, and display layout. Create a test folder with local files, a multi-file selection, and a folder with a Unicode name. Record the initial paths and file hashes. The probe prints the full names in its log.
2. From PowerShell in the binary directory, run `.\drag_probe.exe copy | Tee-Object copy.log`. Drag the selection from Explorer to the blank space below the probe window's title. Hold the mouse button and stop moving. Compare the full path list with the selection while **still holding the button**. Confirm that DragEnter runs on the STA thread and that `held_before=true`, `held_after=true`, and `hover_effect=1`. Then release the button over the blank space and record `Drop … effect=NONE`.
3. Close the probe. Run `.\drag_probe.exe cancel | Tee-Object cancel.log`. Repeat the hover, verify the paths and `hover_effect=0`, then press Escape before releasing the mouse button. Record `DragLeave`, whether the drag image disappeared while the button was held, and whether the next click or drag works normally. Moving the cursor out of the window can also trigger DragLeave, so direct observation is required.
4. Repeat ten times in each mode. Record each trial's result, name and count match, callback time, source integrity, and any unexpected copies or leftover files. Compare the initial and final hashes. Require successful reads in at least 9/10 trials, intact sources in 10/10, clean Escape cancellation in 10/10, zero leftover files, and zero stuck buttons. Count a read after a rapid release as a failure if the second button sample already shows that the button was released.

The probe measures the local source component. Integration tests still need to cover adapter-driven drag cancellation without a physical Escape keypress, continuity during capture handoff, the product's screen-edge behavior while idle, and the Tauri dispatcher. The Finder → Explorer direction remains open. To validate Explorer as a destination, the helper must call `DoDragDrop`, provide `FileGroupDescriptorW` and indexed `FileContents` over `IStream`, and verify byte integrity, subfolder selection, and cleanup after canceled streams. Physical results are pending for both directions.

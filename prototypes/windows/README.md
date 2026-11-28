# Windows P04 probe

Run from an unlocked Windows 10 version 1703 or later desktop session with a normal user account, Rust, and its native linker. From the repository root:

```powershell
cargo run --locked --manifest-path prototypes/windows/Cargo.toml
cargo run --locked --manifest-path prototypes/windows/Cargo.toml -- --focus-test
```

The default command reports the calling thread's Per-Monitor V2 awareness, display names, primary display flag, signed virtual desktop rectangles in pixels, and effective DPI. It measures DPI using a hidden 1×1 window on each display and checks that Windows placed the window on the intended display. Device names describe the current desktop configuration. [Monitor enumeration](https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-enumdisplaymonitors) · [Monitor information](https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-getmonitorinfow) · [Window DPI](https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-getdpiforwindow)

For the optional focus check, click inside the probe window, then press and release F8 within 30 seconds. The probe reports `focus_test=received` after a fresh F8 down message followed by a matching up message in its own foreground window with keyboard focus. Losing focus discards a pending press. An up message alone cannot pass. Escape cancels. This smoke test observes its own Win32 message queue and reports only the outcome. P04 still requires separate evidence for the global physical input source, injection, and UIPI behavior. [Window message queue](https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-peekmessagew) · [Focus loss](https://learn.microsoft.com/en-us/windows/win32/inputdev/wm-killfocus) · [Key release](https://learn.microsoft.com/en-us/windows/win32/inputdev/wm-keyup)

## Physical verification

1. Configure two extended displays with different scaling. Place the second display left of or above the primary. Compare the probe's signed origins, sizes, primary flag, and effective DPI with Windows Display Settings. For example, 100% and 150% scaling should report 96 and 144 DPI.
2. Run the optional check and press and release F8 in another test window. Confirm the probe keeps waiting. Click the probe, hold F8, click the other window, then click back and release F8. Confirm the probe keeps waiting. Press and release F8 while keeping the probe focused and confirm success and closure. Repeat with Escape and with no input to verify cancellation and timeout.
3. Record the Windows build, monitor configuration and scaling, command output, and observed focus behavior.

The package passes `cargo check --locked --manifest-path prototypes/windows/Cargo.toml --target x86_64-pc-windows-gnu` on the macOS development host. The Windows executable still needs to be linked and run on Windows. Gate P04 remains pending physical verification of mixed-DPI behavior and the production adapter's capture, local suppression, injection, internal event classification, and UIPI restrictions. [Microsoft SendInput and UIPI](https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-sendinput)

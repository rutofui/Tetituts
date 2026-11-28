# Linux desktop probe

Run `sh prototypes/linux/probe.sh` inside the Linux desktop session you want to inventory. The script uses the session environment to report `x11`, `wayland` or `unknown`. If `XDG_SESSION_TYPE` is unset, `WAYLAND_DISPLAY` takes precedence over `DISPLAY` because Wayland sessions can also expose an X11 display through XWayland.

In X11 and Wayland sessions, the probe uses `busctl` on the user's D-Bus session to query the running desktop portal. It reports interface versions for `InputCapture` (controller), `RemoteDesktop` (target) and `ScreenCast` (screen streaming). `portal_not_running` means the D-Bus name had no owner when checked. `interface_missing` means the running portal did not advertise that interface. `query_failed` means the probe could not verify the answer. TTY and unidentified sessions report `not_checked_no_graphical_session` and skip the user bus, which can expose portals from a different session. [InputCapture](https://flatpak.github.io/xdg-desktop-portal/docs/doc-org.freedesktop.portal.InputCapture.html) · [RemoteDesktop](https://flatpak.github.io/xdg-desktop-portal/docs/doc-org.freedesktop.portal.RemoteDesktop.html) · [ScreenCast](https://flatpak.github.io/xdg-desktop-portal/docs/doc-org.freedesktop.portal.ScreenCast.html)

The probe leaves D-Bus service activation and interactive authorization disabled. Native input capture and injection remain `untested` for both X11 and Wayland. The portal version only describes the D-Bus interface exposed by the session. [busctl](https://www.freedesktop.org/software/systemd/man/latest/busctl.html)

Run `sh prototypes/linux/test_probe.sh` to check the reported statuses with a mock D-Bus client. These tests run without a Linux desktop session.

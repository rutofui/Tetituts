"""Exercise the packaged QA application's login recovery in a disposable X11 session."""

import json
import os
from pathlib import Path
import signal
import subprocess
import tempfile
import time

import pyatspi
from gi.repository import GLib
from Xlib import X, display, protocol


def descendants(node):
    yield node
    for child in node:
        if child is not None:
            yield from descendants(child)


def wait(app, label, predicate, seen=None):
    deadline = time.monotonic() + 25
    while time.monotonic() < deadline:
        if app.poll() is not None:
            raise RuntimeError(f"QA app exited before {label} with code {app.returncode}")
        try:
            value = predicate()
            if value:
                return value
        except GLib.GError as error:
            if "atspi_error" not in str(error):
                raise
        time.sleep(0.15)
    detail = f". Found: {seen()}" if seen else ""
    raise RuntimeError(f"Timed out waiting for {label}{detail}")


def check_settings_accessibility(app, window, button):
    """Keep the page title available to assistive technology at compact widths."""
    ids = subprocess.check_output([
        "xdotool", "search", "--onlyvisible", "--pid", str(app.pid), "--name", "^Tetituts QA$",
    ], timeout=5, text=True).splitlines()
    if len(ids) != 1:
        raise RuntimeError("Expected one visible QA window")

    # Ubuntu 22.04's WebKitGTK reports the higher AT-SPI role numbers one too
    # low, so a heading arrives as a document frame. The page's own role is right.
    def outline():
        found = []
        for e in descendants(window):
            attributes = e.get_attributes() or {}
            if attributes.get("computed-role") == "heading":
                found.append((attributes.get("level"), e.name or e.queryText().getText(0, -1)))
        return found

    def has_outline():
        found = outline()
        levels = [level for level, _ in found]
        return levels[:2] == ["1", "2"] and levels.count("1") == 1 and found[0][1] == "Settings"

    wait(app, "Settings heading hierarchy", has_outline, outline)
    # The return shortcut is on its own page of Settings.
    assert wait(app, "Mouse & keyboard page", lambda: button("Mouse & keyboard")).queryAction().doAction(0)
    subprocess.run(["xdotool", "windowsize", "--sync", ids[0], "680", "610"], timeout=5, check=True)
    # Wait for a fresh WebKit update after resizing before reading the outline.
    shortcut = wait(app, "shortcut with its visible keys first",
                    lambda: button("Ctrl + Alt + Shift + Esc Edit return shortcut"))
    assert shortcut.queryAction().doAction(0)
    wait(app, "open shortcut editor", lambda: any(
        e.name == "Main key for the return shortcut" for e in descendants(window)))
    wait(app, "compact Settings heading hierarchy", has_outline, outline)
    print("AT-SPI exposed the Settings headings and shortcut name at compact width.")
    return int(ids[0])


def close_window(app, xid):
    """Exercise a window manager close in Xvfb without terminating the process."""
    connection = display.Display()
    try:
        window = connection.create_resource_object("window", xid)
        pid = window.get_full_property(connection.intern_atom("_NET_WM_PID"), X.AnyPropertyType)
        if pid is None or list(pid.value) != [app.pid] or app.poll() is not None:
            raise RuntimeError("The QA window changed before the close request")
        delete = connection.intern_atom("WM_DELETE_WINDOW")
        if delete not in window.get_wm_protocols():
            raise RuntimeError("The QA window does not support a normal close")
        window.send_event(protocol.event.ClientMessage(
            window=xid, client_type=connection.intern_atom("WM_PROTOCOLS"),
            data=(32, [delete, X.CurrentTime, 0, 0, 0]),
        ))
        connection.flush()
        status = app.wait(timeout=15)
        if status != 0:
            raise RuntimeError(f"QA application exited with code {status} after a window close")
    finally:
        connection.close()
    print("The packaged QA application exited normally on WM_DELETE_WINDOW.")


def check(work):
    executable = Path("/usr/bin/tetituts-qa")
    desktop = pyatspi.Registry.getDesktop(0)
    # Long user config paths still need to reopen the same profile. This
    # deliberately exceeds the byte budget of a direct Unix socket address.
    config = work / ("config-" + "é" * 56)
    profile = config / "local.tetituts.desktop.qa"
    profile.mkdir(parents=True)
    (profile / "settings.json").write_text(json.dumps({
        "autostart": True, "listening": False, "clipboard_paused": True,
    }))
    entries = config / "autostart"
    entries.mkdir()
    regular = entries / "Tetituts.desktop"
    original = b"[Desktop Entry]\nName=Tetituts\nExec=/usr/bin/tetituts-desktop\n"
    regular.write_bytes(original)
    login = entries / "Tetituts-QA.desktop"
    # A user-edited command can be identical to ours except for arguments.
    custom = (
        b"[Desktop Entry]\nType=Application\nVersion=1.0\nName=Tetituts-QA\n"
        b"Comment=Tetituts-QA startup script\n"
        b'Exec="/usr/bin/tetituts-qa" --profile "other"\n'
        b"StartupNotify=false\nTerminal=false\n"
    )
    login.write_bytes(custom)
    launcher = work / "parent.AppImage"
    launcher.touch()
    env = dict(os.environ, HOME=str(work), XDG_CONFIG_HOME=str(config), APPIMAGE=str(launcher))
    env.pop("NO_AT_BRIDGE", None)
    app = subprocess.Popen([executable], env=env, start_new_session=True)
    try:
        def own_window():
            return next((a for a in desktop if a.get_process_id() == app.pid), None)

        window = wait(app, "QA accessibility tree", own_window)

        def button(name):
            return next((e for e in descendants(window)
                         if e.name == name and e.getRole() == pyatspi.ROLE_PUSH_BUTTON), None)

        def review():
            action = button("Review sign-in")
            if action is not None:
                return action
            other = next((e for e in descendants(window)
                          if e.getRole() == pyatspi.ROLE_PUSH_BUTTON
                          and (e.name or "").endswith(" · Cycle notifications")), None)
            if other is not None:
                other.queryAction().doAction(0)
            return None

        assert wait(app, "sign-in notice", review).queryAction().doAction(0)
        retry = wait(app, "sign-in retry", lambda: button("Retry launch at sign-in"))
        # Visible text alone can still map to an empty AT-SPI status bar.
        wait(app, "accessible cause", lambda: "custom startup entry" in (retry.description or ""))
        assert login.read_bytes() == custom
        socket = profile / "reopen.sock"
        wait(app, "activation socket", socket.is_socket)
        before = socket.stat().st_ino
        subprocess.run([executable], env=env, timeout=12, check=True)
        assert app.poll() is None and socket.stat().st_ino == before
        login.rename(entries / "Custom.desktop")
        assert retry.queryAction().doAction(0)
        wait(app, "login file", login.is_file)
        wait(app, "retry to clear", lambda: button("Retry launch at sign-in") is None)
        assert f'Exec="{executable}"' in login.read_text().splitlines()
        assert regular.read_bytes() == original
        assert (entries / "Custom.desktop").read_bytes() == custom
        xid = check_settings_accessibility(app, window, button)
        close_window(app, xid)
        print("The QA app reopened under a long profile path and preserved both startup entries.")
        print("AT-SPI exposed the conflict. Retry chose the installed application, ignoring the parent AppImage.")
    finally:
        if app.poll() is None:
            os.killpg(app.pid, signal.SIGTERM)
            app.wait(timeout=10)


if __name__ == "__main__":
    with tempfile.TemporaryDirectory() as tmp:
        check(Path(tmp))

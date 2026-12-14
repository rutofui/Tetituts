"""Run the dev-hooks WebView against a private, wide Wayland output."""
from pathlib import Path
from subprocess import Popen, run
import sys
import tempfile
import time

here = Path(__file__).resolve().parent
binary = here.parent / "target/debug/tetituts-desktop"
with tempfile.TemporaryDirectory(prefix="tetituts-ui-") as home:
    root = Path(home)
    config = root / "sway.conf"
    report = root / "report.json"
    config.write_text("xwayland disable\noutput * mode 1920x1080\n", encoding="utf-8")
    # Do not inherit the user's display, session bus or desktop settings.
    env = dict(
        HOME=home, PATH="/usr/bin:/bin", LANG="C.UTF-8", XDG_RUNTIME_DIR=home,
        XDG_SESSION_TYPE="wayland", WLR_BACKENDS="headless", WLR_HEADLESS_OUTPUTS="1",
        WLR_RENDERER="pixman", WLR_LIBINPUT_NO_DEVICES="1", GDK_BACKEND="wayland",
        NO_AT_BRIDGE="1", LIBGL_ALWAYS_SOFTWARE="1", WEBKIT_DISABLE_DMABUF_RENDERER="1",
        GSETTINGS_BACKEND="memory",
    )
    with Popen(["sway", "-c", config], env=env, cwd=home) as sway:
        try:
            deadline = time.monotonic() + 5
            while not (root / "wayland-1").is_socket():
                if sway.poll() is not None or time.monotonic() >= deadline:
                    sys.exit("The private Wayland display did not start")
                time.sleep(0.02)
            app = run(
                ["dbus-run-session", "--", binary, "--self-test", "ui", "--report", report],
                env={**env, "WAYLAND_DISPLAY": "wayland-1"}, cwd=home, timeout=60,
            )
            if report.exists():
                run([sys.executable, here / "check-webview.py", report], check=True)
            else:
                sys.exit(f"Missing Wayland WebView report (exit {app.returncode})")
            app.check_returncode()
        finally:
            sway.terminate()

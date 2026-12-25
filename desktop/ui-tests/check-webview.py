"""Fail CI on missing actions, skipped checks, or WebView console errors."""
import json
from pathlib import Path
import sys

report = json.loads(Path(sys.argv[1]).read_text(encoding="utf-8"))
if report.get("mode") != "ui" or report.get("version") != 1 or report.get("console_errors") != []:
    sys.exit(f"Invalid UI report or console errors: {report.get('console_errors')}")

panels = ["home", "devices", "connect", "layout", "transfer", "broadcast", "onboarding", "settings"]
required = {f"{step}:{panel}" for step in ("mount", "nav") for panel in panels}
required.update(f"event:event_{event}" for event in (
    "state", "pairing_result", "layout_preview", "transfer", "diagnosis", "notice",
))
required.update({
    "fixtures", "shell-start", "state-snapshot", "file-drop-review", "transfer-edit-rename",
    "lan-search-and-paging", "layout-keyboard-history", "file-selection-review", "file-batch-review", "preparation-progress",
    "destination-progress", "save-progress", "file-offer-expiry", "pairing-decision-after-timeout",
    "pairing-retry-from-list",
    "pairing-prompt-from-connect", "pairing-review", "pairing-confirm-permissions", "pairing-repeat-review",
    "pairing-after-approval", "pairing-retry-after-close", "same-name-permission-and-address-shortcuts", "unmount", "console-errors",
})
# WebView2 implements zoom accelerators in the OS, outside the DOM.
# The native theme has only been tried in WebView2 so far.
required.add("webkit-zoom-shortcuts" if sys.platform != "win32" else "theme")
actions = report["actions"]
for action in actions:
    if action.get("status") != "pass":
        sys.exit(f"Unsuccessful WebView action: {action}")
    required.discard(action["name"])
if required:
    sys.exit(f"Missing WebView actions: {sorted(required)}")
print(f"Passed {len(actions)} WebView actions. No console errors.")

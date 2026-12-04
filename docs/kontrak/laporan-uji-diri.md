# K-LAPORAN self-test report format

- WS-03 defined the format in `rincian/WS-03-kontrak.md` under `.orchestrator/20261129-0700-tetituts-plan-final`. The excerpts cover general conventions (line 3), constants (line 4), the `selftest.sh` CLI (lines 42–47), and K-LAPORAN (lines 49–57). The first two rounds of amendments (lines 59–67) left the report and `--report` CLI unchanged.
- G-0b froze this format with the rest of the contracts at the `kontrak-beku` tag.
- WS-01, WS-20, WS-21, and WS-40 must use this format when writing self-test reports. The WS-03 packaging script `selftest.sh` reads the report.

## 1. JSON format

```json
{"version": 1, "mode": "input", "actions": [
  {"name": "click", "status": "pass", "detail": "free-form text"},
  {"name": "type", "status": "fail", "detail": "…"},
  {"name": "capture-tap", "status": "skip", "detail": "Input Monitoring permission is missing"}
]}
```

## 2. Rules

General conventions from line 3:

> Write errors to stderr. `--help` prints usage and exits with code 0. Invalid arguments exit with code 2.

Constants from line 4:

> Use `local.tetituts.desktop` as the bundle identifier and `Tetituts.app` as the bundle name. The executable inside the bundle is always `Contents/MacOS/tetituts-desktop`, regardless of the source filename.

CLI and exit codes for `selftest.sh` from lines 42–47:

> `selftest.sh [--expect-identity <name> | --allow-adhoc] [--timeout <seconds>] <mode> [VAR=value…]`
> - The defaults are `--expect-identity "Tetituts Local Dev"` and `--timeout 240`. Pass `<mode>` through unchanged if it matches `[a-z-]+`.
> - The installed bundle must exist, its CFBundleIdentifier must be `local.tetituts.desktop`, and `codesign --verify --deep --strict` must pass. The first signing authority must match the expected identity, or the bundle must be signed ad hoc when `--allow-adhoc` is set. The bundle must be closed before testing. Exit with code 2 if any prerequisite fails.
> - Create the new report in a temporary directory from `mktemp`. Run `open -n -W [--env VAR=value]… <app> --args --self-test <mode> --report <file>`. On timeout, stop both `open` and the installed bundle executable, then exit with code 3.
> - Parse the K-LAPORAN report and print a summary for each action. Exit with code 0 if all actions are `pass`, 1 if any action is `fail`, 2 for a failed prerequisite, or 3 for a missing or invalid report, an empty action list, or a timeout. Exit with code 4 if the report has at least one `skip` and no `fail`. This result is inconclusive.
> - Launch the bundle through `open` from the terminal.

K-LAPORAN rules from line 57:

> `status` must be `pass`, `fail`, or `skip`. When `TETITUTS_REQUIRE_TCC=1`, the executable must report `fail` for a missing permission. The reader ignores other fields. Write the report atomically by writing `<file>.tmp` and then renaming it.

"""Check the results of a local H-4 run without launching Finder or injecting input."""

import json
from pathlib import Path
import sys

MODES = {"read", "promise", "inject", "inject-finder", "cancel", "inject-cancel", "abort-mid"}
CANCEL = {"cancel", "inject-cancel"}


def manual_answers(folder):
    path = folder / "manual.txt"
    answers = {}
    if path.is_file():
        for line in path.read_text(encoding="utf8").splitlines():
            key, _, value = line.partition(" = ")
            if key in answers or value not in ("y", "N"):
                raise ValueError("Invalid or repeated manual answer")
            answers[key] = value
    return answers


def check_finder_copies(folder, count):
    locations = [folder / "read-files"]
    locations.extend(folder / "dest-root" / f"read-{i:02}" for i in range(1, count + 1))
    for directory in locations:
        for name in ("a.txt", "b.txt", "c.txt"):
            path = directory / name
            original = f"Contents of {name}\n".encode()
            if (path.is_symlink() or not path.is_file()
                    or path.stat().st_size != len(original) or path.read_bytes() != original):
                raise ValueError(f"Missing or changed test file {path.relative_to(folder)}")


def trials_for(folder, mode, count):
    path = folder / f"{mode}.json"
    report = json.loads(path.read_text(encoding="utf8"))
    expected = "inject" if mode == "inject-finder" else mode
    if (not isinstance(report, dict) or report.get("mode") != expected
            or type(report.get("version")) is not int or report["version"] != 1):
        raise ValueError("Report mode or version does not match this test")
    trials = report.get("actions")
    if not isinstance(trials, list):
        raise ValueError("Missing trial list")
    for action in trials:
        if (not isinstance(action, dict) or not isinstance(action.get("name"), str)
                or action.get("status") not in ("pass", "fail", "skip")
                or not isinstance(action.get("detail"), str)):
            raise ValueError("Invalid trial record")
        # The native helper only adds release-final when cleanup failed.
        if action["name"] in ("release-final", "preflight") or action["status"] == "skip":
            raise ValueError(f"{action['name']} {action['status']} {action['detail']}")
    expected_names = {f"{mode}-{i:02}" for i in range(1, count + 1)}
    if len(trials) != count or {a["name"] for a in trials} != expected_names:
        raise ValueError(f"Missing, repeated or unexpected trials (expected {count})")
    return trials


def summarize(folder, count, modes):
    if not (1 <= count <= 100 and modes and len(set(modes)) == len(modes) and set(modes) <= MODES):
        raise ValueError("Choose 1 to 100 trials and specify each requested mode once")
    answers = manual_answers(folder)
    ok = True
    for mode in modes:
        try:
            trials = trials_for(folder, mode, count)
            if mode == "read":
                if answers.get("read: drag Finder normal") != "y":
                    raise ValueError("Finder copy was not confirmed for every trial")
                check_finder_copies(folder, count)
        except (OSError, ValueError) as error:
            print(f"{mode:14} FAIL  {error}")
            ok = False
            continue
        failures = [a for a in trials if a["status"] == "fail"]
        passed = count - len(failures)
        threshold = count if mode in CANCEL else (9 * count + 9) // 10
        if mode == "abort-mid":
            print(f"{mode:14} pass={passed}/{count}   Informational only")
        else:
            met = passed >= threshold
            ok &= met
            print(f"{mode:14} pass={passed}/{count}   threshold={threshold}   {'PASS' if met else 'FAIL'}")
        for action in failures:
            print(f"  {action['name']}  {action['detail']}")
        # The manual answer applies only to this cancellation mode. It can
        # flag ambiguous callback timing, never turn a failed run into a pass.
        if mode in CANCEL and len(failures) == count and all(
            "The left button was already released" in a["detail"]
            or "tombol kiri sudah dilepas" in a["detail"] for a in failures
        ):
            answer = answers.get(f"{mode}: batal sebelum lepas", "missing")
            print(f"  {mode}   Manual confirmation of cancellation before release = {answer}")
            if answer == "y":
                print("  Callback timing may be inconclusive. See section 7.8 of the macOS drag procedure.")
    for key, value in answers.items():
        label = key.replace("batal sebelum lepas", "canceled before release")
        label = label.replace("drag Finder normal", "Finder drag remained normal")
        print(f"{label} = {value}")
    print("These results cover the selected local checks only. Review every failure and complete the manual results sheet.")
    return ok


if __name__ == "__main__":
    try:
        result = summarize(Path(sys.argv[1]), int(sys.argv[2]), sys.argv[3:])
    except (IndexError, ValueError, OSError) as error:
        sys.exit(f"Could not evaluate the run. {error}")
    sys.exit(0 if result else 1)

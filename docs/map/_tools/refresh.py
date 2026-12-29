"""Rebuild the Tetituts map indexes and check links and source citations."""

from functools import cache
from pathlib import Path
import re
import subprocess
import sys


MAP = Path(__file__).resolve().parents[1]
ROOT = MAP.parents[1]
TOOLS = ROOT / ".agents/skills/icm-architect/scripts"
CITATION = re.compile(r"\[([^\]]+)\]\(([^)#\s]+)#L(\d+)\)")


@cache
def source_lines(path):
    return path.read_text(encoding="utf-8-sig").splitlines()


def check_citations(card):
    text = card.read_text(encoding="utf-8-sig")
    if "status: verified" not in text.split("\n---", 1)[0].splitlines():
        return
    for label, target, number in CITATION.findall(text):
        source = (card.parent / target).resolve()
        lines = source_lines(source)
        line = int(number)
        location = f"{card.relative_to(MAP)} -> {target}:{line}"
        if not 1 <= line <= len(lines):
            yield f"{location} is outside the file"
        elif label.startswith("`") and label.endswith("`"):
            symbol = re.escape(label[1:-1])
            if not re.search(rf"(?<!\w){symbol}(?!\w)", lines[line - 1]):
                yield f"{location} no longer points to {label}"
        elif re.search(r":\d+$", label) and label != f"{source.relative_to(ROOT).as_posix()}:{line}":
            yield f"{location} disagrees with {label}"


def main():
    shelves = sorted(p for p in (MAP / "objects").iterdir() if p.is_dir())
    shelves.append(MAP / "processes")
    for script, paths in (("index.py", shelves), ("links.py", [MAP])):
        args = [path.relative_to(ROOT) for path in paths]
        result = subprocess.run([sys.executable, "-I", TOOLS / script, *args], cwd=ROOT)
        if result.returncode:
            return result.returncode

    errors = [error for folder in shelves for card in folder.glob("*.md")
              for error in check_citations(card)]
    if errors:
        print(*errors, sep="\n", file=sys.stderr)
        return 1
    print("Verified card citations checked against the working tree.")
    return 0


if __name__ == "__main__":
    sys.exit(main())

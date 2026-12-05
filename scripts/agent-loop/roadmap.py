#!/usr/bin/env python3
"""Roadmap helper for the agent loop.

  roadmap.py next                 id of the first unchecked, unblocked step
  roadmap.py block <id>           the step's full text
  roadmap.py message <id>         the commit message written in the step
  roadmap.py tick <id>            mark the step done
  roadmap.py mark-blocked <id> <reason>
  roadmap.py has-blocked <id>     exit 0 if the step carries a `> blocked:` note

A step starts at `- [ ] **<id>**` and runs until the next line that is not
indented (another step, a heading, a rule). Notes under a step are indented
lines starting with `>`: `> hint:` is guidance for the agent, `> blocked:`
stops the loop on that step.
"""

import os
import re
import sys
from pathlib import Path

PATH = Path(os.environ.get("ROADMAP", "docs/ROADMAP.md"))
STEP = re.compile(r"^- \[( |x)\] \*\*([^*]+)\*\*")


def load():
    return PATH.read_text(encoding="utf-8").split("\n")


def steps(lines):
    """Yield (id, checked, start, end) with end exclusive, trailing blanks trimmed."""
    i = 0
    while i < len(lines):
        m = STEP.match(lines[i])
        if not m:
            i += 1
            continue
        start = i
        j = i + 1
        while j < len(lines) and (lines[j] == "" or lines[j].startswith(" ")):
            j += 1
        end = j
        while end > start + 1 and lines[end - 1].strip() == "":
            end -= 1
        yield m.group(2), m.group(1) == "x", start, end
        i = j


def find(lines, sid):
    for s in steps(lines):
        if s[0] == sid:
            return s
    sys.exit(f"roadmap: no step {sid}")


def is_blocked(lines, start, end):
    return any(l.strip().startswith("> blocked:") for l in lines[start:end])


def main():
    cmd = sys.argv[1] if len(sys.argv) > 1 else ""
    lines = load()
    if cmd == "next":
        for sid, done, start, end in steps(lines):
            if done:
                continue
            if is_blocked(lines, start, end):
                print(f"BLOCKED {sid}")
                return
            print(sid)
            return
        return
    sid = sys.argv[2]
    _, done, start, end = find(lines, sid)
    if cmd == "block":
        print("\n".join(lines[start:end]))
    elif cmd == "message":
        text = " ".join(
            l.strip() for l in lines[start:end] if not l.strip().startswith(">")
        )
        m = re.search(r"—\s*`([^`]+)`\s*$", text)
        print(re.sub(r"\s+", " ", m.group(1)).strip() if m else f"chore: roadmap step {sid}")
    elif cmd == "tick":
        lines[start] = lines[start].replace("- [ ]", "- [x]", 1)
        PATH.write_text("\n".join(lines), encoding="utf-8")
    elif cmd == "mark-blocked":
        reason = " ".join(sys.argv[3:]).replace("\n", " ")
        lines.insert(end, f"  > blocked: {reason}")
        PATH.write_text("\n".join(lines), encoding="utf-8")
    elif cmd == "has-blocked":
        sys.exit(0 if is_blocked(lines, start, end) else 1)
    else:
        sys.exit(__doc__)


if __name__ == "__main__":
    main()

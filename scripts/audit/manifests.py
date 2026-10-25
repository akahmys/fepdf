#!/usr/bin/env python3
"""What every workspace member's manifest must say (ROADMAP AE-1, AE-3).

**Every member inherits the workspace lints** (`[lints] workspace = true`). A member that
declares its own `[lints]` escapes every lint `[workspace.lints]` sets, `unsafe_code =
"forbid"` aside, and nothing else notices: `fepdf-model` and `fepdf-font` did until
2026-10-25, and 350 findings of pedantic, nursery and cast lints had gathered in them.

**A dependency is declared once**, in `[workspace.dependencies]`, and a member inherits it
with `workspace = true`, adding features if it needs them. A version written in a member's
own manifest is a second declaration, and two of them drift: seven did on 2026-10-25,
`x509-cert` among them twice with different features. Every dependency table counts —
`[dependencies]`, `[dev-dependencies]`, `[build-dependencies]` and their
`[target.'…'.…]` forms — since a dev-dependency drifts as readily as any.

Read line by line rather than as TOML, because the interpreter this runs on has no TOML
parser: a dependency written as a table across several lines (`[dependencies.foo]`) is not
read, and fails here as an unreadable form rather than passing unseen.

Exits non-zero, naming each line, when a member declares a dependency of its own.
"""

import re
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent.parent

TABLE = re.compile(r"^\[(.+)\]\s*$")
DEPENDENCY_TABLE = re.compile(r"(^|\.)(dependencies|dev-dependencies|build-dependencies)$")
SPLIT_TABLE = re.compile(r"(^|\.)(dependencies|dev-dependencies|build-dependencies)\.[\w-]+$")
ENTRY = re.compile(r"^([\w-]+)(\.workspace)?\s*=\s*(.+)$")


def inherited(dotted: bool, value: str) -> bool:
    """Whether an entry takes its declaration from the workspace."""
    if dotted:
        return value.strip() == "true"
    return re.search(r"\bworkspace\s*=\s*true\b", value) is not None


def own_declarations(manifest: Path) -> list[str]:
    found = []
    table = ""
    for number, line in enumerate(manifest.read_text().splitlines(), 1):
        text = line.split("#", 1)[0].strip()
        header = TABLE.match(text)
        if header:
            table = header.group(1).replace('"', "").replace("'", "")
            if SPLIT_TABLE.search(table):
                found.append(f"{number}: [{table}], a form this does not read")
            continue
        if not text or not DEPENDENCY_TABLE.search(table):
            continue
        entry = ENTRY.match(text)
        if entry and not inherited(entry.group(2) is not None, entry.group(3)):
            found.append(f"{number}: {entry.group(1)} in [{table}]")
    return found


def inherits_lints(manifest: Path) -> bool:
    """Whether the manifest's `[lints]` table is `workspace = true` and nothing else."""
    table, keys = "", []
    for line in manifest.read_text().splitlines():
        text = line.split("#", 1)[0].strip()
        header = TABLE.match(text)
        if header:
            table = header.group(1)
            if table.startswith("lints."):
                keys.append(table)
            continue
        if table == "lints" and text:
            keys.append(text.replace(" ", ""))
    return keys == ["workspace=true"]


def main() -> int:
    failures = []
    for manifest in sorted(ROOT.glob("crates/*/Cargo.toml")):
        if not inherits_lints(manifest):
            failures.append(f"  {manifest.relative_to(ROOT)}: [lints] is not `workspace = true` alone (AE-1)")
        for where in own_declarations(manifest):
            failures.append(f"  {manifest.relative_to(ROOT)}:{where}")
    if failures:
        print("  a member that does not inherit from the workspace:")
        print("\n".join(failures))
        return 1
    print("  every member inherits the workspace's lints and dependencies")
    return 0


if __name__ == "__main__":
    sys.exit(main())

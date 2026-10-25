#!/usr/bin/env python3
"""No committed path may lead outside the project (CODING.md Rule 18; ROADMAP AE-7).

An absolute path into a home or temporary directory is betterleaks' to find, by the
`path-outside-project` rule in `.betterleaks.toml`, because the commit hooks run betterleaks.
What a pattern cannot judge is a relative path: `../x` is fine in one file and names a
sibling of the project in another. This resolves each `../` path against the file that
holds it and fails when the result is outside the root. It reads the files git tracks,
which is what a commit publishes.

A link in a Rust doc comment is resolved by rustdoc from the page it generates,
`target/doc/<crate>/<module>/`, not from the source file, so the four steps up that
`crates/fepdf-model/src/decrypt.rs` writes before `docs/adr/` reach the root's `docs/`. In a `.rs` file a path
passes when it stays inside the project from either place.
"""

import os
import re
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent.parent
SUFFIXES = {".md", ".rs", ".toml", ".py", ".sh", ".txt", ".json", ".yml", ".yaml", ".tsv"}
EXTRA_FILES = {"pre-commit", "commit-msg", "Makefile"}

# A `../` with something after it: a bare `../` in prose names no path.
RELATIVE = re.compile(r"(?<![\w.])((?:\.\./)+[^\s)\]'\"`>]+)")


def files() -> list:
    listed = subprocess.run(
        ["git", "ls-files", "--cached"], cwd=ROOT, capture_output=True, text=True, check=True
    ).stdout.split("\n")
    return [
        ROOT / name
        for name in listed
        if name and (Path(name).suffix in SUFFIXES or Path(name).name in EXTRA_FILES)
    ]


def rustdoc_page_dir(path: Path) -> Path:
    """Where rustdoc writes the pages for the items in `path`."""
    relative = path.relative_to(ROOT).parts
    if len(relative) < 3 or relative[0] != "crates" or "src" not in relative:
        return path.parent
    crate = relative[1].replace("-", "_")
    module = list(relative[relative.index("src") + 1 :])
    last = module.pop() if module else ""
    if last not in ("lib.rs", "main.rs", "mod.rs"):
        module.append(last[:-3])
    return ROOT.joinpath("target", "doc", crate, *module)


def inside(base: Path, link: str) -> bool:
    try:
        Path(os.path.normpath(base / link)).relative_to(ROOT)
        return True
    except ValueError:
        return False


def main() -> int:
    failures = []
    for path in files():
        if not path.is_file():
            continue
        for number, line in enumerate(path.read_text(errors="replace").split("\n"), 1):
            for match in RELATIVE.finditer(line):
                link = match.group(1)
                bases = [path.parent]
                if path.suffix == ".rs":
                    bases.append(rustdoc_page_dir(path))
                if not any(inside(base, link) for base in bases):
                    failures.append(
                        f"  {path.relative_to(ROOT)}:{number}: {match.group(1)} leads outside the project"
                    )
    if failures:
        print("\n".join(failures))
        return 1
    print("  no committed path leads outside the project")
    return 0


if __name__ == "__main__":
    sys.exit(main())

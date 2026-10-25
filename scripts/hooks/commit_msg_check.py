#!/usr/bin/env python3
"""Checks a commit message against the staged change (run by `commit-msg`; ROADMAP AE-4).

1. **A change to a rule names its record.** When a staged file states or enforces a rule,
   the message names an ADR (`ADR-NNNN`) and an ADR is staged with it, so a rule and the
   reason for it land in one commit (ADR-0134). The files: `AGENTS.md` and the four phase
   documents; `scripts/audit/`, `scripts/hooks/` and `scripts/dev/status.sh`, whose
   "(expect 0)" rows the audit gates; `.github/workflows/`, which holds the release rules;
   `clippy.toml`, `rustfmt.toml`, `rust-toolchain.toml`, `deny.toml`, `.betterleaks.toml`;
   and a lint level in `Cargo.toml`.
2. **The message is in English**, as every document and commit here is.

Whether the owner approved the change is not something a hook can see; nothing checks it.
"""

import re
import subprocess
import sys

JAPANESE = re.compile("[぀-ヿ㐀-䶿一-鿿ｦ-ﾟ]")
ADR_NAME = re.compile(r"\bADR-\d{4}\b")
RULE_FILES = re.compile(
    r"^(AGENTS|PLANNING|CODING|TESTING|AUDITING)\.md$"
    r"|^(clippy|rustfmt|rust-toolchain|deny)\.toml$|^\.betterleaks\.toml$"
    r"|^scripts/(audit|hooks)/|^scripts/dev/status\.sh$|^\.github/workflows/"
)
# A lint level in a manifest is a rule too.
LINT_LEVEL = re.compile(r'^[+-]\s*[\w:]+\s*=\s*"(allow|warn|deny|forbid)"', re.MULTILINE)


def git(*args: str) -> str:
    return subprocess.run(["git", *args], capture_output=True, text=True, check=True).stdout


def main() -> int:
    with open(sys.argv[1], encoding="utf-8") as handle:
        message = "\n".join(l for l in handle.read().split("\n") if not l.startswith("#"))
    if JAPANESE.search(message):
        print("commit-msg: the message must be in English.", file=sys.stderr)
        return 1
    staged = git("diff", "--cached", "--name-only").split()
    rules = [f for f in staged if RULE_FILES.search(f)]
    manifests = [f for f in staged if f == "Cargo.toml" or re.match(r"^crates/[^/]+/Cargo\.toml$", f)]
    if manifests and LINT_LEVEL.search(git("diff", "--cached", "-U0", "--", *manifests)):
        rules.append("a lint level in " + ", ".join(manifests))
    if not rules:
        return 0
    adr_staged = any(re.match(r"^docs/adr/\d{4}-", f) for f in staged)
    if not ADR_NAME.search(message) or not adr_staged:
        print(
            "commit-msg: this changes a rule (" + ", ".join(rules) + "), so the message must "
            "name an ADR and an ADR must be staged with it (ADR-0134).",
            file=sys.stderr,
        )
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())

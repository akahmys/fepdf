# ADR-0149: The operations crate is named for what it holds

- **Status**: Accepted
- **Date**: 2026-12-18
- **Commit**: (see the commit that adds this file)
- **Amends**: [ADR-0144](0144-file-io-leaves-the-model-once-its-dependencies-point-one-way.md)

## Context

ADR-0144 planned the crate split into model, operations, I/O and the render bridge, and
the owner chose the operations crate's name on 2026-12-18. `fepdf-doc` read as `Document`
or as rustdoc. About 70% of it, `apply` and `operation` (16,594 of about 24,000 lines),
is the `Operation` vocabulary and its one interpreter.

Four rule files named the crate by its path or its name: `layering.py`,
`silent_branches.py` (`operation.rs`, `Quarter::from_degrees`), `unbounded_recursion.py`
(`cloning.rs`, `walk`) and `status.sh` (where `pub enum Operation` is searched). A rename
therefore changed the rules, and the `commit-msg` hook asks for a record.

## Decision

- **`fepdf-doc` is renamed `fepdf-ops`.** The directory moved with `git mv`. Every
  present-tense mention moved with it: Rust paths, the four manifests, the four rule
  files, and `ARCHITECTURE.md`, `CODING.md`, `README.md` and `TESTING.md`. That came to
  58 files and 153 sites.
- **What was written stays as written.** The ADRs and the ROADMAP's finished steps keep
  `fepdf-doc`, since they describe a crate of that name.
- **`__fepdf_doc__` is not the crate.** It is the name the script host gives the document
  object in JavaScript, and the rename leaves it alone.
- **Nothing else moves here.** FDF and XFDF go to `fepdf-io` in a commit of their own, so
  the rename reviews as a rename.

Measured on 2026-12-18: run against the renamed tree, the previous `silent_branches.py`
and `unbounded_recursion.py` each failed with a stale exemption naming
`crates/fepdf-doc/src/`. The new ones passed. `cargo fmt` reordered the imports the new
name sorts differently.

## Consequences

- `cargo test -p fepdf-ops` and `-p fepdf-ops` in any command replace the old name.
- A reader of an ADR older than this one maps `fepdf-doc` to `fepdf-ops`.

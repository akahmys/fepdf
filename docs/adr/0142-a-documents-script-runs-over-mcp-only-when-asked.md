# ADR-0142: A document's script runs over MCP only when asked

- **Status**: Accepted
- **Date**: 2026-10-29
- **Commit**: (see the commit that adds this file)

## Context

ROADMAP AE-8e. A field write ran the form's calculation scripts (12.6.3) in boa on every
frontend that writes fields:
- `fepdf edit fill` and `fepdf edit apply`;
- the MCP tools `set_form_field_value` and `apply_operation`;
- the window.

The scripts are the document's code, and whoever wrote the document wrote them.
[ADR-0140](0140-a-documents-script-runs-to-a-bound.md) bounded them, but not a recursion
through a builtin's callback (AE-8f), which still ran past a minute.

The callers differ in who chose the file. At the command line and in the window, a
person opened it. Over MCP, a model reading documents it did not write passes the file
on, and text in such a document can ask it to fill a field.

Measured on 2026-10-29, `qpdf --qdf` over the ten files in `samples/` found one,
`sample_02c.pdf`, with a calculation order. It carries `/CO` and seven `/JS` entries. A
default that does not run scripts changes the output for that one file, and only when
one of its fields is written.

## Decision

- **Over MCP, the scripts run only when asked.** `set_form_field_value` and
  `apply_operation` take `run_scripts`, which is false unless given.

  Without it nothing is declared, so the engine records the 12.6.3 violation it already
  had for an unwired caller. That violation names the fields that calculate and says they
  are now stale.
- **At the command line they still run by default.** `fill` and `apply` take
  `--no-scripts` to decline, with the same record.
- **The window is unchanged.** Writing a field there is the person's own act on a file
  they opened.

## Consequences

- An MCP caller that wants computed fields refreshed passes `run_scripts: true`. One that
  does not, gets the value it wrote and a record that the others are stale.
- `fepdf-mcp/tests/calculation_scope_test.rs` and `fepdf-cli/tests/page_commands_test.rs`
  hold both defaults. With the flag ignored, one test in each fails.
- Once AE-8f bounds every script, whether MCP should run them by default can be weighed
  again. The decision is not tied to it.

# ADR-0140: A document's script runs to a bound

- **Status**: Accepted
- **Date**: 2026-10-29
- **Commit**: (see the commit that adds this file)

## Context

ROADMAP AE-8d. `fepdf apply` and the MCP server's field writes run a form's calculation
scripts in boa, and a document's script is whoever wrote the document. boa bounds the
depth of recursion (512 frames) and the stack. It does not bound anything else: the loop
iteration limit defaults to `u64::MAX`. Measured on 2026-10-29, four calculation scripts
were each still running after a minute:
- `while (true) {}`;
- a `for (;;)` that calls a function;
- a recursion that calls itself twice to a depth of 64;
- the same recursion through `Array.prototype.forEach`.

Setting the loop limit alone would not have been enough, because boa counts it per call
frame. And the script ran inside `(function () { … }).call(doc)`. `Function.prototype.call`
is a builtin, and boa runs whatever a builtin calls synchronously, outside any budget, so
the whole script was out of reach.

## Decision

- **A script runs to an instruction budget.** `host.rs` evaluates through boa's
  `evaluate_async_with_budget`, polled by hand with a no-op waker. That call yields every
  10,000 units of boa's instruction cost, and the script is abandoned after 10,000 yields,
  10^8 in all. The bound counts instructions, not seconds, so a script stops at the same
  place on every machine. That is RR-15's determinism. A script stopped this way took
  about one second.
- **A loop stops at a million iterations** per call frame. This catches a loop inside a
  function a builtin calls back, which the budget cannot see.
- **The script is called as a method of the Doc**, `__fepdf_doc__.__fepdf_run__()`, not
  through `.call`, so its body runs as bytecode under the budget.
- A script stopped at either bound fails as `ScriptError::DidNotComplete`, naming the
  limit. `apply` and the MCP server already record a run that does not complete as a
  `Violation` of 12.6.3, saying that fields computed from it may be stale.

## Consequences

- `fepdf-script/tests/runaway_test.rs` holds the first three scripts, plus an ordinary
  loop of 10,000 iterations that still completes.
- **Not held: a recursion through a builtin's callback**, a getter or a `valueOf`. boa runs
  them outside the budget and has no other way to stop a run. A recursion that branches
  through `forEach` still runs on. ROADMAP AE-8f carries it, and it needs either an
  interrupt in boa or running the script where it can be stopped.

# ADR-0139: The MCP server reaches only the roots it is given

- **Status**: Accepted
- **Date**: 2026-10-29
- **Commit**: (see the commit that adds this file)

## Context

ROADMAP AE-8a. `fepdf-mcp`'s tools took any path the process could reach, for reading
and for writing. A tool's arguments come from a model, and the model reads the documents
those tools open. So text in a PDF addressed to the client could ask it to save over a
file, or to embed a private one, such as a key, in a document it then hands back. Nothing
between the model and the file system said no.

Sixteen argument names carried a path, across seventy tools. Only `output_path` writes.
One argument, `edit_object`'s `replace_with`, read a JPEG from disk under a name that did
not say so.

## Decision

- **Every call is checked at the one place it enters**: `FepdfServer::call_tool`, written
  by hand rather than left to `#[tool_handler]`, which writes the same delegation without
  the check. A resource read is checked in `read_resource`.
- **A path is found by its argument's name, at any depth.** The key ends in `path` or
  `paths`, begins `path_`, or is `files`. That way a tool added later is held without
  anyone remembering to. `replace_with` is renamed `replace_with_path`.
- **Each path must resolve under a root.** The roots are given as `--root DIR`, which may
  repeat; with none, the root is the working directory. Symbolic links in the existing
  part of a path are resolved before the comparison. In the part that does not exist yet,
  `..` is refused.
- **An `output_path` that exists is refused** unless the server was started with
  `--overwrite`.
- A refusal is the call's result, marked as an error, so the model reads why, as it does
  for any argument it got wrong.

## Consequences

- `tool_surface_test.rs` walks every tool's schema. An argument whose description speaks
  of a path or a file must have a path key's name, or be listed as not a path. It caught
  `replace_with`.
- `stdio_test.rs` starts the binary and drives it as a client does. It is the first test
  to do so, and the first run found that the binary answered nothing after `initialize`:
  - `run_server` did not wait on the running service, so the process exited after the
    handshake;
  - it served `tool_router()`, 60 tools, rather than `all_tools()`, 70;
  - it printed its greeting to stdout, which carries the protocol.

  All three are fixed, and the greeting goes to stderr. Removing the check fails two of
  its four tests; removing the wait fails all four.
- A client that wrote outside the working directory now has to name the directory with
  `--root`, and one that wrote over its outputs has to start the server with
  `--overwrite`.

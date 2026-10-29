# ADR-0141: Options that weaken each other are refused where every caller meets them

- **Status**: Accepted
- **Date**: 2026-10-29
- **Commit**: (see the commit that adds this file)

## Context

ROADMAP AE-8c. `fepdf-cli` refused `--owner-password` without `--encrypt-password` and
`--permissions` without encryption, and `fepdf-gui`'s export wizard dropped the other
handler's fields. The library refused neither, so a caller built on the facade, such as
`fepdf-mcp`, got the weaker file without a word. Measured on 2026-10-29 through
`save_with_options`:
- an owner password alone, and permissions alone, each saved a file that opened with no
  password and restricted nothing;
- an owner password beside certificates failed only after the output file had been
  created, and left it on disk;
- `save_signed` given a PKCS#12 archive together with a certificate and key signed with
  the archive and ignored the other two;
- the `Debug` output of `IngestionOptions` printed the password, and `SaveOptions` and
  `SignOptions` printed every secret they hold. A `Debug` line reaches logs and panic
  messages.

## Decision

- **`SaveOptions::check` refuses each save combination**, and `write_out` and the in-memory
  save call it before anything is created. The refusal names the clause the dropped
  option would have needed. The password-and-certificates refusal moved here from
  `apply_encryption`, so it too comes before the file exists.
- **`save_signed` refuses two identities** before decoding either.
- **`Debug` prints whether a secret is set**, not the secret itself, for both passwords
  in `SaveOptions`, the key and archive in `SignOptions`, and the password in
  `IngestionOptions`.
- The frontends' own checks stay. They speak in their own flags and refuse earlier. The
  library's checks are what a caller without such a check meets.

## Consequences

- `fepdf/tests/suite/option_combination_test.rs` holds each combination and the `Debug`
  output. Removing the checks fails four of its six tests.
- Not examined at first: in `IngestionOptions`, `recipient_pkcs12` silently took
  precedence over `recipient`, and `sublime_metadata` did nothing without
  `active_refinement`. ROADMAP AE-8g then refused the first when the document is opened,
  as `save_signed` refuses two signing identities. It left the second, because
  `--no-refinement` alone sets that pair, and both the flag and the field already say
  that metadata is not settled without refinement.

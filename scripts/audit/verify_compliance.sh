#!/bin/bash
# Ferruginous RR-15 & ISO 32000-2 Compliance Auditor v6.0
# Enforces rules defined in CODING.md and AUDITING.md
set -e

ERROR=0

# Empty, which takes precedence over `rustflags` in any cargo configuration, so no setting
# outside the repository can switch a lint off for this run (ADR-0133).
export RUSTFLAGS=
# Every crate in the workspace, derived rather than listed.
#
# It named eleven, and `fepdf-script` was added as a twelfth without being added here —
# so the audit reported PASSED having never looked at the new crate. That is the same
# shape `status.sh` carried in three rows: a check that names its places keeps passing
# while the thing it should be checking grows next to it. Deriving means a crate added
# tomorrow is audited on the day it appears.
TARGET_DIRS=$(find crates -maxdepth 2 -type d -name src | sort | tr '\n' ' ')

# Ensure cargo is available
if ! command -v cargo &> /dev/null; then
    if [ -x "$HOME/.cargo/bin/cargo" ]; then
        PATH="$HOME/.cargo/bin:$PATH"
    else
        echo "Error: cargo command not found"
        exit 1
    fi
fi

echo "=== fepdf Compliance Audit Starting ==="
echo "Rules: CODING.md (RR-15) & AUDITING.md (cargo-deny / betterleaks)"

# Emits "<start> <end>" line ranges for every #[cfg(test)] module in $1.
#
# Rules 2, 10 and 11 exempt test code. They used to do that by checking whether
# "mod tests" appeared anywhere above the hit, which exempts the entire rest of
# the file once such a module exists -- correct only because every inline test
# module currently sits at the end of its file. Brace tracking removes that
# dependency, so a test module placed mid-file no longer blinds the audit.
cfg_test_ranges() {
    awk '
    /#\[cfg\(test\)\]/ { pending = 1 }
    pending && /^[[:space:]]*(pub )?mod [A-Za-z_][A-Za-z0-9_]*[[:space:]]*\{/ {
        start = FNR
        depth = gsub(/\{/, "{") - gsub(/\}/, "}")
        inmod = 1; pending = 0
        if (depth <= 0) { print start, FNR; inmod = 0 }
        next
    }
    inmod {
        depth += gsub(/\{/, "{") - gsub(/\}/, "}")
        if (depth <= 0) { print start, FNR; inmod = 0 }
    }
    END { if (inmod) print start, FNR }
    ' "$1"
}

# True when line $2 of file $1 sits inside a #[cfg(test)] module.
# $3 optionally carries pre-computed ranges to avoid re-scanning per hit.
is_test_line() {
    local line=$2 ranges=${3-}
    [ -n "$ranges" ] || ranges=$(cfg_test_ranges "$1")
    local start end
    while read -r start end; do
        [ -n "$start" ] || continue
        if [ "$line" -ge "$start" ] && [ "$line" -le "$end" ]; then return 0; fi
    done <<< "$ranges"
    return 1
}

# Rule 1, function length, is clippy's `too_many_lines` at `clippy.toml`'s threshold, held by
# the clippy step below with every other lint `[workspace.lints]` sets (ADR-0133). An awk
# count stood here; it skipped tests and read `// RR-15 Limit` comments as exemptions.

# Rule 1's second limit: no impl block in production code past 800 lines (ADR-0106).
echo "[Rule 1] Checking impl block length..."
python3 scripts/audit/impl_length.py || { echo "  FAIL: impl_length.py said so above"; ERROR=1; }

# Rule 2: Panic Exclusion, held by clippy over production code (ROADMAP Z-3).
#
# **This was a grep for `.unwrap(` and `.expect(`, and measuring it against clippy on
# 2026-10-09 found nine panics it passed**: `panic!` and `unreachable!`, which it did not
# look for; an `.expect(` written on the line after its receiver; and three `.unwrap()`s
# exempted by a `// RR-15 Safe` comment, which nothing checked the reason of. One of the
# `panic!`s took the CLI down on an unreadable `--recipient-key`. clippy reads the code
# rather than the text, so none of those shapes passes. `--lib --bins` is the scope the
# grep had, production code; tests and examples may panic. A real exemption is
# `#[allow(clippy::unwrap_used, reason = "...")]`, whose reason the compiler keeps.
# `indexing_slicing` joined on 2026-10-10, when the 796 indexes and slices the first count
# found were all gone: `data[i]` on a hostile file is a panic the other lints do not see.
echo "[Rule 2] Checking for panics in production code (clippy)..."
if rule2_out=$(cargo clippy --workspace --lib --bins --quiet -- \
    -A clippy::all -A clippy::pedantic -A clippy::nursery \
    -D clippy::unwrap_used -D clippy::expect_used -D clippy::panic \
    -D clippy::unreachable -D clippy::todo -D clippy::unimplemented \
    -D clippy::indexing_slicing 2>&1); then
    echo "  PASS"
else
    echo "$rule2_out" | grep -E "^(error|  *-->)" | head -40
    echo "  FAIL: clippy found a panic in production code (Rule 2)"
    ERROR=1
fi

# Rule 3: No Unsafe
# Rules 3 and 7 are enforced by rustc, not here. `unsafe_code = "forbid"` fails the build
# on an `unsafe` block, and a `static mut` cannot be read without one — both verified on
# 2026-08-29 by adding each to fepdf-model and watching cargo build fail. The greps that
# used to sit here were weaker than the compiler: they matched `unsafe {` and missed
# `unsafe(`, and they ran after a build that had already succeeded.

# Rule 5: No wildcard match arms over domain enums.
#
# A plain grep cannot enforce this: matching on &str, u8 or usize *requires* a
# wildcard, so a textual search for "_ =>" reports hundreds of unavoidable hits.
# clippy::wildcard_enum_match_arm is type-aware and fires only on enums.
#
# Types whose variant set is fixed by ISO 32000-2 (the object and operator
# taxonomy), or owned by an external crate as #[non_exhaustive]. See CODING.md
# Rule 5 for why these are exempt.
RULE5_EXEMPT_TYPES="Object|Token|Command|IrObject|RefinedObject|Data|Fields"
# Files whose `match self` is over one of the exempt types above. `Self` is not
# exempt anywhere else, so a self-match on a new domain enum still fails. ADR-0148
# took `refine/mod.rs` off, which had no `match self` left to exempt.
RULE5_EXEMPT_SELF="crates/fepdf-model/src/object.rs\
|crates/fepdf-model/src/object/sublimation.rs"

echo "[Rule 5] Checking wildcard match arms over domain enums..."
rule5_raw=$(cargo clippy --workspace --all-targets --quiet -- \
    -W clippy::wildcard_enum_match_arm \
    -A clippy::all -A clippy::pedantic -A clippy::nursery 2>&1 \
    | grep -E "^[[:space:]]+--> |help: try" \
    | awk '
        /^[[:space:]]*--> / { if (loc != "") print loc "\t"; loc = $0; next }
        /help: try/ { if (loc != "") { print loc "\t" $0; loc = "" } }
        END { if (loc != "") print loc "\t" }
      ' || true)

rule5_failed=0
while IFS= read -r entry; do
    [ -z "$entry" ] && continue
    loc=$(echo "$entry" | sed -E 's/^[[:space:]]*--> ([^[:space:]]+).*/\1/')
    suggestion=$(echo "$entry" | sed -E 's/.*help: try: //')

    # Every enum named in clippy's suggested arm list, minus the exempt ones.
    residue=$(echo "$suggestion" \
        | grep -oE "\b[A-Z][A-Za-z0-9_]*::[A-Z][A-Za-z0-9_]*" \
        | sed -E 's/::.*//' | sort -u \
        | grep -vE "^($RULE5_EXEMPT_TYPES)\$" || true)

    if echo "$residue" | grep -q "^Self\$"; then
        if echo "${loc%%:*}" | grep -qE "^($RULE5_EXEMPT_SELF)\$"; then
            residue=$(echo "$residue" | grep -v "^Self\$" || true)
        fi
    fi

    residue=$(echo "$residue" | grep -v '^$' || true)
    if [ -n "$residue" ]; then
        echo "  FAIL: $loc wildcard over domain enum: $(echo "$residue" | tr '\n' ' ')"
        ERROR=1
        rule5_failed=1
    fi
done <<< "$rule5_raw"
[ "$rule5_failed" -eq 0 ] && echo "  PASS"

# Rule 20's blind spot, which Rule 5 above cannot reach: `/ShadingType`, `/V`, `/LC` and
# `/LJ` arrive as integers out of a file, so a `match` on one *needs* a wildcard and
# `clippy::wildcard_enum_match_arm` never fires on it.
#
# `silent_branches.py` is a count and not a verdict on purpose — its own docstring says
# why, and an unknown `/V` that makes the open fail is loud enough without a Decision. So
# what is gated here is the verdict it does have: **an exemption naming a site that no
# longer matches a silent arm**, which reads as a check still being made and is not one.
# `status.sh` has run this tool since it was written and nothing consumed its exit code,
# so that verdict has been reachable and unread.
echo "[Rule 20] Checking wildcard arms over a file's numeric value..."
if silent_out=$(python3 scripts/audit/silent_branches.py 2>&1); then
    echo "  PASS ($(echo "$silent_out" | grep -oE '^[0-9]+ silent wildcard arms.*'))"
else
    echo "$silent_out" | grep -E "^STALE EXEMPTION" | sed 's/^/  FAIL: /'
    ERROR=1
fi

# Rule 10 is clippy's `disallowed_types` over the types `clippy.toml` names, everywhere and
# not only in the core crates the grep that stood here read (ADR-0133).

# Rule 11: Explicit Error Transparency
echo "[Rule 11] Checking for String/anyhow errors in Result..."
rule11_failed=0
while read -r file; do
    if [[ $file == *"crates/fepdf-mcp"* || $file == *"crates/fepdf-cli"* || $file == *"crates/fepdf-gui/src/main.rs"* ]]; then continue; fi
    ranges=$(cfg_test_ranges "$file")
    while read -r line; do
        lnum=${line%%:*}
        if ! is_test_line "$file" "$lnum" "$ranges"; then
            echo "  FAIL: $file:$line"
            ERROR=1
            rule11_failed=1
        fi
    done < <(grep -nE "\\bResult<[^,<>]+(<[^<>]+(,[^<>]+)*>)*[^,<>]* *, *String *>|anyhow!" "$file")
done < <(find $TARGET_DIRS -name "*.rs" | grep -vE "(tests|examples|src/bin)")
[ "$rule11_failed" -eq 0 ] && echo "  PASS"

# Rule 13: Zero Silent Swallowing
echo "[Rule 13] Checking for filter_map(Result::ok)..."
grep -rn "filter_map(Result::ok)" $TARGET_DIRS --include="*.rs" && { echo "  FAIL: Silent swallowing found"; ERROR=1; } || echo "  PASS"

echo "[Rule 13] Checking for a Result discarded by \`let _ =\`..."
python3 scripts/audit/discarded_results.py || { echo "  FAIL: discarded_results.py said so above"; ERROR=1; }

# Rule 14: Test Code Separation (No dedicated test files inside src/)
echo "[Rule 14] Checking test code separation (no standalone test files in src/)..."
stray_tests=$(find $TARGET_DIRS -path "*/src/*" \
    \( -name "*_test*.rs" -o -name "test_*.rs" -o -name "tests.rs" -o -name "test.rs" \) || true)
# A test is `#[ignore]`d for one reason only: it reads a file the repository does not hold
# (`samples/`, `docs/specs/`), so CI skips it and the local gate runs it with
# `--include-ignored` (TESTING.md §2). Ignored for any other reason, a test is switched off.
other_ignores=$(grep -rn --include='*.rs' '#\[ignore' crates | grep -v '#\[ignore = "needs ' \
    | grep -v '^[^:]*:[0-9]*: *//' || true)
if [ -n "$stray_tests" ]; then
    echo "  FAIL: Standalone test files found inside src/: $stray_tests"
    ERROR=1
elif [ -n "$other_ignores" ]; then
    echo "$other_ignores"
    echo "  FAIL: a test is ignored for something other than a file the repository does not hold"
    ERROR=1
else
    echo "  PASS ($(grep -rh --include='*.rs' '#\[ignore = "needs ' crates | wc -l | tr -d ' ') ignored as needing a local file)"
fi

# Rule 15: Clone Restriction
echo "[Rule 15] Checking for excessive cloning..."
while read -r file; do
    clones=$(grep -o "\.clone()" "$file" | wc -l)
    if [ "$clones" -gt 15 ]; then
        echo "  WARN: High clone density in $file ($clones clones)"
    fi
done < <(find $TARGET_DIRS -name "*.rs")

# The dependency versions are the ones `Cargo.lock` records (ADR-0150).
#
# The lock was ignored from the first commit until 2026-12-18, so a clone resolved
# whatever was newest that day. That day a clone and this checkout differed in 242 of 573
# packages, and zune-jpeg 0.5.15 against 0.5.17 decoded 16 of 17 DCT images in one sample
# to different pixels: the same commit wrote different bytes depending on when it was
# built. This step runs before any other `cargo`, which would rewrite a stale lock and
# hide it.
echo "[Lock] Checking Cargo.lock is tracked and matches the manifests..."
if ! git ls-files --error-unmatch Cargo.lock >/dev/null 2>&1; then
    echo "  FAIL: Cargo.lock is not tracked, so a clone resolves its own versions"
    ERROR=1
elif ! cargo metadata --locked --format-version 1 >/dev/null 2>&1; then
    echo "  FAIL: Cargo.lock does not match the manifests; build once and commit the lock"
    ERROR=1
fi

# MSRV & Workspace Check
#
# `cargo check` was the whole of this, which compiles against the installed toolchain and
# says nothing about the version three documents claim. `msrv_check.sh` existed for that
# and was called by nothing.
echo "[MSRV] Checking the stated minimum, the pin, and the compiler running..."
bash scripts/audit/msrv_check.sh || ERROR=1
# And that the version it states can actually build this. `msrv_check.sh` compares
# documents and reads the running compiler; it cannot say whether the *minimum* compiles
# anything, and until 2026-09-23 it did not — one test inferred a type 1.97 coerces and
# 1.94 does not. 73 s warm (W-T3).
echo "[MSRV] Checking the stated minimum builds the workspace..."
bash scripts/audit/msrv_build.sh || ERROR=1
# **What this buys, measured 2026-09-23, because the roadmap had it wrong twice.**
#
# It is not the five minutes W-T1 recorded: it is **34.5 seconds**, because it builds no
# test target. The clippy pass below is a superset of it in *targets*, and gains nothing
# from it in cache — clippy after this takes 285 s against 266 s run on its own.
#
# What it is not a subset of is the **feature resolution**. Without `--all-targets` the
# dev-dependencies are out of the graph, so this asks whether the workspace compiles as a
# library consumer gets it. Today the two resolutions are identical —
# `cargo tree -e features --edges normal,build` against `--edges normal,build,dev` differs
# only on `fepdf-fixtures`, which nothing depends on outside dev — and they are identical
# because `[workspace.dependencies]` states every feature centrally. The day a
# `[dev-dependencies]` entry carries `features = [...]` for a package `src/` also uses,
# they diverge, and this line is what notices. That is what the 34.5 seconds are for; it
# is not a duplicate of the clippy pass.
echo "[MSRV] Checking Rust workspace compilation..."
cargo check --quiet || ERROR=1

# Clippy audit
#
# Labelled [Rule 17] until 2026-08-29, which was a different rule sharing the number —
# CODING.md's Rule 17 was retired the same day. This is the enforcement column for Rules
# 4 and 5.
#
# --all-targets so that tests, examples and benches are linted too. Without it
# those targets were never checked, and lint debt accumulated there unseen.
echo "[Clippy] Running clippy audit..."
# A banned path in `clippy.toml` that names nothing is a warning `-D warnings` does not
# promote, and clippy exits 0 with the ban doing nothing; so the output is read for it
# (ADR-0133). Shown 2026-10-25 with `HashSetX`: one warning, exit 0.
clippy_out=$(cargo clippy --workspace --all-targets -- -D warnings 2>&1) || { echo "$clippy_out" | grep -E "^(error|warning)" -A6 | head -60; ERROR=1; }
if grep -q "does not refer to a reachable" <<<"$clippy_out"; then
    grep "does not refer to a reachable" <<<"$clippy_out" | sort -u
    echo "  FAIL: clippy.toml names a path that resolves to nothing, so its ban does nothing"
    ERROR=1
fi

# Rule 9: Pure Rust
#
# The line is compiled foreign source, not FFI — `std` links libc and always will, so a
# rule against FFI would be a rule against the language. What no Rust tool audits is a
# vendored C library: clippy, the `unsafe` ban and the rest of RR-15 stop at the language
# boundary. `cc` is how a Rust build compiles C and nothing compiles C without it, so its
# absence from every member's tree is the whole check.
#
# It was written after three dependencies were removed to make it pass, two of which no
# line of code referenced (ADR-0024).
#
# **It checked one target, and said so nowhere.** `cargo tree` without `--target` sees
# the host, so the check answered "does this compile C *here*" while CODING.md called it
# exact. `--target all` finds one: `chrono` -> `iana-time-zone` ->
# `iana-time-zone-haiku`, a build dependency that exists only on Haiku.
#
# That one is out of scope on purpose rather than by accident. ADR-0024 drew the line at
# whether a build compiles foreign source, and this build never does on a platform this
# engine is built for. So the targets are named, and naming four is strictly stronger
# than reading whichever machine happens to run the audit — measured, `cc` appears on
# none of them.
#
# A target added to this list is a claim that the engine is built for it. Haiku is not on
# it, and `cargo tree -p fepdf --target all -i cc` is how to see what that costs.
RULE9_TARGETS="x86_64-unknown-linux-gnu x86_64-pc-windows-msvc aarch64-apple-darwin wasm32-unknown-unknown"
# Named exemptions, in the shape Rule 5's are — and named by the **crate that compiles
# the C**, not by the member that reaches it.
#
# `wayland-backend` builds a C shim, and `fepdf-gui` reaches it three ways on Linux:
# `rfd` -> `ashpd`, and `winit` -> `smithay-client-toolkit` twice over. Dropping it means
# an X11-only Linux GUI, and that is a worse product in 2026 — decided, not deferred
# (ADR-0033).
#
# **Exempting `fepdf-gui(linux)` instead would hide the next one.** The GUI would be free
# to acquire a different C-compiling dependency and this check would keep saying PASS.
# Naming the cause means Wayland is forgiven and nothing else is.
#
# This was not new when the check found it; it was newly visible. `cargo tree` ran with no
# `--target`, so a Linux GUI build had been compiling C for as long as the GUI had a Linux
# target while Rule 9 reported PASS.
RULE9_EXEMPT_CRATES="wayland-backend"
echo "[Rule 9] Checking for dependencies that compile C..."
C_BUILDERS=""
for member in $(cargo metadata --no-deps --format-version 1 2>/dev/null \
        | python3 -c "import sys,json;print(' '.join(p['name'] for p in json.load(sys.stdin)['packages']))"); do
    for triple in $RULE9_TARGETS; do
        cargo tree -p "$member" --target "$triple" --edges normal,build --prefix none \
            2>/dev/null | grep -q '^cc v' || continue
        # Which crate actually compiles the C. Everything that is not exempt is a failure,
        # so a new one is caught even where an old one is forgiven.
        for culprit in $(cargo tree -p "$member" --target "$triple" --edges normal,build \
                -i cc --depth 1 --prefix none 2>/dev/null \
                | awk '$1 != "cc" && NF { print $1 }' | sort -u); do
            case " $RULE9_EXEMPT_CRATES " in
                *" $culprit "*) ;;
                *) C_BUILDERS="$C_BUILDERS $member($triple):$culprit" ;;
            esac
        done
    done
done
if [ -n "$C_BUILDERS" ]; then
    echo "  FAIL: these crates pull a dependency that compiles C:$C_BUILDERS"
    for entry in $C_BUILDERS; do
        member=${entry%%(*}
        rest=${entry#*(}
        triple=${rest%%)*}
        cargo tree -p "$member" --target "$triple" --edges normal,build -i cc 2>/dev/null \
            | head -8 | sed 's/^/    /'
    done
    ERROR=1
else
    echo "  PASS (exempt, recorded: $RULE9_EXEMPT_CRATES)"
fi

# Rule 19: Formatting
#
# Previously only `make fmt` checked this, and nothing forced anyone to run it,
# Rule 6: Stack Safety
#
# This column read "Code review" until 2026-09-06, and review missed five walks. A
# four-object file crashed `inspect catalog` (ADR-0060), two operations aborted on a
# cyclic `/K` or `/Kids` (ADR-0061), and the writer's page walk was safe only because the
# reader expanded a cyclic page tree first (ADR-0062). The script's own first run then
# found a sixth that none of those sweeps had: a Type0 font whose `/DescendantFonts`
# names itself aborted `inspect audit` on five objects.
#
# It reports only walks over a *document's* graph, because those are the ones a file can
# make into a loop; a recursion over an owned Rust tree is counted and not reported.
echo "[Rule 6] Checking for unbounded recursion over a document's graph..."
if python3 scripts/audit/unbounded_recursion.py > /tmp/fepdf_rule6.$$ 2>&1; then
    echo "  PASS ($(grep -c '^  crates' /tmp/fepdf_rule6.$$ | tr -d ' ') exempt, each with its guard named)"
else
    echo "  FAIL:"
    sed 's/^/    /' /tmp/fepdf_rule6.$$
    ERROR=1
fi
rm -f /tmp/fepdf_rule6.$$

# so diffs accumulated silently while the audit stayed green. Rule 1 reads the
# "// RR-15 Limit:" marker from a function's signature region rather than its
# fn line precisely so that formatting and the audit can both hold at once.
echo "[Docs] Checking tense, links and the ADR index..."
python3 scripts/audit/documents.py || { echo "  FAIL: documents.py said so above"; ERROR=1; }
# `documents.py` reads relative links; an intra-doc link is rustdoc's to resolve, and 52
# in source resolved to nothing, or named a private item, while nothing ran it (ROADMAP
# Y-F8). Cargo's own warnings count too: the CLI's binary and the facade both documented
# as `fepdf`, one over the other.
doc_out=$(RUSTDOCFLAGS="-D warnings" cargo doc --workspace --no-deps -q 2>&1) \
    && ! grep -q "warning" <<<"$doc_out" \
    || { echo "$doc_out"; echo "  FAIL: cargo doc warned"; ERROR=1; }

# `status.sh` measured both of these and nothing gated on either, so a frontend gained a
# dependency on another crate above the facade and this file said AUDIT PASSED anyway
# (ADR-0082).
# `status.sh` labels a row "(expect 0)" when anything else is a defect, and six of those
# rows were in no gate: on 2026-10-06 "dependencies nothing references" read 3, the three
# a new crate copied from the one it split from, and the audit passed. The rows are read
# from `status.sh` itself, so the measurement has one home (AGENTS.md 1 and 4).
echo "[Status] Checking the rows status.sh expects to read 0..."
expected=$(./scripts/dev/status.sh 2>/dev/null | sed $'s/\x1b\\[[0-9;]*m//g' | grep "(expect 0)")
if [ -z "$expected" ]; then
    echo "  FAIL: status.sh printed no row expecting 0"; ERROR=1
else
    off=$(printf '%s\n' "$expected" | awk -F'[(]expect 0[)]' '{split($2, v, " "); if (v[1] != "0" && v[1] != "none") print}')
    if [ -n "$off" ]; then
        printf '%s\n' "$off"; echo "  FAIL: a row status.sh expects to read 0 does not"; ERROR=1
    else
        echo "  PASS ($(printf '%s\n' "$expected" | wc -l | tr -d ' ') rows)"
    fi
fi

echo "[Rules A, D] Checking the facade's boundary in both directions..."
python3 scripts/audit/layering.py || { echo "  FAIL: layering.py said so above"; ERROR=1; }

# Two icons drew nothing and the palette governed less than half the colours on screen,
# and both held for as long as nothing looked. A rule the audit does not run is a comment
# (AGENTS.md 4), and these two are the only entries in CODING.md §4 a script can hold.
echo "[Rule UI-1] Checking that every icon codepoint resolves to a glyph..."
python3 scripts/audit/icon_glyphs.py || { echo "  FAIL: icon_glyphs.py said so above"; ERROR=1; }

echo "[Rule UI-9] Checking that colours are written in the palette..."
python3 scripts/audit/palette.py || { echo "  FAIL: palette.py said so above"; ERROR=1; }

echo "[Rule UI-11] Checking that dimensions come from the scales..."
python3 scripts/audit/dimensions.py || { echo "  FAIL: dimensions.py said so above"; ERROR=1; }

echo "[Rule UI-5] Checking that user-facing strings are locale keys..."
python3 scripts/audit/strings.py || { echo "  FAIL: strings.py said so above"; ERROR=1; }

echo "[Rule UI-2] Checking that icon controls carry a name..."
python3 scripts/audit/widget_names.py || { echo "  FAIL: widget_names.py said so above"; ERROR=1; }

echo "[Rule UI-6] Checking that every change to the document is recorded..."
python3 scripts/audit/history.py || { echo "  FAIL: history.py said so above"; ERROR=1; }

echo "[Rule UI-8] Checking the palette's contrast..."
python3 scripts/audit/contrast.py || { echo "  FAIL: contrast.py said so above"; ERROR=1; }

echo "[Rules UI-4, UI-12] Checking that every feature has one door..."
python3 scripts/audit/reachability.py || { echo "  FAIL: reachability.py said so above"; ERROR=1; }

echo "[Rule UI-10] Checking that the accent means one thing..."
python3 scripts/audit/accent.py || { echo "  FAIL: accent.py said so above"; ERROR=1; }

echo "[Rule UI-7] Checking that work the reader waits for says so..."
python3 scripts/audit/progress.py || { echo "  FAIL: progress.py said so above"; ERROR=1; }

echo "[Rule UI-14] Checking that each act names the view that answers it..."
python3 scripts/audit/surfaces.py || { echo "  FAIL: surfaces.py said so above"; ERROR=1; }

echo "[Rule 19] Checking formatting..."
if cargo fmt --all --check > /dev/null 2>&1; then
    echo "  PASS"
else
    fmt_files=$(cargo fmt --all --check 2>/dev/null \
        | grep -E "^Diff in" | sed -E 's|^Diff in ||; s|:[0-9]+:$||' | sort -u)
    echo "  FAIL: not formatted. Run 'cargo fmt --all'. Files:"
    echo "$fmt_files" | sed 's/^/    /'
    ERROR=1
fi

# Rules 21 and 22: a dependency is declared once, in [workspace.dependencies] (ADR-0132), and
# every member inherits [workspace.lints] (ADR-0133).
echo "[Rules 21, 22] Checking that every member inherits the workspace lints and dependencies..."
python3 scripts/audit/manifests.py || { echo "  FAIL: manifests.py said so above"; ERROR=1; }

# Rule 16: License Compliance via cargo-deny
echo "[Rule 16] Checking for license compliance (cargo-deny)..."
cargo deny check licenses || ERROR=1

# Rule 18: Secret & PII Protection via betterleaks
echo "[Rule 18] Checking for secrets and PII (betterleaks)..."
# `.betterleaks.toml` must extend the default rules: without `[extend]` the file's own
# rules are the only ones, and it has none, so this step scanned with zero rules and
# passed every file (ADR-0130). The rule count is checked so that cannot recur unseen.
#
# And the file is named on every scan: betterleaks 1.10 reads a `.betterleaks.toml` in the
# scanned directory only when told to, so from 2026-11-05 every scan here and in the hooks
# ran on the defaults alone, with no path rule and no allowlist, and the count above, which
# the defaults meet, saw nothing (ADR-0147). The canary is a path the file's own rule must
# find, built here so that this script does not hold one.
BL_CONFIG=.betterleaks.toml
rule18_rules=$(betterleaks config check -c "$BL_CONFIG" 2>&1 | sed -nE 's/^OK: ([0-9]+) rules.*/\1/p')
if [ "${rule18_rules:-0}" -lt 100 ]; then
    echo "  FAIL: betterleaks loaded ${rule18_rules:-no} rules from $BL_CONFIG"; ERROR=1
fi
if printf '/%s/canary/project\n' Users | betterleaks stdin --no-banner --redact -c "$BL_CONFIG" >/dev/null 2>&1; then
    echo "  FAIL: $BL_CONFIG's own rule did not fire, so the file is not what was scanned with"; ERROR=1
fi
betterleaks dir . --no-banner --redact -c "$BL_CONFIG" || ERROR=1
# The history too, with the same rules: a commit made with --no-verify skipped the
# hooks (ADR-0137). From RULE18_HISTORY_FROM on, because sixteen commits up to it carry
# absolute paths into the owner's home directory and are already public; rewriting them is
# the owner's decision, as the personal data before RULE18_PERSONAL_FROM is.
RULE18_HISTORY_FROM=8d62800
# A clone without the starting commit cannot be scanned from it. CI's checkout was one
# commit deep from 2026-10-26 to 2026-12-18, git refused the range, and that read as
# "a secret in the history" on every run (ADR-0151). So it is named for what it is, and
# fails: a scan that cannot reach the history has not checked it.
if ! git cat-file -e "$RULE18_HISTORY_FROM^{commit}" 2>/dev/null; then
    echo "  FAIL: $RULE18_HISTORY_FROM is not in this clone, so the history cannot be scanned; fetch it whole (fetch-depth: 0)"
    ERROR=1
elif git rev-parse --verify -q HEAD >/dev/null; then
    betterleaks git . --no-banner --redact -c "$BL_CONFIG" --log-opts="$RULE18_HISTORY_FROM..HEAD" >/dev/null 2>&1 \
        || { echo "  FAIL: a secret or a path outside the project in the history"; ERROR=1; }
fi
python3 scripts/audit/paths.py || ERROR=1
# Personal data, by rules kept outside every repository, since a committed rule naming
# a person leaks the name (ADR-0130). Absent on CI, and said so rather than passed.
#
# The history is read from RULE18_PERSONAL_FROM on, because the commits before it are
# known to carry the owner's name and are already public; whether to rewrite them is the
# owner's decision, recorded in ADR-0130. Messages and authors are read for all of it.
RULE18_PERSONAL_FROM=49befc1
PERSONAL="${FEPDF_PERSONAL_LEAKS:-$HOME/.config/betterleaks/personal.toml}"
if [ -f "$PERSONAL" ]; then
    betterleaks dir . --no-banner --redact -c "$PERSONAL" >/dev/null 2>&1 \
        || { echo "  FAIL: personal data in the working tree"; ERROR=1; }
    betterleaks git . --no-banner --redact -c "$PERSONAL" \
        --log-opts="$RULE18_PERSONAL_FROM..HEAD" >/dev/null 2>&1 \
        || { echo "  FAIL: personal data in history since $RULE18_PERSONAL_FROM"; ERROR=1; }
    git log --format='%an%n%ae%n%cn%n%ce%n%B' \
        | betterleaks stdin --no-banner --redact -c "$PERSONAL" >/dev/null 2>&1 \
        || { echo "  FAIL: personal data in a commit message or author"; ERROR=1; }
elif [ "${GITHUB_ACTIONS:-}" = "true" ]; then
    # The rules name the owner, so they are on the owner's machines and not on a runner.
    echo "  (on CI, which holds no personal rules: personal data is scanned by the hooks and the local audit)"
else
    # Fails closed: a machine without the rules would otherwise pass unscanned (ADR-0137).
    echo "  FAIL: no personal rules at $PERSONAL (AUDITING.md §2)"; ERROR=1
fi

if [ $ERROR -eq 1 ]; then
    echo "=== AUDIT FAILED ==="
    exit 1
else
    echo "=== AUDIT PASSED ==="
    exit 0
fi

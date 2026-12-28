#!/bin/bash
# Runs every merge gate from the repository root and exits non-zero when any gate or test fails,
# so `bash tools/gates.sh && git commit` never commits a red tree. A failed gate prints the part of
# its output that says what broke (failing tests with their panic messages, compiler errors, or
# the diff); the complete output stays in the log folder the last line names.
# plans/regression-ledger.tsv names the checks marked "guard:" as what stops a past breakage, and
# tools/guardrails.ts fails when one goes.
set -uo pipefail
cd "$(dirname "$0")/.."
# guard: target-dir
if [ -n "${CARGO_TARGET_DIR:-}" ] && [ "$(cd "$CARGO_TARGET_DIR" 2>/dev/null && pwd -P)" != "$(pwd -P)/target" ]; then
    echo "GATE FAILED: CARGO_TARGET_DIR is $CARGO_TARGET_DIR, not this checkout's target/. Cargo would reuse tests built from another tree's sources. Unset CARGO_TARGET_DIR, then run tools/gates.sh again."
    exit 1
fi
# guard: cargo-home
if [ -n "${CARGO_HOME:-}" ] && [ "$CARGO_HOME" != "$HOME/.cargo" ]; then
    echo "GATE FAILED: CARGO_HOME is $CARGO_HOME, not $HOME/.cargo. Cargo would rebuild every dependency, and again for the next normal build. Unset CARGO_HOME, then run tools/gates.sh again."
    exit 1
fi
# guard: windows
if ! command -v cargo-xwin >/dev/null; then
    echo "GATE FAILED: cargo-xwin is missing, so nothing would check the Windows build. Run the gates inside nix develop."
    exit 1
fi
zed="${ZED_CHECKOUT:-../zed}"
log="$(mktemp -d)"
features=test-support,gpui_platform/runtime_shaders
schedules="${QUIRE_GATE_SCHEDULES:-200}"
# Every folder in crates/ is a package of its own name, so a new crate is checked from its first commit.
core=()
for folder in crates/*/; do
    crate="$(basename "$folder")"
    [ "$crate" = quire ] || core+=(-p "$crate")
done

# The lines of a gate's log that say why it failed. `tests`: each failing test's output, then
# cargo's rerun lines. `errors`: from the first compiler or script error. `head` and `tail`: that
# end of the log.
excerpt() {
    case "$1" in
    tests)
        if grep -qE '^---- .* ----$|^error: test failed' "$2"; then
            awk '/^---- .* ----$/ { left = 30 } /^failures:$/ { left = 0 } left > 0 { print; left-- }' "$2" | head -200
            # A test binary that died (abort, signal) has no failure block: show what led up to it.
            grep -B15 -A3 "process didn't exit successfully" "$2" | head -60
            grep -E '^error: test failed' "$2"
        else
            excerpt errors "$2"
        fi
        ;;
    errors)
        if grep -qE '^(error|Error|AssertionError|Replay:)|panicked at' "$2"; then
            awk '/^(error|Error|AssertionError|Replay:)|panicked at/ { found = 1 } found' "$2" | head -80
        else
            tail -n 40 "$2"
        fi
        ;;
    head) head -n 80 "$2" ;;
    *) tail -n 40 "$2" ;;
    esac
}

# gate NAME LOG EXCERPT COMMAND...: runs one gate, timing it, and stops the run when it fails.
gate() {
    local name="$1" file="$log/$2" kind="$3" start=$SECONDS
    shift 3
    if "$@" >"$file" 2>&1; then
        echo "ok ($((SECONDS - start))s): $name"
        return
    fi
    echo "----- $name -----"
    excerpt "$kind" "$file"
    echo "-----"
    echo "GATE FAILED: $name. Fix it, then run tools/gates.sh again. Full output: $file${repeat:-}"
    exit 1
}

tests() {
    cargo test --no-fail-fast -p quire "${core[@]}" --locked --features "quire/$features"
}

# guard: guardrails
gate "the text rules and the regression ledger" guardrails head bun tools/guardrails.ts
cat "$log/guardrails"
# guard: fmt
gate "cargo fmt --check" fmt head cargo fmt --check
# guard: clippy
gate "clippy on the core crates" clippy-core errors cargo clippy "${core[@]}" --locked --all-targets --no-deps -- -D warnings
gate "clippy on quire" clippy-quire errors cargo clippy -p quire --locked --all-targets --features "$features" --no-deps -- -D warnings
# Type-checks the app and its tests for Windows, which no machine here runs.
gate "clippy for Windows" clippy-windows errors cargo xwin clippy -p quire "${core[@]}" --locked --target x86_64-pc-windows-msvc --all-targets --features quire/test-support --no-deps -- -D warnings
# guard: oracle
gate "the test oracle (frozen rt reference and generated vectors)" oracle errors bun tools/verify-oracle.ts
gate "building the fake AI CLI" fake-cli errors cargo build -q -p quire --example fake_ai_cli --features "$features" --locked
# The first run is the same every time. In the second, storage and the index answer late and random
# tests start from a new seed, so an order or a page that only worked by luck fails here first.
# guard: suite
# guard: late-replies
# guard: random-seed
seed=$RANDOM
for run in 1 2; do
    if [ "$run" -eq 2 ]; then
        export SEED=$seed PROPTEST_RNG_SEED=$seed QUIRE_REPLY_DELAY_MS=20
        repeat="
Run 1 passed, so a race or a new random case broke it. Do not rerun until green. Repeat it with SEED=$SEED PROPTEST_RNG_SEED=$SEED QUIRE_REPLY_DELAY_MS=$QUIRE_REPLY_DELAY_MS cargo test"
    fi
    gate "test run $run" "test-$run" tests tests
    grep -E '^test result' "$log/test-$run" | awk '{p+=$4; f+=$6; i+=$8} END {print "    passed " p ", failed " f ", ignored " i}'
done
unset SEED PROPTEST_RNG_SEED QUIRE_REPLY_DELAY_MS repeat
# guard: storage-crash
gate "storage crash recovery (kill after each acknowledgment)" storage-crash errors node tools/test-storage-crash.ts
# guard: sync-schedules
gate "sync schedules (focused cases and seeds 1 to $schedules)" sync-schedules errors bun tools/run-sync-schedules.ts --runtime alternating --count "$schedules"
# guard: reference
gate "the reference vitest suite" vitest tail node node_modules/vitest/vitest.mjs run tests/reference --root . --exclude '.claude/**'
grep -E 'Tests ' "$log/vitest"
# guard: upstream
gate "verify-upstream against $zed" upstream tail bun tools/verify-upstream.ts "$zed"
tail -1 "$log/upstream"
echo "ALL GATES PASSED"

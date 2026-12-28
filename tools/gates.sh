#!/bin/bash
# Runs every merge gate from the repository root and exits non-zero when any gate or test fails,
# so `bash tools/gates.sh && git commit` never commits a red tree. plans/regression-ledger.tsv names
# the checks marked "guard:" as what stops a past breakage, and tools/guardrails.ts fails when one goes.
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
zed="${ZED_CHECKOUT:-../zed}"
log="$(mktemp -d)"
fail() {
    echo "GATE FAILED: $1. Fix it, then run tools/gates.sh again. Logs: $log"
    exit 1
}
features=test-support,gpui_platform/runtime_shaders
# Every folder in crates/ is a package of its own name, so a new crate is checked from its first commit.
core=()
for folder in crates/*/; do
    crate="$(basename "$folder")"
    [ "$crate" = quire ] || core+=(-p "$crate")
done
# guard: guardrails
bun tools/guardrails.ts >"$log/guardrails" 2>&1 || { cat "$log/guardrails"; fail "tools/guardrails.ts"; }
cat "$log/guardrails"
# guard: fmt
cargo fmt --check >"$log/fmt" 2>&1 || fail "cargo fmt --check"
# guard: clippy
cargo clippy "${core[@]}" --locked --all-targets --no-deps -- -D warnings >"$log/clippy-core" 2>&1 || fail "clippy on the core crates"
cargo clippy -p quire --locked --all-targets --features "$features" --no-deps -- -D warnings >"$log/clippy-quire" 2>&1 || fail "clippy on quire"
# Type-checks the app and its tests for Windows, which no machine here runs.
# guard: windows
command -v cargo-xwin >/dev/null || fail "cargo-xwin is missing, so nothing checks the Windows build. Run the gates inside nix develop"
cargo xwin clippy -p quire "${core[@]}" --locked --target x86_64-pc-windows-msvc --all-targets --features quire/test-support --no-deps -- -D warnings >"$log/clippy-windows" 2>&1 || fail "clippy for Windows"
cargo build -q -p quire --example fake_ai_cli --features "$features" --locked >"$log/fake-cli" 2>&1 || fail "building the fake AI CLI"
# The first run is the same every time. In the second, storage and the index answer late and random
# tests start from a new seed, so an order or a page that only worked by luck fails here first.
# guard: suite
# guard: late-replies
# guard: random-seed
seed=$RANDOM
for run in 1 2; do
    again="run $run"
    if [ "$run" -eq 2 ]; then
        export SEED=$seed QUIRE_REPLY_DELAY_MS=20
        again="run 2, repeated with SEED=$SEED QUIRE_REPLY_DELAY_MS=$QUIRE_REPLY_DELAY_MS cargo test"
    fi
    cargo test --no-fail-fast -p quire "${core[@]}" --locked --features "quire/$features" >"$log/test-$run" 2>&1
    status=$?
    grep -E '^test result' "$log/test-$run" | awk -v r="$run" '{p+=$4; f+=$6} END {print "test run " r ": passed " p ", failed " f}'
    grep -E '^    [a-z_:]+$|panicked at' "$log/test-$run" | head -20
    [ "$status" -eq 0 ] || fail "test $again"
done
unset SEED QUIRE_REPLY_DELAY_MS
# guard: storage-crash
node tools/test-storage-crash.ts >"$log/storage-crash" 2>&1 || fail "the storage crash test"
# guard: sync-schedules
bun tools/run-sync-schedules.ts --runtime alternating --count 200 >"$log/sync-schedules" 2>&1 || fail "the random sync schedules"
# guard: reference
node node_modules/vitest/vitest.mjs run tests/reference --root . --exclude '.claude/**' >"$log/vitest" 2>&1 || fail "the reference vitest suite"
grep -E 'Tests ' "$log/vitest"
# guard: upstream
bun tools/verify-upstream.ts "$zed" >"$log/upstream" 2>&1 || fail "verify-upstream against $zed"
tail -1 "$log/upstream"
echo "ALL GATES PASSED"

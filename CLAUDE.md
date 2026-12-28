# Quire native

Quire is a native notes app in Rust on GPUI, built on Zed crates copied under `vendor/zed`. The older app `rt` is the behavior spec. Before changing behavior, read `plans/native-rewrite.md` (architecture), the row in `plans/native-parity.md` (what the user sees, and the test that proves it), and the owning task in `plans/native-rewrite-tasks.md`.

## Check your work

Run the narrowest check that covers the change while you work, then the gates before every commit. Times are from the 32-core Linux desktop with a warm build.

| When | Command | Covers | Time |
| --- | --- | --- | --- |
| Editing a core crate | `cargo test -p quire_core --locked <filter>` (also `quire_store`, `quire_format`, `quire_media`) | One crate's unit, vector, and property tests | seconds |
| Editing the app | `cargo test -p quire --locked --features test-support,gpui_platform/runtime_shaders <filter>` | GPUI tests that press real keys and click in a headless window | 20 s build, then seconds |
| Before handing off | `make check` | Formatting and Clippy with warnings as errors | 20 s |
| Before every commit | `bash tools/gates.sh && git commit ...` | Everything below | 6 min |

`tools/gates.sh` runs the text rules and regression ledger (`tools/guardrails.ts`), formatting, both Clippy scopes, Clippy for Windows, the oracle check, the whole Rust suite twice, storage crash recovery, a slice of the sync schedules, the reference vitest suite, and the vendored Zed check. It needs `nix develop`, which provides `cargo-xwin`. It passes only when it prints `ALL GATES PASSED`. A failed gate prints the failing tests with their panic messages, or the compiler errors; read that before opening the log it names.

Commit only with `bash tools/gates.sh && git commit ...` in one command, joined by `&&`. On 2026-10-31 a commit chained with `;` landed a crashing test. Stage files by name: `Inbox.md` stays deleted in the working tree and `notes/` stays untracked.

Not in the gates, run when the change touches them: `bun run test:sync-schedules` (10,000 seeds), `bun run test:vim-search`, `test:vim-command`, `test:vim-mark` (need `nvim`), `bun run bench` (performance budgets), and the bundle scripts.

## Rules for tests

- A test that fails once and passes once is a bug in the test or the product. Find the race; never rerun until green. The gates run the suite twice to catch this; the second run answers storage and index requests late and starts random tests from a new seed. When it fails, repeat it with the settings it prints.
- The oracle is not yours to edit. `tests/reference` is rt's code, frozen, with hashes in `tests/reference/UPSTREAM.json`. `tests/fixtures` is what `tools/*-vectors.ts` generate from it. When a test disagrees with a vector, fix the product. `bun run verify:oracle` fails the gates on a hand-edited vector or hashed reference file, and prints the few files it cannot verify. To refresh the oracle from rt, change the generator, run it, and commit its output.
- Write the test first and watch it fail. For a bug, write the test that reproduces it before the fix. A test that has never failed proves nothing.
- After adding a check, break the code on purpose once and confirm the check fails with a message that names the problem. Record that in the task's proof notes.
- State expected values from the spec (rt's behavior, the parity row), not from what the new code returns.
- When something breaks, follow "When something breaks" in `plans/regression-guardrails.md`: fix it, add its commit to `plans/regression-ledger.tsv`, and add the earliest check that would have caught it without knowing it (a type, a lint, a text rule, a law, then a regression test).
- Property tests live in `crates/quire_core/tests/properties.rs`, `crates/quire_store/tests/properties.rs`, and `page_index::tests::randomly_edited_pages_index_as_a_fresh_parse_does`. Add a law when a function has one that holds for every input: a round trip, an idempotent step, agreement between a fast path and a plain one. The seed is fixed outside the gates' second run; search further with `PROPTEST_RNG_SEED=<n> PROPTEST_CASES=<n>` or `ITERATIONS=<n>` for GPUI tests, and turn any failure into an example test beside the fix.
- In GPUI tests, wait for a state with `test_wait::until`, never for a fixed time. Drive the window with keys and clicks and assert what the user sees.
- Error messages say what failed and what to do next.

## Build rules

- Never set `CARGO_HOME` or `CARGO_TARGET_DIR`. Another `CARGO_HOME` rebuilds every dependency; another checkout's `target/` runs that checkout's stale test binaries.
- Each worktree builds into its own `target/`. A fresh worktree needs `make setup` and builds cold once.
- Develop, build, run the gates and commit on the Linux desktop, one worktree per change. On the Mac, only pull what was pushed and build it for final testing (`make run-release`), `--capture-shell`, and macOS bundles.

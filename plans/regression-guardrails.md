# Regression guardrails

This document covers which checks stop Quire's past breakages from coming back, and finds that a general check now prevents 70 of 135 (52%). The goal was 90%; the last section says what stands in the way.

## Two scores

`plans/regression-ledger.tsv` lists 135 past breakages found in the git history, one per fixing commit. Gaps in parity with `rt` are not counted.

- **Prevented**: a check that does not know the bug fails, so it would also catch the next bug of that kind. A regression test never counts here.
- **Guarded**: the ledger names at least one check for it, often the fix's own regression test. This is 122 of 135 (90%), and it says little about new bugs.

The `evidence` column says how each row was judged. `replayed` means the old bug was put back and a check failed. `reasoned` means only the code was read. Of the 70 prevented rows, 45 are replayed; of the 122 guarded rows, 52 are.

`bun tools/replay-breakages.ts` repeats the replays recorded in `plans/regression-mutations.json`: 29 small edits, each putting one old bug back. It edits files and restores them, so run it in a checkout nothing else is using. The other replays reversed a whole fix by hand and are not recorded.

`tools/guardrails.ts` runs first in `tools/gates.sh`. It fails when a guard named in the ledger no longer exists, so a refactor cannot drop one unnoticed.

## The guards, cheapest first

**Types and lints.** `placeholder.rs` is the only way to build a fold placeholder, `QuireIcon` the only way to name an icon, `WriteQueue` the only way for a view to start a task write, and `editor_actions::on_action` the only way to answer an editor action. `crates/clippy.toml` bans calls that broke Quire before: `std::thread::sleep`, `smol::Timer::after`, `ui::Icon::from_path`, and `serde_json::from_reader`.

**Text rules.** `tools/guardrails.ts` holds 12 rules for what types cannot say. Each carries the reason and its own examples, which the script checks on every run. To allow one line, end it with `// guardrails: allow(rule-id) reason`.

**Laws.** These are tests of what must hold for any page, key, or order of events, run on random cases:

| Law | Where |
|---|---|
| Any shortcuts, in any order, keep focus on screen and save what is shown | `stored/key_tests.rs` |
| A command pressed twice ends as if pressed once; racing creates make one page | `stored/key_tests.rs` |
| Every view of a page agrees on its text and folds; keys in an embed leave the page around it alone | `stored/view_law_tests.rs` |
| Typing lands at the caret; commands lose no words and no block IDs | `outline/law_tests.rs` |
| A frame or a key costs the same in a notebook eight times larger, or with a pane open | `stored/cost_law_tests.rs` |
| Any history of saves gives the index a fresh one would build, at a cost that does not grow per page | `quire_store/src/index/law_tests.rs` |
| Nothing done to a folder notebook loses text | `folder_notebook/law_tests.rs` |
| Tag edits stay apart, edits to stored text keep every line, and JSON keeps every value | `quire_core/tests/properties.rs` |
| A sync batch reads back as written, and a damaged one never reads as something else | `quire_store/tests/properties.rs` |
| An edited page indexes as a fresh parse of it does | `page_index.rs` |

Cost laws count memory allocations and SQLite steps, not time, so a busy machine does not fail them.

**Gates.** The second test run answers storage and index requests late and uses a new random seed. Clippy also checks the Windows build. `tools/verify-oracle.ts` fails when a fixture generated from `rt`, or a hashed `rt` reference file, was edited by hand.

## When something breaks

1. Fix it, and add its commit to the ledger.
2. Ask what would have caught it without knowing it, and add the first that fits: a type, a lint, a text rule, a law, then a regression test.
3. Remove the fix and check that the guard fails, then record that edit in `plans/regression-mutations.json`. Compare the file before and after removing the fix: an edit that changed nothing looks the same as a guard that missed.
4. If a law fails on something new, fix the cause. Narrow the law only when it was wrong about what Quire should do.

A law finds a bug by chance, so one run of the gates can miss what a longer run catches. The replays use 12 cases of each law; the gates run 3 or 4 of the slow ones, with a new seed each time.

To repeat a random failure, use the `SEED` and `QUIRE_REPLY_DELAY_MS` it prints. `ITERATIONS` runs more cases.

## What is not prevented

65 rows have no general guard: 14 editing, 10 flaky tests, 9 state and order, 8 data safety, 6 media, 5 slowdowns, 4 platform, 3 parser, 3 keys and focus, and one each of crash, help, and lost click.

Many of them are a single wrong decision about one feature, such as how an SVG picks a font. A check for that has to name the feature, which makes it a regression test. The flaky rows are tests that waited for the wrong event. Of nine that were put back and run with late replies, three were caught, one of them in only two runs of three.

Two choices could raise the score and are open: running the gates on hosted Linux, macOS, and Windows machines, which would run platform code that is only type-checked today, and comparing screenshots, which would cover media and layout.

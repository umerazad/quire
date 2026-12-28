#!/bin/bash
# PreToolUse hook for Edit and Write: asks the person before an agent edits the test oracle.
# tests/reference is rt's code, frozen; tests/fixtures is what it generates; tests/sync/harness.ts
# is rt's scheduler. A test that disagrees with them is fixed in the product, so an edit here needs
# a person's yes. Shell edits (sed, scripts) bypass this hook; tools/verify-oracle.ts in the gates
# catches those in every file it can verify and names the ones it cannot.
file=$(sed -n 's/.*"file_path"[[:space:]]*:[[:space:]]*"\([^"]*\)".*/\1/p' | head -1)
case "$file" in
*/tests/fixtures/* | */tests/reference/* | */tests/sync/harness.ts) ;;
*) exit 0 ;;
esac
cat <<JSON
{"hookSpecificOutput":{"hookEventName":"PreToolUse","permissionDecision":"ask","permissionDecisionReason":"${file##*/tests/} is part of the test oracle (rt's frozen reference, or a fixture generated from it). If a test fails against it, fix the product. Edit it only to refresh the oracle from rt: change the generator in tools/, run it, and record copied files in tests/reference/UPSTREAM.json."}}
JSON

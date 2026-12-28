#!/bin/bash
# PreToolUse hook for Bash: asks the person before an agent commits without the merge gates in the
# same command. The accepted form is `bash tools/gates.sh && git commit ...` (or `make gates &&`),
# joined only by `&&`, so a failed gate can never fall through to the commit.
command -v jq >/dev/null || exit 0
cmd=$(jq -r '.tool_input.command // empty')
printf '%s' "$cmd" | grep -qE '(^|[^[:alnum:]_./-])git( +-C +[^ ]+)? +commit( |$)' || exit 0
before=${cmd%%git commit*}
before=${before%%git -C*}
between=${before##*tools/gates.sh}
[ "$between" != "$before" ] || between=${before##*make gates}
if [ "$between" != "$before" ] && printf '%s' "$between" | grep -qE '^[[:space:]]*&&' &&
    ! printf '%s' "$between" | tr '\n' ';' | sed 's/&&//g' | grep -q '[;|&]'; then
    exit 0
fi
cat <<'JSON'
{"hookSpecificOutput":{"hookEventName":"PreToolUse","permissionDecision":"ask","permissionDecisionReason":"This commit does not run the merge gates first. Commit with `bash tools/gates.sh && git commit ...` in one command, joined only by `&&`, and read ALL GATES PASSED before reporting the commit as green. Approve this prompt only for a change the gates cannot affect, such as notes or plans."}
JSON

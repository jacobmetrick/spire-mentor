#!/usr/bin/env bash
# Claude Code PostToolUse hook (Edit|Write|MultiEdit): ruff-formats a Python
# file under sts2-pycli/ right after the agent writes it, so the gate's
# format-check (and the pre-commit hook) never see an unformatted file.
# Uses the checkout the file lives in, so it works in any worktree. Never
# fails the tool call.
input="$(cat)"
command -v jq >/dev/null 2>&1 || exit 0
f="$(printf '%s' "$input" | jq -r '.tool_input.file_path // empty')"
case "$f" in
  */sts2-pycli/*.py | */sts2-pycli/*.pyi) ;;
  *) exit 0 ;;
esac
[ -f "$f" ] || exit 0
checkout="${f%%/sts2-pycli/*}"
# Only a checkout of THIS repo (the project or one of its worktrees, same git
# common dir): never run a scripts/ruff.sh found beside some other clone.
[ -n "${CLAUDE_PROJECT_DIR:-}" ] || exit 0
mine="$(git -C "$CLAUDE_PROJECT_DIR" rev-parse --path-format=absolute --git-common-dir 2>/dev/null)" || exit 0
theirs="$(git -C "$checkout" rev-parse --path-format=absolute --git-common-dir 2>/dev/null)" || exit 0
[ "$mine" = "$theirs" ] || exit 0
[ -x "$checkout/scripts/ruff.sh" ] || exit 0
cd "$checkout/sts2-pycli" && "$checkout/scripts/ruff.sh" format --force-exclude --quiet "$f" >/dev/null 2>&1
exit 0

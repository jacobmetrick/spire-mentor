#!/usr/bin/env bash
# Runs the ruff that sts2-pycli/uv.lock pins, via `uvx`, so a hook gets the
# gate's formatter without building the sts2-pycli venv (which compiles the
# Rust engine). Arguments go straight to ruff.
#
# Exit 0 with a warning when uv is not installed: the hooks that call this
# are a convenience, and `just gate` still checks formatting.
set -uo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
LOCK="$ROOT/sts2-pycli/uv.lock"
VER="$(awk '/^name = "ruff"$/ { getline; gsub(/^version = "|"$/, ""); print; exit }' "$LOCK" 2>/dev/null)"
if [ -z "$VER" ]; then
  echo "ruff.sh: no ruff version found in $LOCK" >&2
  exit 2
fi
if ! command -v uvx >/dev/null 2>&1; then
  echo "ruff.sh: uvx not on PATH; skipping ruff (just gate still checks it)" >&2
  exit 0
fi
exec uvx --quiet "ruff@$VER" "$@"

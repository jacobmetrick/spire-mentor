#!/usr/bin/env bash
# e2e-fixtures.sh: are the sts2-e2e parity fixtures on this host, and does a
# branch touch what they check?
#
#   scripts/e2e-fixtures.sh dir              the fixture dir the tests read
#   scripts/e2e-fixtures.sh present          exit 0 iff it holds *.jsonl.gz
#   scripts/e2e-fixtures.sh touched BASE     the files BASE...HEAD changes
#                                            that the parity tests cover
#   scripts/e2e-fixtures.sh gate-warn [BASE] a loud warning when absent
#   scripts/e2e-fixtures.sh land-check BASE  exit 1 when absent and touched,
#                                            unless LAND_WITHOUT_E2E_FIXTURES=1
#
# Why: `env_parity`, `tok_parity` and `net_parity` (sts2-rs/crates/sts2-e2e/
# tests) print "SKIP" and PASS when the fixtures are missing, because the
# public export has none. A gate on a host without them is green whatever the
# engine does: #1945 landed from such a host and main stayed red on the dev
# box until the fixtures were re-recorded (#1956).
#
# The dir is $E2E_FIXTURES, else $HOME/<sts2-rs/crates/sts2-e2e/tests/fixture/
# default_dir.txt>: the same file the Rust tests read, so a re-record bumps
# one line.
set -euo pipefail

here=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
default_file=$here/../sts2-rs/crates/sts2-e2e/tests/fixture/default_dir.txt

# What the e2e parity tests exercise: sts2-e2e and the crates it depends on
# (its Cargo.toml), the Python side the fixtures are recorded from, and the
# shipped net they are recorded with.
PATHS=(
  sts2-rs/crates/sts2-core
  sts2-rs/crates/sts2-content
  sts2-rs/crates/sts2-e2e
  sts2-rs/crates/sts2-mcts
  sts2-rs/crates/sts2-vocab
  sts2-rs/crates/sts2-wire
  sts2-pycli/python/ppo/e2e
  "sts2-pycli/data/e2e/*.e2ew"
)

fixture_dir() {
  if [ -n "${E2E_FIXTURES:-}" ]; then
    printf '%s\n' "$E2E_FIXTURES"
  else
    printf '%s/%s\n' "${HOME:-}" "$(tr -d '[:space:]' <"$default_file")"
  fi
}

present() {
  local d f
  d=$(fixture_dir)
  [ -d "$d" ] || return 1
  for f in "$d"/*.jsonl.gz; do
    [ -e "$f" ] && return 0
  done
  return 1
}

touched() {
  git diff --name-only "$1...HEAD" -- "${PATHS[@]}"
}

case "${1:-}" in
  dir) fixture_dir ;;
  present) present ;;
  touched) touched "${2:?usage: e2e-fixtures.sh touched BASE}" ;;
  gate-warn)
    present && exit 0
    echo "gate: ================================================================"
    echo "gate: WARNING: the e2e parity tests (env_parity, tok_parity, net_parity)"
    echo "gate: SKIPPED: no *.jsonl.gz in $(fixture_dir)."
    echo "gate: They passed without checking anything. Set E2E_FIXTURES, or copy"
    echo "gate: the fixtures from a host that has them."
    if [ -n "${2:-}" ] && git rev-parse -q --verify "$2^{commit}" >/dev/null; then
      t=$(touched "$2")
      if [ -n "$t" ]; then
        echo "gate: This branch changes what they cover, so \`just land --direct\` will refuse it:"
        sed -n '1,10s/^/gate:   /p' <<<"$t"
      fi
    fi
    echo "gate: ================================================================"
    ;;
  land-check)
    base=${2:?usage: e2e-fixtures.sh land-check BASE}
    present && exit 0
    t=$(touched "$base")
    [ -n "$t" ] || exit 0
    if [ "${LAND_WITHOUT_E2E_FIXTURES:-}" = 1 ]; then
      echo "land: WARNING: landing without the e2e fixtures (LAND_WITHOUT_E2E_FIXTURES=1);"
      echo "land: the e2e parity tests will skip on this branch's engine changes."
      exit 0
    fi
    echo >&2 "land: refusing: this branch changes what the e2e parity tests cover,"
    sed -n '1,10s/^/land:   /p' <<<"$t" >&2
    echo >&2 "land: but there are no fixtures at $(fixture_dir), so the gate would"
    echo >&2 "land: skip those tests and pass blind (how #1945 broke main). Set"
    echo >&2 "land: E2E_FIXTURES to a copy of them, land from a host that has them, or"
    echo >&2 "land: rerun with LAND_WITHOUT_E2E_FIXTURES=1 to land anyway."
    exit 1
    ;;
  *)
    echo >&2 "usage: e2e-fixtures.sh dir|present|touched BASE|gate-warn [BASE]|land-check BASE"
    exit 2
    ;;
esac

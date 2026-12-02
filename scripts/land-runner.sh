#!/usr/bin/env bash
# land-runner.sh — land queued PRs in batches (the other half of `just land`).
#
#   scripts/land-runner.sh             the loop (scripts/systemd/land-runner.service)
#   scripts/land-runner.sh --batch N…  land PRs N… as one batch, in the
#                                      runner's checkout (the loop calls this)
#   scripts/land-runner.sh --verify    gate main for the merged PRs labelled
#                                      `verify-after` (the loop calls this)
#
# `just land` labels a PR `queued` and returns. This loop, on one always-on
# box, takes up to LAND_BATCH_MAX queued PRs, merges them onto origin/main in
# its own warm checkout, runs `just gate` ONCE on the result and pushes main.
# One gate lands the whole batch, and no machine waits on a lock: before, the
# gate ran inside a repo-wide lock, one PR at a time (median hold 7 min, 21-29
# from the laptop, and a red gate meant taking the lock again from scratch).
#
# A red batch is split in half and each half is landed as its own batch, down
# to the PR that fails alone. That one is ejected: label `land-failed`, the
# gate's log tail as a comment. Its owner fixes it and runs `just land` again.
# The rest of the batch lands without it.
#
# - A PR that conflicts with main is ejected. One that only conflicts with an
#   earlier PR of its batch stays queued for the next batch.
# - Each PR gets its own merge commit, whose message repeats the PR body's
#   closing keywords, so its issues close when main is pushed. GitHub marks a
#   PR merged once its head is on main.
# - Main is pushed as a fast-forward. If main moved during the gate, it
#   depends on what moved it. Commits that need no test lane (documents:
#   `just land` merges those at once, past the queue; gate-select.sh) cannot
#   change the gate's verdict, so the batch merges the new main and is pushed
#   without gating again. Anything else: the PRs, still queued, go into the
#   next batch.
# - `just land --low-risk` merges a PR at once and labels it `verify-after`.
#   Before the next batch the runner gates main for those merges: the lanes
#   selected by everything since the oldest of them. Green removes the label.
#   Red comments on each PR, labels it `verify-failed` and opens an issue:
#   main is red, and the PRs the next batches eject are not to blame.
# - The loop runs each batch with the checkout's copy of this script (main's)
#   and re-executes itself as that copy when it differs, so a change to the
#   runner takes effect when it lands.
#
# Env (all optional):
#   LAND_RUNNER_DIR       state, logs, checkout  (default ~/runs/land-runner)
#   LAND_BATCH_MAX        PRs per batch          (default 8)
#   LAND_RUNNER_POLL      seconds between looks at an empty queue (default 30)
#   LAND_RUNNER_GATE_CMD  the gate               (default: just gate)
#   LAND_RUNNER_MIN_DISK_GB  wait below this much free disk (default 15)
#   LAND_REPO_SLUG        (default tfriedel/spire-mentor-private)
#   LAND_RUNNER_REPO      the repo to fetch in and add the checkout to
#                         (default: this script's)
#   LAND_RUNNER_ONCE=1    one batch (or an empty queue), then exit
set -uo pipefail

slug="${LAND_REPO_SLUG:-tfriedel/spire-mentor-private}"
repo="${LAND_RUNNER_REPO:-$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)}"
dir="${LAND_RUNNER_DIR:-$HOME/runs/land-runner}"
checkout="$dir/checkout"
max="${LAND_BATCH_MAX:-8}"
poll="${LAND_RUNNER_POLL:-30}"
gate_cmd="${LAND_RUNNER_GATE_CMD:-just gate}"
STATUS_REF=refs/heads/land-runner
mkdir -p "$dir/logs"

log() { echo "land-runner: $(date +%H:%M:%S) $*"; }

# What the runner is doing, for `just land-status` on any machine: a commit
# on origin's `land-runner` branch whose message is the status.
publish() {
  local c
  c=$(printf 'land-runner\n\nhost: %s\nat: %s\nstate: %s\n' "$(hostname)" "$(date -Is)" "$1" |
    git -C "$repo" commit-tree "$(git -C "$repo" hash-object -t tree -w /dev/null)") || return 0
  git -C "$repo" push -q --force origin "$c:$STATUS_REF" 2>/dev/null || true
}

# Open PRs labelled `queued`, oldest first: "<number>" per line. The label is
# filtered here, not with `--label`: that goes through GitHub's search index,
# which once lagged for hours and left the queue looking empty (2026-12-02).
queued_prs() {
  gh pr list -R "$slug" --state open --limit 200 --json number,labels \
    --jq '.[] | select(any(.labels[]; .name == "queued")) | .number' | sort -n
}

eject() { # eject PR REASON [LOGFILE]
  local pr=$1 reason=$2 logfile=${3:-} body
  body=$(mktemp)
  {
    echo "**land-runner: not landed.** $reason"
    if [ -n "$logfile" ] && [ -s "$logfile" ]; then
      echo
      echo '```text'
      tail -n 80 "$logfile" | cut -c1-400
      echo '```'
    fi
    echo
    echo "Fix it, push, and run \`just land\` again."
  } >"$body"
  gh pr edit "$pr" -R "$slug" --remove-label queued --add-label land-failed >/dev/null
  gh pr comment "$pr" -R "$slug" -F "$body" >/dev/null
  rm -f "$body"
  log "ejected #$pr: $reason"
}

# The PR body's closing keywords, one "Closes #N" per line, for the merge
# commit (a pushed commit closes issues the same way a merged PR does).
closing_lines() {
  grep -oiE '\b(close[sd]?|fix(e[sd])?|resolve[sd]?):? +#[0-9]+' |
    grep -oE '#[0-9]+' | sort -u | sed 's/^/Closes /'
}

land_batch() { # land_batch PR…
  local prs=("$@") merged=() pr info state head_oid branch title is_queued oid msg
  local -A oid_of=()
  cd "$checkout" || return 1
  git fetch -q origin main || { log "fetch failed"; return 1; }
  git checkout -q --detach --force origin/main || return 1
  local base
  base=$(git rev-parse HEAD)
  git clean -fdq

  for pr in "${prs[@]}"; do
    info=$(gh pr view "$pr" -R "$slug" --json state,headRefName,title,labels \
      --jq '[.state, .headRefName, (.labels | map(.name) | index("queued") != null), .title] | @tsv') || continue
    IFS=$'\t' read -r state branch is_queued title <<<"$info"
    if [ "$state" != OPEN ] || [ "$is_queued" != true ]; then continue; fi
    git fetch -q origin "refs/pull/$pr/head" || { log "#$pr: cannot fetch its head"; continue; }
    oid=$(git rev-parse FETCH_HEAD)
    if git merge-base --is-ancestor "$oid" HEAD; then
      merged+=("$pr") oid_of[$pr]=$oid # already on main (or in this batch)
      continue
    fi
    msg=$(
      printf 'Merge pull request #%s from %s\n\n%s\n' "$pr" "$branch" "$title"
      gh pr view "$pr" -R "$slug" --json body --jq .body | closing_lines | sed '1s/^/\n/'
    )
    if git merge -q --no-ff -m "$msg" "$oid" >/dev/null 2>&1; then
      merged+=("$pr") oid_of[$pr]=$oid
    else
      git merge --abort 2>/dev/null
      if [ "$(git rev-parse HEAD)" = "$(git rev-parse origin/main)" ]; then
        eject "$pr" "It has a merge conflict with \`main\`."
      else
        log "#$pr conflicts with an earlier PR of this batch; left for the next one"
      fi
    fi
  done
  [ "${#merged[@]}" -gt 0 ] || return 0

  local out status start=$SECONDS
  out="$dir/logs/$(date +%Y%m%d-%H%M%S)-$(printf '%s-' "${merged[@]}")batch.log"
  if [ "$(git rev-parse HEAD)" = "$(git rev-parse origin/main)" ]; then
    status=0 # everything was on main already: nothing to gate or push
  else
    log "gating #${merged[*]}; log $out"
    publish "gating: #${merged[*]}"
    (GATE_LOG_DIR="${out%.log}-lanes" bash -c "$gate_cmd") >"$out" 2>&1
    status=$?
    log "gate $([ "$status" -eq 0 ] && echo passed || echo FAILED) for #${merged[*]} ($(((SECONDS - start) / 60)) min)"
  fi

  if [ "$status" -eq 0 ]; then
    local try=0 rust py nextest_filter
    until git push -q origin HEAD:refs/heads/main 2>>"$out"; do
      try=$((try + 1))
      git fetch -q origin main
      rust=1 py=1
      if [ "$(git rev-parse origin/main)" != "$base" ]; then
        eval "$(git diff --name-only "$base" origin/main | "$(dirname "${BASH_SOURCE[0]}")/gate-select.sh")"
      fi
      if [ "$try" -le 5 ] && [ "$rust$py" = 00 ] && git merge -q --no-edit origin/main >>"$out" 2>&1; then
        log "main moved during the gate, by commits that need no test lane: merged them, pushing again"
        base=$(git rev-parse origin/main)
        continue
      fi
      git merge --abort 2>/dev/null
      log "main moved during the gate; #${merged[*]} stay queued for the next batch"
      return 0
    done
    local sha
    sha=$(git rev-parse HEAD)
    log "landed #${merged[*]} as ${sha:0:9}"
    sleep "${LAND_RUNNER_SETTLE:-10}" # GitHub marks the PRs merged in a few seconds
    for pr in "${merged[@]}"; do
      info=$(gh pr view "$pr" -R "$slug" --json state,headRefOid --jq '[.state, .headRefOid] | @tsv') || continue
      IFS=$'\t' read -r state head_oid <<<"$info"
      # Still open with the head we landed: GitHub did not notice. Close it,
      # or it would be queued for ever. (A head pushed during the gate is
      # not on main: that PR stays queued and its new commits land next.)
      if [ "$state" = OPEN ] && [ "$head_oid" = "${oid_of[$pr]}" ]; then
        gh pr close "$pr" -R "$slug" -c "Landed on \`main\` in ${sha} (land-runner)." >/dev/null
      fi
    done
    return 0
  fi

  if [ "${#merged[@]}" -eq 1 ]; then
    eject "${merged[0]}" "\`$gate_cmd\` failed on \`main\` + this PR." "$out"
    return 0
  fi
  local half=$(((${#merged[@]} + 1) / 2))
  log "red batch: splitting #${merged[*]}"
  land_batch "${merged[@]:0:half}"
  land_batch "${merged[@]:half}"
}

# Merged PRs labelled `verify-after`: "<number> <merge commit>" per line
# (label filtered here, as in queued_prs).
unverified_prs() {
  gh pr list -R "$slug" --state merged --limit 100 --json number,mergeCommit,labels \
    --jq '.[] | select(any(.labels[]; .name == "verify-after")) | "\(.number) \(.mergeCommit.oid)"'
}

verify_after() {
  local lines line pr oid first base= prs=() out status body
  mapfile -t lines < <(unverified_prs)
  [ "${#lines[@]}" -gt 0 ] || return 0
  cd "$checkout" || return 1
  git fetch -q origin main || { log "fetch failed"; return 1; }
  git checkout -q --detach --force origin/main || return 1
  # Gate against main as it was before the oldest of the merges.
  for line in "${lines[@]}"; do
    pr=${line%% *} oid=${line#* }
    prs+=("$pr")
    first=$(git rev-parse -q --verify "$oid^1") || continue
    if [ -z "$base" ] || git merge-base --is-ancestor "$first" "$base"; then base=$first; fi
  done
  [ -n "$base" ] || { log "verify: no merge commit on main for #${prs[*]}"; return 0; }
  out="$dir/logs/$(date +%Y%m%d-%H%M%S)-$(printf '%s-' "${prs[@]}")verify.log"
  log "verifying low-risk merges #${prs[*]} (since ${base:0:9}); log $out"
  publish "verifying low-risk merges: #${prs[*]}"
  (GATE_BASE="$base" GATE_LOG_DIR="${out%.log}-lanes" bash -c "$gate_cmd") >"$out" 2>&1
  status=$?
  if [ "$status" -eq 0 ]; then
    for pr in "${prs[@]}"; do gh pr edit "$pr" -R "$slug" --remove-label verify-after >/dev/null; done
    log "low-risk merges #${prs[*]} verified"
    return 0
  fi
  body=$(mktemp)
  {
    echo "**land-runner: \`main\` is red after a low-risk merge.** \`$gate_cmd\` failed on \`main\` at $(git rev-parse HEAD), for the changes since ${base}."
    echo
    echo "Merged with \`just land --low-risk\` since then: $(printf '#%s ' "${prs[@]}")"
    echo
    echo '```text'
    tail -n 80 "$out" | cut -c1-400
    echo '```'
    echo
    echo "Until a fix lands, PRs that run the failing lane are ejected from the queue for this failure, not their own."
  } >"$body"
  for pr in "${prs[@]}"; do
    gh pr edit "$pr" -R "$slug" --remove-label verify-after --add-label verify-failed >/dev/null
    gh pr comment "$pr" -R "$slug" -F "$body" >/dev/null
  done
  gh issue create -R "$slug" --title "main is red after a low-risk merge" -F "$body" >/dev/null
  rm -f "$body"
  log "RED after low-risk merges #${prs[*]}"
}

if [ "${1:-}" = --verify ]; then
  verify_after
  exit $?
fi
if [ "${1:-}" = --batch ]; then
  shift
  [ "$#" -gt 0 ] || { echo "usage: land-runner.sh --batch PR…" >&2; exit 2; }
  land_batch "$@"
  exit $?
fi
[ "$#" -eq 0 ] || { echo "usage: land-runner.sh [--batch PR… | --verify]" >&2; exit 2; }

exec 9>"$dir/lock"
flock -n 9 || { log "another runner holds $dir/lock"; exit 0; }

# The runner's gate is the only one a queued PR gets, and on a host without
# the e2e parity fixtures those tests skip and pass (#1945).
if ! "$(dirname "${BASH_SOURCE[0]}")/e2e-fixtures.sh" present && [ "${LAND_WITHOUT_E2E_FIXTURES:-}" != 1 ]; then
  log "no e2e parity fixtures on this host (scripts/e2e-fixtures.sh dir): not a box to land from"
  exit 1
fi

gh label create queued -R "$slug" --color 0E8A16 \
  --description "just land: waiting for the land-runner's next batch" >/dev/null 2>&1 || true
gh label create land-failed -R "$slug" --color B60205 \
  --description "land-runner: the gate failed on main + this PR" >/dev/null 2>&1 || true
gh label create verify-after -R "$slug" --color FBCA04 \
  --description "just land --low-risk: merged untested; the land-runner gates main for it" >/dev/null 2>&1 || true
gh label create verify-failed -R "$slug" --color B60205 \
  --description "land-runner: main was red after this low-risk merge" >/dev/null 2>&1 || true

log "started; checkout $checkout, batches of up to $max"
self_sum=$(sha1sum <"${BASH_SOURCE[0]}")
idle_ticks=0
while :; do
  if [ $((idle_ticks % 10)) -eq 0 ]; then publish idle; fi
  idle_ticks=$((idle_ticks + 1))
  mapfile -t prs < <(queued_prs | head -n "$max")
  mapfile -t unverified < <(unverified_prs)
  if [ "${#prs[@]}" -eq 0 ] && [ "${#unverified[@]}" -eq 0 ]; then
    [ -z "${LAND_RUNNER_ONCE:-}" ] || exit 0
    sleep "$poll"
    continue
  fi
  disk_gb=$(df -BG --output=avail "$dir" | tail -1 | tr -dc 0-9)
  if [ "$disk_gb" -lt "${LAND_RUNNER_MIN_DISK_GB:-15}" ]; then
    log "low disk: ${disk_gb} GB free; waiting"
    publish "waiting: ${disk_gb} GB disk free on $(hostname)"
    sleep 300
    continue
  fi
  git -C "$repo" fetch -q origin main || { log "fetch failed"; sleep "$poll"; continue; }
  if [ ! -e "$checkout/.git" ]; then
    git -C "$repo" worktree add -q --detach "$checkout" origin/main || { log "worktree add failed"; exit 1; }
  else
    # The checkout is the runner's alone: forcing it onto main loses nothing.
    git -C "$checkout" checkout -q --detach --force origin/main || { log "checkout failed"; sleep "$poll"; continue; }
  fi
  script="$checkout/scripts/land-runner.sh"
  [ -x "$script" ] || script="${BASH_SOURCE[0]}"
  # main carries another runner than the one running: become it. (The lock
  # is reopened by the new copy; LAND_RUNNER_REPO keeps the repo we fetch in.)
  if [ "$(sha1sum <"$script")" != "$self_sum" ]; then
    log "the runner changed on main: restarting as $script"
    export LAND_RUNNER_REPO="$repo"
    exec "$script"
  fi
  if [ "${#unverified[@]}" -gt 0 ]; then "$script" --verify; fi
  if [ "${#prs[@]}" -gt 0 ]; then "$script" --batch "${prs[@]}"; fi
  idle_ticks=0
  [ -z "${LAND_RUNNER_ONCE:-}" ] || exit 0
done

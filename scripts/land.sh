#!/usr/bin/env bash
# Land the current branch's PR: check it, then queue it for the land-runner.
#
#   just land [PR]              static checks, push, label the PR `queued`,
#                               wait for the runner's verdict
#   just land [PR] --no-wait    the same, without waiting
#   just land [PR] --low-risk "WHY"
#                               merge now, without the test lanes; the runner
#                               tests main afterwards
#   just land [PR] --direct     no runner: merge main, gate here, merge the PR
#   just land-status            the queue and what the runner is doing
#   scripts/land.sh record G    (the gate recipes call this) remember that
#                               this tree passed gate G
#
# Why a queue: with no CI, the gate runs on the merge result. It used to run
# inside a repo-wide lock, one PR at a time on whichever machine landed, so
# every other machine sat waiting (a lock was held 7 min at the median, 21-29
# from the laptop) and a red gate meant queueing again from scratch. Now one
# always-on box merges every queued PR onto main, gates the batch once and
# pushes main (scripts/land-runner.sh). Queueing takes seconds and holds
# nothing.
#
# What runs here first is `scripts/gate.sh --static`: the formatter, lint,
# type and clippy errors that were half of all red gates, found in a minute
# on this machine instead of in the runner's batch.
#
# A change that needs no test lane (`scripts/gate.sh --plan` says
# "rust=0 py=0": documents, release/, spire-bench/) is merged here and now,
# past the queue. No test reads those files, so the batch in flight is still
# valid with it on main, and the runner lands that batch without gating again
# (land-runner.sh). Before, such a PR waited for the batch in flight and then
# for the slowest PR of its own batch: a README line took 13 minutes.
#
# --low-risk is a judgment call, and the agent landing the change makes it:
# a change that selects test lanes but cannot plausibly fail them (a comment,
# a log line, a new test, a tooling script no gate runs) merges at once after
# the static checks, which still include clippy and the type check. The
# reason goes on the PR, and the label `verify-after` makes the runner gate
# main for it before its next batch. A wrong call shows up there within
# minutes: a comment on the PR, the label `verify-failed`, an issue. Root
# CLAUDE.md lists what is never low-risk.
#
# The verdict: the PR is merged (its head is on main), or the runner ejected
# it: label `land-failed`, the failing gate's log tail as a PR comment. Fix
# it, push, `just land` again. Waiting costs no compute; an agent with other
# work can pass --no-wait and look at the PR later.
#
# --direct is for when the runner is down (`just land-status` shows its last
# sign of life). It gates on this machine, so it refuses an engine change on
# a host without the e2e parity fixtures, where those tests skip and the gate
# would pass blind (#1945; LAND_WITHOUT_E2E_FIXTURES=1 overrides). The runner
# box has the fixtures, so a queued PR needs no such check.
set -euo pipefail

SLUG=${LAND_REPO_SLUG:-tfriedel/spire-mentor-private}
STATUS_REF=refs/heads/land-runner
POLL=${LAND_POLL:-30}
RUNNER_SILENT=${LAND_RUNNER_SILENT:-1800}

die() { echo >&2 "land: $*"; exit 1; }

root=$(git rev-parse --show-toplevel)
common=$(cd "$root" && cd "$(git rev-parse --git-common-dir)" && pwd)
passed=$common/land.gated-trees

clean_tree() { [ -z "$(git -C "$root" status --porcelain --untracked-files=no)" ]; }

# `record G`: the gate recipe G passed on this checkout's HEAD tree.
if [ "${1:-}" = record ]; then
  gate=${2:?usage: land.sh record GATE}
  if clean_tree; then
    echo "$gate $(git -C "$root" rev-parse 'HEAD^{tree}')" >>"$passed"
  else
    echo "land: uncommitted changes, so this $gate pass is not recorded" >&2
  fi
  exit 0
fi

# Prints "<seconds since the runner's last word> <its state>", nothing if it
# never ran. The runner publishes when it starts a batch and every few
# minutes while idle.
runner_state() {
  local sha
  sha=$(git ls-remote origin "$STATUS_REF" | cut -f1)
  [ -n "$sha" ] || return 0
  git fetch -q origin "$STATUS_REF" 2>/dev/null || return 0
  echo "$(($(date +%s) - $(git log -1 --format=%ct FETCH_HEAD))) $(git log -1 --format=%B FETCH_HEAD | sed -n 's/^state: //p')"
}

if [ "${1:-}" = status ]; then
  st=$(runner_state)
  if [ -z "$st" ]; then
    echo "land-runner: never seen (no $STATUS_REF on origin)"
  else
    echo "land-runner: ${st#* } (${st%% *}s ago)"
    if [ "${st%% *}" -gt "$RUNNER_SILENT" ]; then
      echo "  silent for over $((RUNNER_SILENT / 60)) min: it may be down; \`just land --direct\` lands without it"
    fi
  fi
  echo "queued:"
  gh pr list -R "$SLUG" --state open --limit 200 --json number,headRefName,title,labels \
    --jq '.[] | select(any(.labels[]; .name == "queued")) | "  #\(.number) \(.headRefName): \(.title)"' | sort
  exit 0
fi

wait_for=1 direct=0 pr= low_risk=
while [ "$#" -gt 0 ]; do
  case $1 in
    --no-wait) wait_for=0 ;;
    --direct) direct=1 ;;
    --low-risk)
      low_risk=${2:-}
      [ -n "$low_risk" ] || die "--low-risk needs the reason, in quotes: why can this change not fail the tests?"
      shift
      ;;
    --full) die "--full is gone: run \`just gate-full\` yourself when the change needs it (CLAUDE.md), then \`just land\`" ;;
    [0-9]*) pr=$1 ;;
    *) die "usage: just land [PR] [--no-wait | --low-risk \"WHY\" | --direct]" ;;
  esac
  shift
done
[ -z "$low_risk" ] || [ "$direct" = 0 ] || die "--low-risk and --direct: pick one"

branch=$(git -C "$root" symbolic-ref --short HEAD) || die "detached HEAD"
[ "$branch" != main ] || die "run it on the PR's branch, not main"
clean_tree || die "commit or stash your changes first"
[ -n "$pr" ] || pr=$(gh pr view "$branch" -R "$SLUG" --json number -q .number) || die "no PR for $branch"
[ "$(gh pr view "$pr" -R "$SLUG" --json headRefName -q .headRefName)" = "$branch" ] ||
  die "PR #$pr is not branch $branch"
cd "$root"
git fetch -q origin main

if [ "$direct" = 1 ]; then
  scripts/e2e-fixtures.sh land-check origin/main || exit 1
  while :; do
    git fetch -q origin main
    if ! git merge-base --is-ancestor origin/main HEAD; then
      echo "land: merging origin/main"
      git merge --no-edit origin/main || {
        git merge --abort
        die "merge conflict with main; resolve it, commit, and run land again"
      }
    fi
    tree=$(git rev-parse 'HEAD^{tree}')
    if grep -qxF "gate $tree" "$passed" 2>/dev/null; then
      echo "land: this tree already passed the gate; not running it again"
    else
      just gate # records the tree itself when it passes
    fi
    git push -q origin "HEAD:$branch"
    git fetch -q origin main
    if git merge-base --is-ancestor origin/main HEAD; then break; fi
    echo "land: main moved during the gate; again"
  done
  gh pr merge "$pr" -R "$SLUG" --merge --match-head-commit "$(git rev-parse HEAD)"
  echo "land: merged #$pr"
  exit 0
fi

echo "land: static checks (scripts/gate.sh --static)"
scripts/gate.sh --static || die "static checks failed; nothing was queued"
git push -q origin "HEAD:$branch"
if [ "$(scripts/gate.sh --plan | tail -n 1)" = "rust=0 py=0" ]; then
  echo "land: this change needs no test lane: merging it now, past the queue"
  if gh pr merge "$pr" -R "$SLUG" --merge --match-head-commit "$(git rev-parse HEAD)"; then
    echo "land: merged #$pr"
    exit 0
  fi
  echo "land: GitHub refused the merge (a conflict with main?); queueing it instead"
elif [ -n "$low_risk" ]; then
  echo "land: low-risk: merging #$pr now, without the test lanes; the land-runner tests main afterwards"
  gh pr edit "$pr" -R "$SLUG" --add-label verify-after >/dev/null
  if gh pr merge "$pr" -R "$SLUG" --merge --match-head-commit "$(git rev-parse HEAD)"; then
    gh pr comment "$pr" -R "$SLUG" --body "**Landed as low-risk, without the test lanes** (\`just land --low-risk\`). Reason given: $low_risk

The land-runner tests \`main\` for it before its next batch and comments here if that is red." >/dev/null
    echo "land: merged #$pr"
    exit 0
  fi
  gh pr edit "$pr" -R "$SLUG" --remove-label verify-after >/dev/null
  echo "land: GitHub refused the merge (a conflict with main?); queueing it instead"
fi
gh pr edit "$pr" -R "$SLUG" --remove-label land-failed --add-label queued >/dev/null
echo "land: #$pr ($branch) is queued for the land-runner"
head=$(git rev-parse HEAD)
if [ "$wait_for" = 0 ]; then
  echo "land: not waiting; the PR ends up merged, or labelled land-failed with the log as a comment"
  exit 0
fi

last=
while :; do
  info=$(gh pr view "$pr" -R "$SLUG" --json state,labels \
    --jq '[.state, (.labels | map(.name) | join(","))] | @tsv') || { sleep "$POLL"; continue; }
  state=${info%%$'\t'*}
  labels=${info#*$'\t'}
  if [ "$state" != OPEN ]; then
    git fetch -q origin main
    if git merge-base --is-ancestor "$head" origin/main; then
      echo "land: merged #$pr"
      exit 0
    fi
    die "#$pr is $state, but its head is not on main"
  fi
  case ",$labels," in
    *,land-failed,*)
      echo "land: #$pr was NOT landed; the runner's comment:"
      gh pr view "$pr" -R "$SLUG" --json comments --jq '.comments[-1].body'
      exit 1
      ;;
  esac
  st=$(runner_state)
  if [ -z "$st" ]; then
    now="no land-runner has ever published on origin; \`just land --direct\` lands without one"
  elif [ "${st%% *}" -gt "$RUNNER_SILENT" ]; then
    now="the runner has been silent for $((${st%% *} / 60)) min; \`just land --direct\` lands without it"
  else
    now="runner: ${st#* }"
  fi
  if [ "$now" != "$last" ]; then
    echo "land: waiting ($now)"
    last=$now
  fi
  sleep "$POLL"
done
